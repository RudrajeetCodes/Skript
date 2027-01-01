use serde_json::{json, Value};
use std::{
    env,
    error::Error,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

#[cfg(unix)]
use tokio::net::UnixStream as WorkerStream;
#[cfg(windows)]
use tokio::net::TcpStream as WorkerStream;

use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, Command},
    sync::Mutex,
    time::{sleep, timeout},
};

use crate::audio_processor::ProcessedAudio;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
const FORMAT_TIMEOUT: Duration = Duration::from_secs(45);
const STATUS_TIMEOUT: Duration = Duration::from_secs(5);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

type WorkerResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

#[derive(Debug, Clone)]
pub struct WorkerStatus {
    pub gpu_active: bool,
    pub model_loaded: bool,
    pub formatter_model_loaded: bool,
}

pub struct AsrWorker {
    child: Mutex<Child>,
    socket_path: PathBuf,
    worker_script: PathBuf,
    data_dir: PathBuf,
    python_path: PathBuf,
}

fn contains_worker(directory: &Path) -> bool {
    directory.join("worker/main.py").is_file()
}

fn resolve_data_dir() -> WorkerResult<PathBuf> {
    // 1. Explicit installation directory override.
    if let Some(path) = env::var_os("SKRIPT_DATA_DIR") {
        let path = PathBuf::from(path);

        if contains_worker(&path) {
            return Ok(path);
        }

        return Err("SKRIPT_DATA_DIR does not contain worker/main.py".into());
    }

    // 2. Resolve relative to the running executable.
    let executable = env::current_exe()?;
    let executable_dir = executable
        .parent()
        .ok_or("Cannot determine executable directory")?;

    if contains_worker(executable_dir) {
        return Ok(executable_dir.to_path_buf());
    }

    // Standard installation: bin/skript and worker/main.py.
    if let Some(parent) = executable_dir.parent() {
        if contains_worker(parent) {
            return Ok(parent.to_path_buf());
        }
    }

    // 3. Development fallback.
    for ancestor in executable.ancestors() {
        if contains_worker(ancestor) {
            return Ok(ancestor.to_path_buf());
        }
    }

    Err("Could not locate Skript application resources".into())
}

fn resolve_python(data_dir: &Path) -> WorkerResult<PathBuf> {
    // 1. Explicit Python override.
    if let Some(path) = env::var_os("SKRIPT_PYTHON") {
        let path = PathBuf::from(path);

        if path.is_file() {
            return Ok(path);
        }

        return Err("SKRIPT_PYTHON points to an invalid Python executable".into());
    }

    // 2. Installed isolated environment.
    #[cfg(windows)]
    let installed_python = data_dir.join("venv/Scripts/python.exe");
    #[cfg(not(windows))]
    let installed_python = data_dir.join("venv/bin/python");

    if installed_python.is_file() {
        return Ok(installed_python);
    }

    // 3. Project-local development environment.
    #[cfg(windows)]
    let development_python = data_dir.join(".venv/Scripts/python.exe");
    #[cfg(not(windows))]
    let development_python = data_dir.join(".venv/bin/python");

    if development_python.is_file() {
        return Ok(development_python);
    }

    // 4. Existing Hinglish development environment.
    let data_home = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")));

    if let Some(data_home) = data_home {
        let legacy_python = data_home.join("skript/hinglish-test/.venv/bin/python");

        if legacy_python.is_file() {
            return Ok(legacy_python);
        }
    }

    // 5. System Python fallback.
    #[cfg(windows)]
    return Ok(PathBuf::from("python"));
    #[cfg(not(windows))]
    return Ok(PathBuf::from("python3"));
}

#[cfg(windows)]
const WINDOWS_ASR_ADDR: &str = "127.0.0.1:47892";

async fn connect_worker(socket_path: &Path) -> std::io::Result<WorkerStream> {
    #[cfg(unix)]
    {
        WorkerStream::connect(socket_path).await
    }
    #[cfg(windows)]
    {
        let _ = socket_path;
        WorkerStream::connect(WINDOWS_ASR_ADDR).await
    }
}

impl AsrWorker {
    pub async fn start() -> WorkerResult<Self> {
        #[cfg(unix)]
        let socket_path = {
            let runtime_dir =
                env::var_os("XDG_RUNTIME_DIR").ok_or("XDG_RUNTIME_DIR is not set")?;
            PathBuf::from(runtime_dir).join("skript-asr.sock")
        };
        #[cfg(windows)]
        let socket_path = PathBuf::from(WINDOWS_ASR_ADDR);

        let data_dir = resolve_data_dir()?;
        let worker_script = data_dir.join("worker/main.py");
        let python_path = resolve_python(&data_dir)?;

        println!("[Skript] Application directory: {}", data_dir.display());

        println!("[Skript] Using Python: {}", python_path.display());

        let child =
            Self::spawn_worker(&socket_path, &worker_script, &data_dir, &python_path).await?;

        Ok(Self {
            child: Mutex::new(child),
            socket_path,
            worker_script,
            data_dir,
            python_path,
        })
    }

    async fn spawn_worker(
        socket_path: &Path,
        worker_script: &Path,
        data_dir: &Path,
        python_path: &Path,
    ) -> WorkerResult<Child> {
        #[cfg(unix)]
        if socket_path.exists() {
            std::fs::remove_file(socket_path)?;
        }

        println!("[Skript] Starting Python ASR worker...");

        let mut cmd = Command::new(python_path);
        cmd.arg(worker_script)
            .current_dir(data_dir);
        #[cfg(windows)]
        {
            cmd.env("SKRIPT_ASR_TCP", WINDOWS_ASR_ADDR);
            cmd.creation_flags(0x08000000);
        }
        let mut child = cmd
            .env(
                "SKRIPT_FORMATTER_ENABLED",
                if crate::config::load_processing() {
                    "1"
                } else {
                    "0"
                },
            )
            .env(
                "SKRIPT_USE_GPU",
                if crate::hotkey_common::gpu_acceleration_enabled() {
                    "1"
                } else {
                    "0"
                },
            )
            .stdin(Stdio::null())
            .stdout(if cfg!(all(windows, not(debug_assertions))) {
                Stdio::null()
            } else {
                Stdio::inherit()
            })
            .stderr(if cfg!(all(windows, not(debug_assertions))) {
                Stdio::null()
            } else {
                Stdio::inherit()
            })
            .kill_on_drop(true)
            .spawn()?;

        for _ in 0..300 {
            if let Some(status) = child.try_wait()? {
                return Err(format!("ASR worker exited unexpectedly: {status}").into());
            }

            if let Ok(stream) = connect_worker(socket_path).await {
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

        #[cfg(windows)]
        {
            println!("[Skript] Stopping ASR worker...");
            let _ = child.kill().await;
            let _ = child.wait().await;
            return;
        }

        #[cfg(unix)]
        {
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
                    eprintln!("[Skript] Error waiting for ASR worker: {error}");
                }

                Err(_) => {
                    eprintln!("[Skript] Graceful shutdown timed out. Force killing worker...");

                    let _ = child.kill().await;
                    let _ = child.wait().await;
                }
            }
        }
    }

    async fn ensure_running(&self, child: &mut Child) -> WorkerResult<bool> {
        if let Some(status) = child.try_wait()? {
            eprintln!("[Skript] ASR worker exited ({status}). Restarting...");

            *child = Self::spawn_worker(
                &self.socket_path,
                &self.worker_script,
                &self.data_dir,
                &self.python_path,
            )
            .await?;

            return Ok(true);
        }

        Ok(false)
    }

    async fn send_status_request(&self) -> WorkerResult<WorkerStatus> {
        timeout(STATUS_TIMEOUT, async {
            let mut stream = connect_worker(&self.socket_path).await?;
            let request = json!({ "type": "STATUS" });
            let mut header = serde_json::to_vec(&request)?;
            header.push(b'\n');
            stream.write_all(&header).await?;
            stream.flush().await?;

            let mut reader = BufReader::new(stream);
            let mut response = String::new();
            reader.read_line(&mut response).await?;

            if response.is_empty() {
                return Err("ASR worker closed the connection".into());
            }

            let result: Value = serde_json::from_str(&response)?;
            if result["status"] != "ok" {
                let message = result["message"].as_str().unwrap_or("Unknown ASR worker error");
                return Err(message.to_owned().into());
            }

            Ok(WorkerStatus {
                gpu_active: result["gpu_active"].as_bool().unwrap_or(false),
                model_loaded: result["model_loaded"].as_bool().unwrap_or(false),
                formatter_model_loaded: result["formatter_model_loaded"]
                    .as_bool()
                    .unwrap_or(false),
            })
        })
        .await
        .map_err(|_| -> Box<dyn Error + Send + Sync> {
            Box::new(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "ASR status request timed out",
            ))
        })?
    }

    pub async fn status(&self) -> WorkerResult<WorkerStatus> {
        let mut child = self.child.lock().await;
        self.ensure_running(&mut child).await?;
        self.send_status_request().await
    }

    pub async fn stop_for_idle(&self) {
        let mut child = self.child.lock().await;

        if child.try_wait().ok().flatten().is_some() {
            return;
        }

        println!("[Skript] Stopping idle Python ASR worker to release resources...");
        Self::terminate_worker(&mut child).await;
    }

    pub async fn restart(&self) -> WorkerResult<WorkerStatus> {
        let mut child = self.child.lock().await;
        Self::terminate_worker(&mut child).await;
        *child = Self::spawn_worker(
            &self.socket_path,
            &self.worker_script,
            &self.data_dir,
            &self.python_path,
        )
        .await?;
        self.send_status_request().await
    }

    async fn send_transcription(&self, audio: &ProcessedAudio, mode: &str) -> WorkerResult<String> {
        timeout(REQUEST_TIMEOUT, async {
            let mut stream = connect_worker(&self.socket_path).await?;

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

    pub async fn transcribe(&self, audio: &ProcessedAudio, mode: &str) -> WorkerResult<String> {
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
                    .is_some_and(|error| error.kind() == std::io::ErrorKind::TimedOut);

                if worker_exited || timed_out {
                    if timed_out && !worker_exited {
                        eprintln!("[Skript] ASR worker timed out. Terminating...");

                        Self::terminate_worker(&mut child).await;
                    }

                    eprintln!("[Skript] Restarting ASR worker...");

                    *child = Self::spawn_worker(
                        &self.socket_path,
                        &self.worker_script,
                        &self.data_dir,
                        &self.python_path,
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

    async fn send_format_request(&self, text: &str) -> WorkerResult<String> {
        timeout(FORMAT_TIMEOUT, async {
            let mut stream = connect_worker(&self.socket_path).await?;
            let request = json!({
                "type": "FORMAT_TEXT",
                "text": text,
            });
            let mut header = serde_json::to_vec(&request)?;
            header.push(b'\n');
            stream.write_all(&header).await?;
            stream.flush().await?;

            let mut reader = BufReader::new(stream);
            let mut response = String::new();
            reader.read_line(&mut response).await?;
            if response.is_empty() {
                return Err("Formatter worker closed the connection".into());
            }
            let result: Value = serde_json::from_str(&response)?;
            if result["status"] != "ok" {
                let message = result["message"].as_str().unwrap_or("Formatter failed");
                return Err(message.to_owned().into());
            }
            Ok(result["text"].as_str().unwrap_or("").to_owned())
        })
        .await
        .map_err(|_| -> Box<dyn Error + Send + Sync> {
            Box::new(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "Local formatter timed out",
            ))
        })?
    }

    /// Format an already-retained ASR transcript. Failure is returned to the
    /// caller so it can inject the original transcript without data loss.
    pub async fn format_text(&self, text: &str) -> WorkerResult<String> {
        if text.trim().is_empty() {
            return Ok(String::new());
        }

        let mut child = self.child.lock().await;
        self.ensure_running(&mut child).await?;
        match self.send_format_request(text).await {
            Ok(formatted) => Ok(formatted),
            Err(error) => {
                let timed_out = error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|value| value.kind() == std::io::ErrorKind::TimedOut);
                if timed_out {
                    eprintln!("[Skript] Local formatter timed out; restarting worker.");
                    Self::terminate_worker(&mut child).await;
                    match Self::spawn_worker(
                        &self.socket_path,
                        &self.worker_script,
                        &self.data_dir,
                        &self.python_path,
                    )
                    .await
                    {
                        Ok(restarted) => *child = restarted,
                        Err(restart_error) => {
                            eprintln!("[Skript] Worker restart failed: {restart_error}");
                        }
                    }
                }
                Err(error)
            }
        }
    }

    pub async fn shutdown(mut self) {
        println!("[Skript] Stopping Python ASR worker...");

        let child = self.child.get_mut();

        Self::terminate_worker(child).await;

        println!("[Skript] Python ASR worker stopped.");
    }
}
