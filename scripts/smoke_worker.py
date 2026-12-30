import json
import os
import pathlib
import socket
import struct
import subprocess
import sys
import time

ROOT = pathlib.Path(__file__).resolve().parent.parent
PORT = int(os.environ.get("SKRIPT_SMOKE_PORT", "47893"))
TRANSCRIBE = "--transcribe" in sys.argv


def request(connection, payload: dict, body: bytes = b""):
    stream = connection.makefile("rwb")
    stream.write(json.dumps(payload).encode("utf-8") + b"\n")
    if body:
        stream.write(body)
    stream.flush()
    line = stream.readline()
    if not line:
        raise RuntimeError("Worker closed the connection")
    return json.loads(line.decode("utf-8"))


def main():
    env = os.environ.copy()
    env["SKRIPT_ASR_TCP"] = f"127.0.0.1:{PORT}"
    env["SKRIPT_FORMATTER_ENABLED"] = "0"
    proc = subprocess.Popen(
        [sys.executable, str(ROOT / "worker" / "main.py")],
        cwd=str(ROOT),
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )

    try:
        deadline = time.monotonic() + 45.0
        last_error = None
        while time.monotonic() < deadline:
            if proc.poll() is not None:
                raise RuntimeError(f"Worker exited early with code {proc.returncode}")
            try:
                connection = socket.create_connection(("127.0.0.1", PORT), timeout=2.0)
                break
            except OSError as error:
                last_error = error
                time.sleep(0.2)
        else:
            raise RuntimeError(f"Worker did not start listening: {last_error}")

        with connection:
            connection.settimeout(180.0)
            ping = request(connection, {"type": "PING"})
            assert ping.get("status") == "ok", ping
            print("PING ok")

            status = request(connection, {"type": "STATUS"})
            assert status.get("status") == "ok", status
            assert "gpu_active" in status and "model_loaded" in status, status
            print("STATUS ok")

            if TRANSCRIBE:
                samples = [0.0] * 16_000
                body = struct.pack(f"<{len(samples)}f", *samples)
                result = request(
                    connection,
                    {
                        "type": "TRANSCRIBE",
                        "mode": "hinglish",
                        "sample_rate": 16_000,
                        "channels": 1,
                        "format": "f32le",
                        "sample_count": len(samples),
                    },
                    body,
                )
                assert result.get("status") == "ok", result
                assert isinstance(result.get("text"), str), result
                print("TRANSCRIBE ok")
    finally:
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=5)
        output = proc.stdout.read() if proc.stdout else ""
        if output:
            print(output, end="")


if __name__ == "__main__":
    main()
