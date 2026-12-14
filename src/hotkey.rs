
use std::env;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
use futures_util::StreamExt;

use tokio::{
    io::AsyncWriteExt,
    net::UnixStream,
    process::Command,
    task::JoinHandle,
    time::{interval, sleep, Duration},
};

use crate::audio::AudioRecorder;
use crate::audio_processor::preprocess;

const SHORTCUT_ID: &str = "skript-toggle-recording-v2";
const EXTENSION_ID: &str = "skript-overlay@local";

async fn ensure_overlay(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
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

    let socket_path =
        PathBuf::from(runtime_dir).join("skript-overlay.sock");

    for _ in 0..50 {
        if tokio::fs::metadata(&socket_path).await.is_ok() {
            println!("[Skript] Overlay ready.");
            return Ok(());
        }

        sleep(Duration::from_millis(100)).await;
    }

    Err("GNOME overlay socket did not become available".into())
}

async fn notify_overlay(command: &str) {
    let Some(runtime_dir) = env::var_os("XDG_RUNTIME_DIR") else {
        return;
    };

    let socket_path =
        PathBuf::from(runtime_dir).join("skript-overlay.sock");

    match UnixStream::connect(socket_path).await {
        Ok(mut stream) => {
            if let Err(error) = stream.write_all(command.as_bytes()).await {
                eprintln!("[Skript] Overlay communication failed: {error}");
            }
        }
        Err(error) => {
            eprintln!("[Skript] Cannot reach overlay: {error}");
        }
    }
}

fn start_waveform_sender(
    level: Arc<AtomicU32>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = interval(Duration::from_millis(33));

        loop {
            ticker.tick().await;

            let rms = f32::from_bits(
                level.load(Ordering::Relaxed)
            );

            notify_overlay(&format!("LEVEL:{rms:.4}")).await;
        }
    })
}

pub async fn run(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let asr_worker = crate::asr::AsrWorker::start().await?;

    ensure_overlay().await?;

    println!("[Skript] Initializing global shortcut portal...");

    let portal = GlobalShortcuts::new().await?;
    let session = portal.create_session().await?;

    let mut activated = portal.receive_activated().await?;
    let mut deactivated = portal.receive_deactivated().await?;

    let shortcut = NewShortcut::new(
        SHORTCUT_ID,
        "Start or stop Skript voice recording",
    )
    .preferred_trigger("<Control><Shift>l");

    let request = portal
        .bind_shortcuts(&session, &[shortcut], None)
        .await?;

    let response = request.response()?;

    println!("[Skript] Shortcut registered.");

    for shortcut in response.shortcuts() {
        println!(
            "[Skript] {} → {}",
            shortcut.id(),
            shortcut.trigger_description()
        );
    }

    println!("[Skript] Waiting for Ctrl + Shift + L...");

    let mut is_recording = false;
    let mut recorder: Option<AudioRecorder> = None;
    let mut waveform_task: Option<JoinHandle<()>> = None;

    loop {
        tokio::select! {
            Some(event) = activated.next() => {
                if event.shortcut_id() == SHORTCUT_ID && !is_recording {
                    match AudioRecorder::start() {
                        Ok(audio_recorder) => {
                            let level = audio_recorder.level_handle();

                            recorder = Some(audio_recorder);
                            is_recording = true;

                            println!("[Skript] RECORDING START");

                            notify_overlay("START").await;

                            waveform_task = Some(
                                start_waveform_sender(level)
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

                        notify_overlay("PROCESSING").await;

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
                                        println!("[Skript] TRANSCRIPTION: {text}");

                                        match crate::injector::inject_text(&text).await {
                                            Ok(()) => true,

                                            Err(error) => {
                                                eprintln!("[Skript] Text injection failed: {error}");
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
                            notify_overlay("SUCCESS").await;
                        } else {
                            notify_overlay("ERROR").await;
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

                notify_overlay("STOP").await;
                break;
            }
        }
    }

    asr_worker.shutdown().await;

    println!("[Skript] Shutdown complete.");

    Ok(())
}

