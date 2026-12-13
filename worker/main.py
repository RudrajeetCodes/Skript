import array
import json
import os
import socketserver
from pathlib import Path

import numpy as np
from faster_whisper import WhisperModel
from huggingface_hub import snapshot_download

SOCKET_PATH = Path(os.environ["XDG_RUNTIME_DIR"]) / "skript-asr.sock"

MODEL_REPO = "abhishekgautamm/whisper-base-hinglish"
SAMPLE_RATE = 16_000

model = None


def load_model():
    global model

    if model is not None:
        return model

    print("[ASR] Loading Hinglish INT8 model...", flush=True)

    model_path = snapshot_download(
        repo_id=MODEL_REPO,
        allow_patterns=["ct2/int8/*"],
        local_files_only=True,
    )

    model = WhisperModel(
        str(Path(model_path) / "ct2" / "int8"),
        device="cpu",
        compute_type="int8",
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

                if request_type == "PING":
                    self.respond({"status": "ok", "message": "ASR worker ready"})
                    continue

                if request_type != "TRANSCRIBE":
                    self.respond({"status": "error", "message": "Unknown request"})
                    continue

                if request.get("mode") != "hinglish":
                    self.respond({"status": "error", "message": "Unsupported mode"})
                    continue

                if request.get("sample_rate") != SAMPLE_RATE:
                    self.respond(
                        {"status": "error", "message": "Expected 16000 Hz audio"}
                    )
                    continue

                if request.get("channels") != 1:
                    self.respond({"status": "error", "message": "Expected mono audio"})
                    continue

                if request.get("format") != "f32le":
                    self.respond({"status": "error", "message": "Expected f32le audio"})
                    continue

                sample_count = request.get("sample_count")

                if (
                    not isinstance(sample_count, int)
                    or not 0 < sample_count <= 16_000 * 600
                ):
                    self.respond({"status": "error", "message": "Invalid sample count"})
                    continue

                payload = read_exact(self.rfile, sample_count * 4)

                audio = np.frombuffer(payload, dtype="<f4")

                if not np.isfinite(audio).all():
                    self.respond(
                        {"status": "error", "message": "Invalid audio samples"}
                    )
                    continue

                recognizer = load_model()

                segments, info = recognizer.transcribe(
                    audio,
                    language="en",
                    beam_size=1,
                    without_timestamps=True,
                )

                transcription = "".join(segment.text for segment in segments).strip()

                self.respond(
                    {
                        "status": "ok",
                        "text": transcription,
                        "language": info.language,
                    }
                )

            except Exception as error:
                self.respond(
                    {
                        "status": "error",
                        "message": str(error),
                    }
                )

    def respond(self, data):
        self.wfile.write(json.dumps(data).encode("utf-8") + b"\n")
        self.wfile.flush()


class ASRServer(socketserver.ThreadingUnixStreamServer):
    daemon_threads = True


def main():
    SOCKET_PATH.parent.mkdir(parents=True, exist_ok=True)

    if SOCKET_PATH.exists():
        SOCKET_PATH.unlink()

    with ASRServer(str(SOCKET_PATH), ASRHandler) as server:
        os.chmod(SOCKET_PATH, 0o600)

        print(f"[ASR] Worker listening on {SOCKET_PATH}", flush=True)
        print("[ASR] No model loaded yet.", flush=True)

        try:
            server.serve_forever()
        except KeyboardInterrupt:
            print("\n[ASR] Shutting down...", flush=True)
        finally:
            server.server_close()
            SOCKET_PATH.unlink(missing_ok=True)


if __name__ == "__main__":
    main()
