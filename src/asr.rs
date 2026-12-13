
use serde_json::{json, Value};
use std::{
    env,
    error::Error,
    path::PathBuf,
    process::Stdio,
    time::Duration,
};

use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
    process::{Child, Command},
    time::{sleep, timeout},
};

use crate::audio_processor::ProcessedAudio;

const PYTHON_PATH: &str =
    "/home/nic/.local/share/skript/hinglish-test/.venv/bin/python";

pub struct AsrWorker {
    child: Child,
    socket_path: PathBuf,
}

impl AsrWorker {
    pub async fn start() -> Result<Self, Box<dyn Error + Send + Sync>> {
        let runtime_dir = env::var_os("XDG_RUNTIME_DIR")
            .ok_or("XDG_RUNTIME_DIR is not set")?;

        let socket_path = PathBuf::from(runtime_dir).join("skript-asr.sock");

        let project_dir = env::current_dir()?;
        let worker_script = project_dir.join("worker/main.py");

        if !worker_script.exists() {
            return Err("ASR worker script not found".into());
        }

        // Remove stale socket left by an earlier worker.
        if socket_path.exists() {
            std::fs::remove_file(&socket_path)?;
        }

        println!("[Skript] Starting Python ASR worker...");

        let child = Command::new(PYTHON_PATH)
            .arg(worker_script)
            .current_dir(project_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()?;

        let mut worker = Self {
            child,
            socket_path,
        };

        // Wait until the socket accepts connections.
        for _ in 0..100 {
            if let Some(status) = worker.child.try_wait()? {
                return Err(format!("ASR worker exited unexpectedly: {status}").into());
            }

            if UnixStream::connect(&worker.socket_path).await.is_ok() {
                println!("[Skript] Python ASR worker ready.");
                return Ok(worker);
            }

            sleep(Duration::from_millis(100)).await;
        }

        let _ = worker.child.kill().await;

        Err("ASR worker startup timed out".into())
    }

    pub async fn transcribe(
        &self,
        audio: &ProcessedAudio,
        mode: &str,
    ) -> Result<String, Box<dyn Error + Send + Sync>> {
        if mode != "hinglish" {
            return Err("Unsupported recognition mode".into());
        }

        if audio.sample_rate != 16_000 || audio.channels != 1 {
            return Err("ASR requires 16 kHz mono audio".into());
        }

        timeout(Duration::from_secs(120), async {
            let mut stream = UnixStream::connect(&self.socket_path).await?;

            let mut payload = Vec::with_capacity(audio.samples.len() * 4);

            for sample in &audio.samples {
                payload.extend_from_slice(&sample.to_le_bytes());
            }

            let request = json!({
                "type": "TRANSCRIBE",
                "mode": mode,
                "sample_rate": audio.sample_rate,
                "channels": audio.channels,
                "format": "f32le",
                "sample_count": audio.samples.len()
            });

            let mut header = serde_json::to_vec(&request)?;
            header.push(b'\n');

            stream.write_all(&header).await?;
            stream.write_all(&payload).await?;
            stream.flush().await?;

            let mut reader = BufReader::new(stream);
            let mut response = String::new();

            reader.read_line(&mut response).await?;

            if response.is_empty() {
                return Err("ASR worker closed the connection".into());
            }

            let result: Value = serde_json::from_str(&response)?;

            if result["status"] != "ok" {
                let message = result["message"]
                    .as_str()
                    .unwrap_or("Unknown ASR worker error");

                return Err(message.to_owned().into());
            }

            Ok(result["text"].as_str().unwrap_or("").to_owned())
        })
        .await
        .map_err(|_| "ASR request timed out")?
    }

    pub async fn shutdown(mut self) {
        println!("[Skript] Stopping Python ASR worker...");

        let _ = self.child.kill().await;
        let _ = self.child.wait().await;

        println!("[Skript] Python ASR worker stopped.");
    }
}
