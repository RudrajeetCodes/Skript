
import json
import os
import signal
import socketserver
import threading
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
)


# Configuration
SOCKET_PATH = Path(os.environ["XDG_RUNTIME_DIR"]) / "skript-asr.sock"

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

ASR_DEVICE = "cpu"
ASR_COMPUTE_TYPE = "int8"

model = None


def load_model():
    global model

    if model is not None:
        return model

    print("[ASR] Loading Hinglish INT8 model...", flush=True)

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

    model = WhisperModel(
        str(MODEL_DIRECTORY),
        device=ASR_DEVICE,
        compute_type=ASR_COMPUTE_TYPE,
    )

    print("[ASR] Hinglish model loaded.", flush=True)

    return model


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
        while True:
            line = self.rfile.readline(65_537)

            if not line:
                break

            if len(line) > 65_536:
                break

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
                segments, info = recognizer.transcribe(
                    audio,
                    language="en",
                    beam_size=1,
                    without_timestamps=True,
                )

                transcription = "".join(
                    segment.text for segment in segments
                ).strip()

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

    def respond(self, data):
        response = json.dumps(data).encode("utf-8") + b"\n"

        self.wfile.write(response)
        self.wfile.flush()


class ASRServer(socketserver.ThreadingUnixStreamServer):
    daemon_threads = True


def main():
    SOCKET_PATH.parent.mkdir(
        parents=True,
        exist_ok=True,
    )

    if SOCKET_PATH.exists():
        SOCKET_PATH.unlink()

    with ASRServer(str(SOCKET_PATH), ASRHandler) as server:
        os.chmod(SOCKET_PATH, 0o600)

        print(
            f"[ASR] Worker listening on {SOCKET_PATH}",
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

        signal.signal(signal.SIGTERM, handle_shutdown)
        signal.signal(signal.SIGINT, handle_shutdown)
        threading.Thread(target=monitor_parent, daemon=True).start()

        try:
            server.serve_forever()

        finally:
            print("[ASR] Cleaning up...", flush=True)

            server.server_close()
            SOCKET_PATH.unlink(missing_ok=True)

            print("[ASR] Shutdown complete.", flush=True)


if __name__ == "__main__":
    main()

