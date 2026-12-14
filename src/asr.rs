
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

const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

pub struct AsrWorker {
    child: Mutex<Child>,
    socket_path: PathBuf,
    worker_script: PathBuf,
    project_dir: PathBuf,
    python_path: PathBuf,
}

fn resolve_python(
    project_dir: &PathBuf,
) -> Result<PathBuf, Box<dyn Error + Send + Sync>> {
    // 1. Explicit user override.
    if let Some(path) = env::var_os("SKRIPT_PYTHON") {
        let path = PathBuf::from(path);

        if path.is_file() {
            return Ok(path);
        }

        return Err(
            "SKRIPT_PYTHON points to an invalid Python executable".into()
        );
    }

    // 2. Project-local virtual environment.
    let project_python = project_dir.join(".venv/bin/python");

    if project_python.is_file() {
        return Ok(project_python);
    }

    // 3. Existing Skript data directory.
    let data_dir = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("HOME")
                .map(|home| PathBuf::from(home).join(".local/share"))
        });

    if let Some(data_dir) = data_dir {
        let python = data_dir
            .join("skript/hinglish-test/.venv/bin/python");

        if python.is_file() {
            return Ok(python);
        }
    }

    // 4. System Python fallback.
    Ok(PathBuf::from("python3"))
}

impl AsrWorker {
    pub async fn start() -> Result<Self, Box<dyn Error + Send + Sync>> {
        let runtime_dir = env::var_os("XDG_RUNTIME_DIR")
            .ok_or("XDG_RUNTIME_DIR is not set")?;

        let socket_path = PathBuf::from(runtime_dir)
            .join("skript-asr.sock");

        let project_dir = env::current_dir()?;

        let worker_script = project_dir.join("worker/main.py");

        if !worker_script.is_file() {
            return Err("ASR worker script not found".into());
        }

        let python_path = resolve_python(&project_dir)?;

        println!(
            "[Skript] Using Python: {}",
            python_path.display()
        );

        let child = Self::spawn_worker(
            &socket_path,
            &worker_script,
            &project_dir,
            &python_path,
        )
        .await?;

        Ok(Self {
            child: Mutex::new(child),
            socket_path,
            worker_script,
            project_dir,
            python_path,
        })
    }

    async fn spawn_worker(
        socket_path: &PathBuf,
        worker_script: &PathBuf,
        project_dir: &PathBuf,
        python_path: &PathBuf,
    ) -> Result<Child, Box<dyn Error + Send + Sync>> {
        if socket_path.exists() {
            std::fs::remove_file(socket_path)?;
        }

        println!("[Skript] Starting Python ASR worker...");

        let mut child = Command::new(python_path)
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

            if let Ok(stream) = UnixStream::connect(socket_path).await {
                drop(stream);

                println!("[Skript] Python ASR worker ready.");

                return Ok(child);
            }

            sleep(Duration::from_millis(100)).await;
        }

        let _ = child.kill().await;
        let _ = child.wait().await;

        Err("ASR worker startup timed out".into())
    }

    async fn terminate_worker(child: &mut Child) {
        if child.try_wait().ok().flatten().is_some() {
            return;
        }

        let Some(pid) = child.id() else {
            let _ = child.wait().await;
            return;
        };

        println!("[Skript] Requesting graceful ASR shutdown...");

        let _ = Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;

        match timeout(SHUTDOWN_TIMEOUT, child.wait()).await {
            Ok(Ok(_)) => {
                println!("[Skript] ASR worker stopped gracefully.");
            }

            Ok(Err(error)) => {
                eprintln!(
                    "[Skript] Error waiting for ASR worker: {error}"
                );
            }

            Err(_) => {
                eprintln!(
                    "[Skript] Graceful shutdown timed out. Force killing worker..."
                );

                let _ = child.kill().await;
                let _ = child.wait().await;
            }
        }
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
                &self.python_path,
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
            let mut stream =
                UnixStream::connect(&self.socket_path).await?;

            let mut payload =
                Vec::with_capacity(audio.samples.len() * 4);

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
                return Err(
                    "ASR worker closed the connection".into()
                );
            }

            let result: Value =
                serde_json::from_str(&response)?;

            if result["status"] != "ok" {
                let message = result["message"]
                    .as_str()
                    .unwrap_or("Unknown ASR worker error");

                return Err(message.to_owned().into());
            }

            Ok(
                result["text"]
                    .as_str()
                    .unwrap_or("")
                    .to_owned()
            )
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
            return Err(
                "ASR requires 16 kHz mono audio".into()
            );
        }

        let mut child = self.child.lock().await;

        self.ensure_running(&mut child).await?;

        match self.send_transcription(audio, mode).await {
            Ok(text) => Ok(text),

            Err(first_error) => {
                let worker_exited =
                    child.try_wait()?.is_some();

                let timed_out = first_error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|error| {
                        error.kind()
                            == std::io::ErrorKind::TimedOut
                    });

                if worker_exited || timed_out {
                    if timed_out && !worker_exited {
                        eprintln!(
                            "[Skript] ASR worker timed out. Terminating..."
                        );

                        Self::terminate_worker(&mut child).await;
                    }

                    eprintln!(
                        "[Skript] Restarting ASR worker..."
                    );

                    *child = Self::spawn_worker(
                        &self.socket_path,
                        &self.worker_script,
                        &self.project_dir,
                        &self.python_path,
                    )
                    .await?;

                    println!(
                        "[Skript] Retrying transcription..."
                    );

                    self.send_transcription(audio, mode).await
                } else {
                    Err(first_error)
                }
            }
        }
    }

    pub async fn shutdown(mut self) {
        println!(
            "[Skript] Stopping Python ASR worker..."
        );

        let child = self.child.get_mut();

        Self::terminate_worker(child).await;

        println!(
            "[Skript] Python ASR worker stopped."
        );
    }
}
