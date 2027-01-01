
import ctypes
import gc
import json
import os
import signal
import socketserver
import sysconfig
import threading
import time
from pathlib import Path

# Privacy and offline settings.
# Set these before importing ML libraries.
os.environ["HF_HUB_OFFLINE"] = "1"
os.environ["HF_HUB_DISABLE_TELEMETRY"] = "1"
os.environ["DO_NOT_TRACK"] = "1"

import numpy as np
from faster_whisper import WhisperModel
from text_formatter import (
    format_transcription,
    is_model_loaded as is_formatter_model_loaded,
    model_path,
    unload_model as unload_formatter_model,
)


# Configuration
ASR_TCP_ADDR = os.environ.get("SKRIPT_ASR_TCP", "").strip()
SOCKET_PATH = (
    None
    if ASR_TCP_ADDR
    else Path(os.environ["XDG_RUNTIME_DIR"]) / "skript-asr.sock"
)

MODEL_DIRECTORY = (
    Path(__file__).resolve().parent.parent
    / "models"
    / "hinglish"
    / "ct2"
    / "int8"
)

SAMPLE_RATE = 16_000
MAX_AUDIO_SECONDS = 600

REQUIRED_MODEL_FILES = [
    "config.json",
    "model.bin",
    "tokenizer.json",
    "vocabulary.json",
    "preprocessor_config.json",
]

GPU_REQUESTED = os.environ.get("SKRIPT_USE_GPU", "").strip().lower() in {
    "1",
    "true",
    "yes",
    "on",
}
GPU_COMPUTE_TYPE = os.environ.get("SKRIPT_GPU_COMPUTE_TYPE", "int8_float16")

if GPU_REQUESTED:
    try:
        import ctranslate2

        if ctranslate2.get_cuda_device_count() < 1:
            print("[ASR] No CUDA device found; using CPU.", flush=True)
            GPU_REQUESTED = False
    except Exception as error:
        print(f"[ASR] CUDA detection failed ({error}); using CPU.", flush=True)
        GPU_REQUESTED = False

ASR_DEVICE = "cuda" if GPU_REQUESTED else "cpu"
model = None
last_activity = time.monotonic()
active_requests = 0
IDLE_UNLOAD_SECONDS = int(
    os.environ.get(
        "SKRIPT_WORKER_IDLE_UNLOAD_SECONDS",
        "30" if os.name == "nt" else "120",
    )
)


def _release_free_memory():
    gc.collect()
    if os.name == "nt":
        try:
            kernel32 = ctypes.windll.kernel32
            kernel32.GetCurrentProcess.restype = ctypes.c_void_p
            handle = kernel32.GetCurrentProcess()
            try:
                kernel32.SetProcessWorkingSetSize.argtypes = [
                    ctypes.c_void_p,
                    ctypes.c_size_t,
                    ctypes.c_size_t,
                ]
                kernel32.SetProcessWorkingSetSize.restype = ctypes.c_int
                kernel32.SetProcessWorkingSetSize(
                    handle,
                    ctypes.c_size_t(-1).value,
                    ctypes.c_size_t(-1).value,
                )
            except Exception:
                pass
            try:
                psapi = ctypes.windll.psapi
                psapi.EmptyWorkingSet.argtypes = [ctypes.c_void_p]
                psapi.EmptyWorkingSet.restype = ctypes.c_int
                psapi.EmptyWorkingSet(handle)
            except Exception:
                pass
        except Exception:
            pass
    else:
        try:
            trim = ctypes.CDLL(None).malloc_trim
            trim.argtypes = [ctypes.c_size_t]
            trim.restype = ctypes.c_int
            trim(0)
        except Exception:
            pass


_gpu_libraries_preloaded = False


def _preload_gpu_libraries():
    global _gpu_libraries_preloaded

    if _gpu_libraries_preloaded:
        return
    _gpu_libraries_preloaded = True

    nvidia_dir = Path(sysconfig.get_paths()["purelib"]) / "nvidia"
    libraries = [
        ("cublas", "libcublas.so.12*"),
        ("cublas", "libcublasLt.so.12*"),
        ("cuda_nvrtc", "libnvrtc.so.12*"),
        ("cudnn", "libcudnn.so.9*"),
    ]

    for package, pattern in libraries:
        directory = nvidia_dir / package / "lib"
        if not directory.is_dir():
            continue
        matches = sorted(directory.glob(pattern))
        if not matches:
            continue
        try:
            ctypes.CDLL(str(matches[0]), mode=ctypes.RTLD_GLOBAL)
        except OSError as error:
            print(
                f"[ASR] Could not preload {matches[0].name}: {error}",
                flush=True,
            )


def _load_model_files():
    if not MODEL_DIRECTORY.is_dir():
        raise FileNotFoundError(
            f"Local Hinglish model directory not found: {MODEL_DIRECTORY}"
        )

    for filename in REQUIRED_MODEL_FILES:
        model_file = MODEL_DIRECTORY / filename

        if not model_file.is_file():
            raise FileNotFoundError(
                f"Required model file missing: {model_file}"
            )


def load_model():
    global model, GPU_REQUESTED, ASR_DEVICE

    if model is not None:
        return model

    _load_model_files()

    if GPU_REQUESTED:
        try:
            _preload_gpu_libraries()
            print("[ASR] Loading Hinglish model on GPU...", flush=True)
            model = WhisperModel(
                str(MODEL_DIRECTORY),
                device="cuda",
                compute_type=GPU_COMPUTE_TYPE,
            )
            ASR_DEVICE = "cuda"
            print("[ASR] Hinglish model loaded on GPU.", flush=True)
            return model
        except Exception as error:
            print(
                f"[ASR] GPU unavailable ({error}); falling back to CPU.",
                flush=True,
            )
            model = None
            GPU_REQUESTED = False
            ASR_DEVICE = "cpu"

    print("[ASR] Loading Hinglish INT8 model...", flush=True)
    model = WhisperModel(
        str(MODEL_DIRECTORY),
        device="cpu",
        compute_type="int8",
    )
    ASR_DEVICE = "cpu"

    print("[ASR] Hinglish model loaded.", flush=True)

    return model


def _transcribe(recognizer, audio):
    segments, info = recognizer.transcribe(
        audio,
        language="en",
        beam_size=1,
        without_timestamps=True,
    )

    transcription = "".join(segment.text for segment in segments).strip()
    return transcription, info


def fallback_to_cpu(error):
    global model, GPU_REQUESTED, ASR_DEVICE

    print(
        f"[ASR] GPU transcription failed ({error}); falling back to CPU.",
        flush=True,
    )
    model = None
    GPU_REQUESTED = False
    ASR_DEVICE = "cpu"
    return load_model()


def read_exact(stream, size):
    data = bytearray()

    while len(data) < size:
        chunk = stream.read(size - len(data))

        if not chunk:
            raise ConnectionError("Incomplete audio payload")

        data.extend(chunk)

    return bytes(data)


class ASRHandler(socketserver.StreamRequestHandler):

    def handle(self):
        global active_requests, last_activity
        while True:
            line = self.rfile.readline(65_537)

            if not line:
                break

            if len(line) > 65_536:
                break

            last_activity = time.monotonic()
            active_requests += 1

            try:
                request = json.loads(line)
                request_type = request.get("type")

                # Health check
                if request_type == "PING":
                    self.respond({
                        "status": "ok",
                        "message": "ASR worker ready",
                    })
                    continue

                if request_type == "STATUS":
                    model_loaded = model is not None
                    self.respond({
                        "status": "ok",
                        "device": ASR_DEVICE,
                        "gpu_active": ASR_DEVICE != "cpu" and model_loaded,
                        "model_loaded": model_loaded,
                        "formatter_model_loaded": is_formatter_model_loaded(),
                    })
                    continue

                if request_type == "FORMAT_TEXT":
                    text = request.get("text")
                    if not isinstance(text, str):
                        self.respond({
                            "status": "error",
                            "message": "Formatter expected transcript text",
                        })
                        continue

                    self.respond({
                        "status": "ok",
                        "text": format_transcription(text),
                    })
                    continue

                if request_type != "TRANSCRIBE":
                    self.respond({
                        "status": "error",
                        "message": "Unknown request",
                    })
                    continue

                # Validate recognition mode
                if request.get("mode") != "hinglish":
                    self.respond({
                        "status": "error",
                        "message": "Unsupported mode",
                    })
                    continue

                # Validate audio format
                if request.get("sample_rate") != SAMPLE_RATE:
                    self.respond({
                        "status": "error",
                        "message": "Expected 16000 Hz audio",
                    })
                    continue

                if request.get("channels") != 1:
                    self.respond({
                        "status": "error",
                        "message": "Expected mono audio",
                    })
                    continue

                if request.get("format") != "f32le":
                    self.respond({
                        "status": "error",
                        "message": "Expected f32le audio",
                    })
                    continue

                # Validate sample count
                sample_count = request.get("sample_count")

                if (
                    not isinstance(sample_count, int)
                    or isinstance(sample_count, bool)
                    or not 0 < sample_count <= SAMPLE_RATE * MAX_AUDIO_SECONDS
                ):
                    self.respond({
                        "status": "error",
                        "message": "Invalid sample count",
                    })
                    continue

                # Receive audio through local Unix socket
                payload = read_exact(
                    self.rfile,
                    sample_count * 4,
                )

                audio = np.frombuffer(
                    payload,
                    dtype="<f4",
                )

                if not np.isfinite(audio).all():
                    self.respond({
                        "status": "error",
                        "message": "Invalid audio samples",
                    })
                    continue

                # Load model only when first transcription arrives
                recognizer = load_model()

                # Let Whisper identify English-only speech while retaining
                # code-switching for Hinglish. Formatter output is Roman Hindi.
                try:
                    try:
                        transcription, info = _transcribe(recognizer, audio)
                    except Exception as error:
                        if ASR_DEVICE != "cuda":
                            raise
                        recognizer = fallback_to_cpu(error)
                        transcription, info = _transcribe(recognizer, audio)
                finally:
                    # The handler loop is long-lived; drop the local model
                    # reference so idle unload can actually release memory.
                    recognizer = None

                self.respond({
                    "status": "ok",
                    "text": transcription,
                    "language": info.language,
                })

            except Exception as error:
                print(
                    f"[ASR] Request failed: {error}",
                    flush=True,
                )

                self.respond({
                    "status": "error",
                    "message": str(error),
                })
            finally:
                active_requests -= 1
                last_activity = time.monotonic()

    def respond(self, data):
        response = json.dumps(data).encode("utf-8") + b"\n"

        self.wfile.write(response)
        self.wfile.flush()


if ASR_TCP_ADDR:
    class ASRServer(socketserver.ThreadingTCPServer):
        daemon_threads = True
        allow_reuse_address = True
else:
    class ASRServer(socketserver.ThreadingUnixStreamServer):
        daemon_threads = True


def _create_server():
    if ASR_TCP_ADDR:
        host, port_str = ASR_TCP_ADDR.rsplit(":", 1)
        return ASRServer((host, int(port_str)), ASRHandler), ASR_TCP_ADDR

    SOCKET_PATH.parent.mkdir(
        parents=True,
        exist_ok=True,
    )

    if SOCKET_PATH.exists():
        SOCKET_PATH.unlink()

    server = ASRServer(str(SOCKET_PATH), ASRHandler)
    os.chmod(SOCKET_PATH, 0o600)
    return server, str(SOCKET_PATH)


def main():
    server, listen_target = _create_server()
    with server:
        print(
            f"[ASR] Worker listening on {listen_target}",
            flush=True,
        )

        print("[ASR] Offline mode enabled.", flush=True)
        print(
            f"[ASR] Model directory: {MODEL_DIRECTORY}",
            flush=True,
        )
        print("[ASR] No model loaded yet.", flush=True)

        shutdown_started = threading.Event()
        parent_pid = os.getppid()

        def handle_shutdown(signum, frame):
            if shutdown_started.is_set():
                return

            shutdown_started.set()

            print(
                "\n[ASR] Graceful shutdown requested.",
                flush=True,
            )

            threading.Thread(
                target=server.shutdown,
                daemon=True,
            ).start()

        def monitor_parent():
            while not shutdown_started.wait(2):
                if os.getppid() != parent_pid:
                    print(
                        "[ASR] Parent Skript process exited; shutting down.",
                        flush=True,
                    )
                    handle_shutdown(None, None)
                    return

        def monitor_idle():
            global model
            while not shutdown_started.wait(5):
                if active_requests > 0:
                    continue
                if time.monotonic() - last_activity < IDLE_UNLOAD_SECONDS:
                    continue
                unloaded = False
                if model is not None:
                    model = None
                    unloaded = True
                if unload_formatter_model():
                    unloaded = True
                if unloaded:
                    gc.collect()
                    _release_free_memory()
                    print("[ASR] Unloaded idle models to free memory.", flush=True)

        signal.signal(signal.SIGTERM, handle_shutdown)
        signal.signal(signal.SIGINT, handle_shutdown)
        threading.Thread(target=monitor_parent, daemon=True).start()
        threading.Thread(target=monitor_idle, daemon=True).start()

        try:
            server.serve_forever()

        finally:
            print("[ASR] Cleaning up...", flush=True)

            server.server_close()
            if SOCKET_PATH is not None:
                SOCKET_PATH.unlink(missing_ok=True)

            print("[ASR] Shutdown complete.", flush=True)


if __name__ == "__main__":
    main()

