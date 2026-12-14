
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
    sync::Mutex,
    time::{sleep, timeout},
};

use crate::audio_processor::ProcessedAudio;

const PYTHON_PATH: &str =
    "/home/nic/.local/share/skript/hinglish-test/.venv/bin/python";

const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

pub struct AsrWorker {
    child: Mutex<Child>,
    socket_path: PathBuf,
    worker_script: PathBuf,
    project_dir: PathBuf,
}

impl AsrWorker {
    pub async fn start() -> Result<Self, Box<dyn Error + Send + Sync>> {
        let runtime_dir = env::var_os("XDG_RUNTIME_DIR")
            .ok_or("XDG_RUNTIME_DIR is not set")?;

        let socket_path = PathBuf::from(runtime_dir)
            .join("skript-asr.sock");

        let project_dir = env::current_dir()?;
        let worker_script = project_dir.join("worker/main.py");

        if !worker_script.exists() {
            return Err("ASR worker script not found".into());
        }

        let child = Self::spawn_worker(
            &socket_path,
            &worker_script,
            &project_dir,
        )
        .await?;

        Ok(Self {
            child: Mutex::new(child),
            socket_path,
            worker_script,
            project_dir,
        })
    }

    async fn spawn_worker(
        socket_path: &PathBuf,
        worker_script: &PathBuf,
        project_dir: &PathBuf,
    ) -> Result<Child, Box<dyn Error + Send + Sync>> {
        if socket_path.exists() {
            std::fs::remove_file(socket_path)?;
        }

        println!("[Skript] Starting Python ASR worker...");

        let mut child = Command::new(PYTHON_PATH)
            .arg(worker_script)
            .current_dir(project_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()?;

        for _ in 0..100 {
            if let Some(status) = child.try_wait()? {
                return Err(
                    format!("ASR worker exited unexpectedly: {status}").into()
                );
            }

            if UnixStream::connect(socket_path).await.is_ok() {
                println!("[Skript] Python ASR worker ready.");
                return Ok(child);
            }

            sleep(Duration::from_millis(100)).await;
        }

        let _ = child.kill().await;
        let _ = child.wait().await;

        Err("ASR worker startup timed out".into())
    }

    async fn ensure_running(
        &self,
        child: &mut Child,
    ) -> Result<bool, Box<dyn Error + Send + Sync>> {
        if let Some(status) = child.try_wait()? {
            eprintln!(
                "[Skript] ASR worker exited ({status}). Restarting..."
            );

            *child = Self::spawn_worker(
                &self.socket_path,
                &self.worker_script,
                &self.project_dir,
            )
            .await?;

            return Ok(true);
        }

        Ok(false)
    }

    async fn send_transcription(
        &self,
        audio: &ProcessedAudio,
        mode: &str,
    ) -> Result<String, Box<dyn Error + Send + Sync>> {
        timeout(REQUEST_TIMEOUT, async {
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
        .map_err(|_| -> Box<dyn Error + Send + Sync> {
            Box::new(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "ASR request timed out",
            ))
        })?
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

        let mut child = self.child.lock().await;

        self.ensure_running(&mut child).await?;

        match self.send_transcription(audio, mode).await {
            Ok(text) => Ok(text),

            Err(first_error) => {
                let worker_exited = child.try_wait()?.is_some();

                let timed_out = first_error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|error| {
                        error.kind() == std::io::ErrorKind::TimedOut
                    });

                if worker_exited || timed_out {
                    if timed_out && !worker_exited {
                        eprintln!(
                            "[Skript] ASR worker timed out. Terminating..."
                        );

                        child.kill().await?;
                        let _ = child.wait().await;
                    }

                    eprintln!("[Skript] Restarting ASR worker...");

                    *child = Self::spawn_worker(
                        &self.socket_path,
                        &self.worker_script,
                        &self.project_dir,
                    )
                    .await?;

                    println!("[Skript] Retrying transcription...");

                    self.send_transcription(audio, mode).await
                } else {
                    Err(first_error)
                }
            }
        }
    }

    pub async fn shutdown(mut self) {
        println!("[Skript] Stopping Python ASR worker...");

        let child = self.child.get_mut();

        let _ = child.kill().await;
        let _ = child.wait().await;

        println!("[Skript] Python ASR worker stopped.");
    }
}
