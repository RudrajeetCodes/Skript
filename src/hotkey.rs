
use std::env;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
use ashpd::{register_host_app, AppID};
use futures_util::StreamExt;

use tokio::{
    io::AsyncWriteExt,
    net::UnixStream,
    process::Command,
    sync::Mutex,
    task::JoinHandle,
    time::{interval, sleep, Duration},
};

use crate::audio::AudioRecorder;
use crate::audio_processor::preprocess;

const SHORTCUT_ID: &str = "skript-push-to-talk-v2";
const EXTENSION_ID: &str = "skript-overlay@local";
const APP_ID: &str = "io.github.rudrajeetcodes.skript";
const DEFAULT_MICROPHONE: &str = "Default Microphone";

struct OverlayClient {
    socket_path: PathBuf,
    recovery_lock: Mutex<()>,
}

impl OverlayClient {
    async fn connect() -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let runtime_dir =
            env::var_os("XDG_RUNTIME_DIR").ok_or("XDG_RUNTIME_DIR is not set")?;

        let socket_path = PathBuf::from(runtime_dir).join("skript-overlay.sock");

        for _ in 0..50 {
            if let Ok(stream) = UnixStream::connect(&socket_path).await {
                drop(stream);

                println!("[Skript] Overlay socket ready.");

                return Ok(Self {
                    socket_path,
                    recovery_lock: Mutex::new(()),
                });
            }

            sleep(Duration::from_millis(100)).await;
        }

        Err("Could not connect to GNOME overlay socket".into())
    }

    async fn send_once(
        &self,
        command: &str,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let mut stream = UnixStream::connect(&self.socket_path).await?;
        let message = format!("{command}\n");

        stream.write_all(message.as_bytes()).await?;
        stream.shutdown().await?;

        Ok(())
    }

    async fn recover(&self) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        println!("[Skript] Recovering GNOME overlay...");

        let _ = Command::new("gnome-extensions")
            .args(["disable", EXTENSION_ID])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;

        let status = Command::new("gnome-extensions")
            .args(["enable", EXTENSION_ID])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await?;

        if !status.success() {
            return Err("Could not restart GNOME overlay".into());
        }

        for _ in 0..50 {
            if let Ok(stream) = UnixStream::connect(&self.socket_path).await {
                drop(stream);
                println!("[Skript] GNOME overlay recovered.");
                return Ok(());
            }

            sleep(Duration::from_millis(100)).await;
        }

        Err("GNOME overlay socket did not recover".into())
    }

    async fn send(&self, command: &str) {
        if self.send_once(command).await.is_ok() {
            return;
        }

        eprintln!("[Skript] Overlay unavailable while sending {command}.");

        let _guard = self.recovery_lock.lock().await;

        if UnixStream::connect(&self.socket_path).await.is_err() {
            if let Err(error) = self.recover().await {
                eprintln!("[Skript] Overlay recovery failed: {error}");
                return;
            }
        }

        if let Err(error) = self.send_once(command).await {
            eprintln!("[Skript] Overlay command failed after recovery: {error}");
        }
    }
}

async fn ensure_overlay() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    println!("[Skript] Starting GNOME overlay...");

    let status = Command::new("gnome-extensions")
        .args(["enable", EXTENSION_ID])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await?;

    if !status.success() {
        return Err("Could not enable Skript GNOME extension".into());
    }

    let runtime_dir =
        env::var_os("XDG_RUNTIME_DIR").ok_or("XDG_RUNTIME_DIR is not set")?;

    let socket_path = PathBuf::from(runtime_dir).join("skript-overlay.sock");

    for _ in 0..50 {
        if let Ok(stream) = UnixStream::connect(&socket_path).await {
            drop(stream);
            println!("[Skript] Overlay ready.");
            return Ok(());
        }

        sleep(Duration::from_millis(100)).await;
    }

    Err("GNOME overlay socket did not become available".into())
}

fn start_waveform_sender(
    level: Arc<AtomicU32>,
    overlay: Arc<OverlayClient>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = interval(Duration::from_millis(50));

        loop {
            ticker.tick().await;
            let rms = f32::from_bits(level.load(Ordering::Relaxed));
            overlay.send(&format!("LEVEL:{rms:.4}")).await;
        }
    })
}

fn start_overlay_heartbeat(overlay: Arc<OverlayClient>) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = interval(Duration::from_secs(1));

        loop {
            ticker.tick().await;
            overlay.send("HEARTBEAT").await;
        }
    })
}

pub async fn run() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let asr_worker = crate::asr::AsrWorker::start().await?;

    ensure_overlay().await?;

    let overlay = Arc::new(OverlayClient::connect().await?);

    println!("[Skript] Registering application with desktop portal...");

    let app_id: AppID = APP_ID.try_into()?;
    register_host_app(app_id).await?;

    println!("[Skript] Application registered.");
    println!("[Skript] Initializing global shortcut portal...");

    let portal = GlobalShortcuts::new().await?;
    let session = portal.create_session().await?;

    let mut activated = portal.receive_activated().await?;
    let mut deactivated = portal.receive_deactivated().await?;

    // Load shortcut from persistent configuration.
    let keybind = crate::config::load_keybind();

    println!("[Skript] Configured shortcut: {keybind}");

    let shortcut =
        NewShortcut::new(SHORTCUT_ID, "Hold to record with Skript")
            .preferred_trigger(Some(keybind.as_str()));

    let request = portal.bind_shortcuts(&session, &[shortcut], None).await?;
    let response = request.response()?;

    println!("[Skript] Shortcut registered.");

    for shortcut in response.shortcuts() {
        println!(
            "[Skript] {} → {}",
            shortcut.id(),
            shortcut.trigger_description()
        );
    }

    println!("[Skript] Hold your shortcut to record. Release to transcribe.");

    let heartbeat_task = start_overlay_heartbeat(Arc::clone(&overlay));

    let mut is_recording = false;
    let mut recorder: Option<AudioRecorder> = None;
    let mut waveform_task: Option<JoinHandle<()>> = None;

    loop {
        tokio::select! {
            Some(event) = activated.next() => {
                println!("[Skript] HOTKEY ACTIVATED");

                if event.shortcut_id() == SHORTCUT_ID && !is_recording {
                    let selected_microphone = crate::config::load_microphone();

                    let microphone = if selected_microphone == DEFAULT_MICROPHONE {
                        None
                    } else {
                        Some(selected_microphone.as_str())
                    };

                    println!(
                        "[Skript] Selected microphone: {}",
                        selected_microphone
                    );

                    match AudioRecorder::start_with_device(microphone) {
                        Ok(audio_recorder) => {
                            let level = audio_recorder.level_handle();

                            recorder = Some(audio_recorder);
                            is_recording = true;

                            println!("[Skript] RECORDING START");

                            overlay.send("START").await;

                            waveform_task = Some(
                                start_waveform_sender(
                                    level,
                                    Arc::clone(&overlay),
                                )
                            );
                        }

                        Err(error) => {
                            eprintln!(
                                "[Skript] Could not start recording: {error}"
                            );
                        }
                    }
                }
            }

            Some(event) = deactivated.next() => {
                println!("[Skript] HOTKEY DEACTIVATED");

                if event.shortcut_id() == SHORTCUT_ID && is_recording {
                    is_recording = false;

                    if let Some(task) = waveform_task.take() {
                        task.abort();
                    }

                    if let Some(audio_recorder) = recorder.take() {
                        let audio = audio_recorder.stop();

                        println!("[Skript] RECORDING STOP");

                        println!(
                            "[Skript] Captured {:.2} seconds ({} samples).",
                            audio.duration_seconds(),
                            audio.samples.len()
                        );

                        overlay.send("PROCESSING").await;

                        let success = match preprocess(&audio) {
                            Ok(processed) => {
                                println!(
                                    "[Skript] Audio ready: {:.2}s, {} Hz, {} samples.",
                                    processed.duration_seconds(),
                                    processed.sample_rate,
                                    processed.samples.len()
                                );

                                println!(
                                    "[Skript] Sending audio to ASR worker..."
                                );

                                match asr_worker
                                    .transcribe(&processed, "hinglish")
                                    .await
                                {
                                    Ok(text) => {
                                        println!(
                                            "[Skript] TRANSCRIPTION: {text}"
                                        );

                                        match crate::injector::inject_text(&text).await {
                                            Ok(()) => true,

                                            Err(error) => {
                                                eprintln!(
                                                    "[Skript] Text injection failed: {error}"
                                                );
                                                false
                                            }
                                        }
                                    }

                                    Err(error) => {
                                        eprintln!(
                                            "[Skript] Transcription failed: {error}"
                                        );
                                        false
                                    }
                                }
                            }

                            Err(error) => {
                                eprintln!(
                                    "[Skript] Audio preprocessing failed: {error}"
                                );
                                false
                            }
                        };

                        if success {
                            overlay.send("SUCCESS").await;
                        } else {
                            overlay.send("ERROR").await;
                        }
                    }
                }
            }

            _ = tokio::signal::ctrl_c() => {
                println!("\n[Skript] Shutting down...");

                if let Some(task) = waveform_task.take() {
                    task.abort();
                }

                if let Some(audio_recorder) = recorder.take() {
                    let _ = audio_recorder.stop();
                }

                break;
            }
        }
    }

    heartbeat_task.abort();

    overlay.send("STOP").await;

    asr_worker.shutdown().await;

    println!("[Skript] Shutdown complete.");

    Ok(())
}
