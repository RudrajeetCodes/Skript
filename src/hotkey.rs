use std::env;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{mpsc::Sender, Arc};

use ashpd::desktop::global_shortcuts::{BindShortcuts, GlobalShortcuts, NewShortcut};
use ashpd::desktop::Session;
use ashpd::zbus::{Connection, Proxy};
use ashpd::{register_host_app, AppID};
use futures_util::StreamExt;

use std::time::{SystemTime, UNIX_EPOCH};

use tokio::{
    io::AsyncWriteExt,
    net::UnixStream,
    process::Command,
    sync::{
        mpsc::{self, UnboundedReceiver},
        Mutex,
    },
    task::JoinHandle,
    time::{interval, sleep, sleep_until, Duration, Instant},
};

use crate::audio::AudioRecorder;
use crate::audio_processor::preprocess;

const SHORTCUT_ID_PREFIX: &str = "skript-push-to-talk";
const SETTINGS_SHORTCUT_ID: &str = "skript-open-settings";
const QUIT_SHORTCUT_ID: &str = "skript-quit";

const EXTENSION_ID: &str = "skript-overlay@local";
const APP_ID: &str = "io.github.rudrajeetcodes.skript";
const DEFAULT_MICROPHONE: &str = "Default Microphone";
const MAX_RECORDING_DURATION: Duration = Duration::from_secs(120);

fn is_newer_version(latest: &str, current: &str) -> bool {
    let parse = |version: &str| -> Option<Vec<u64>> {
        version.trim_start_matches('v').split('.').map(|part| part.parse::<u64>().ok()).collect()
    };
    let (Some(mut latest), Some(mut current)) = (parse(latest), parse(current)) else { return false };
    let width = latest.len().max(current.len());
    latest.resize(width, 0);
    current.resize(width, 0);
    latest > current
}

#[cfg(test)]
mod version_tests {
    use super::is_newer_version;

    #[test]
    fn only_newer_release_versions_trigger_updates() {
        assert!(is_newer_version("v1.0.7", "1.0.6"));
        assert!(!is_newer_version("v1.0.6", "1.0.6"));
        assert!(!is_newer_version("v1.0.5", "1.0.6"));
        assert!(!is_newer_version("not-a-version", "1.0.6"));
    }
}

pub enum BackendCommand {
    Quit,
    SetKeybind(String),
    OpenUpdate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeStatusKind {
    Idle,
    Recording,
    Processing,
    Error,
}

impl RuntimeStatusKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Recording => "recording",
            Self::Processing => "processing",
            Self::Error => "error",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::Recording => "Recording",
            Self::Processing => "Processing",
            Self::Error => "Error",
        }
    }
}

pub enum UiEvent {
    ShowSettings,
    KeybindChanged(String),
    UpdateAvailable(String),
    StatusChanged {
        kind: RuntimeStatusKind,
        detail: String,
    },
    WorkerStatus {
        gpu_active: bool,
        model_loaded: bool,
    },
}

struct OverlayClient {
    socket_path: PathBuf,
    recovery_lock: Mutex<()>,
}

impl OverlayClient {
    async fn connect() -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let runtime_dir = env::var_os("XDG_RUNTIME_DIR").ok_or("XDG_RUNTIME_DIR is not set")?;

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

    let runtime_dir = env::var_os("XDG_RUNTIME_DIR").ok_or("XDG_RUNTIME_DIR is not set")?;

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

fn start_waveform_sender(level: Arc<AtomicU32>, overlay: Arc<OverlayClient>) -> JoinHandle<()> {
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

fn shortcut_generation() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}

async fn bind_skript_shortcuts<'a>(
    portal: &GlobalShortcuts<'a>,
    session: &Session<'a, GlobalShortcuts<'a>>,
    push_to_talk_id: &str,
    keybind: &str,
) -> Result<BindShortcuts, Box<dyn std::error::Error + Send + Sync>> {
    let shortcuts = [
        NewShortcut::new(SETTINGS_SHORTCUT_ID, "Open Skript Settings")
            .preferred_trigger(Some("<Control><Shift>s")),
        NewShortcut::new(QUIT_SHORTCUT_ID, "Quit Skript").preferred_trigger(Some("<Control>q")),
        NewShortcut::new(push_to_talk_id, "Hold to record with Skript")
            .preferred_trigger(Some(keybind)),
    ];
    let request = portal.bind_shortcuts(session, &shortcuts, None).await?;
    Ok(request.response()?)
}

fn spawn_lock_watchers() -> UnboundedReceiver<()> {
    let (sender, receiver) = mpsc::unbounded_channel();

    let session_sender = sender.clone();
    tokio::spawn(async move {
        let Ok(connection) = Connection::session().await else {
            return;
        };
        let Ok(proxy) = Proxy::new(
            &connection,
            "org.gnome.ScreenSaver",
            "/org/gnome/ScreenSaver",
            "org.gnome.ScreenSaver",
        )
        .await
        else {
            return;
        };

        if let Ok(reply) = proxy.call_method("GetActive", &()).await {
            if reply
                .body()
                .deserialize::<bool>()
                .is_ok_and(|active| active)
            {
                let _ = session_sender.send(());
            }
        }

        let Ok(mut signals) = proxy.receive_signal("ActiveChanged").await else {
            return;
        };
        while let Some(signal) = signals.next().await {
            if signal
                .body()
                .deserialize::<bool>()
                .is_ok_and(|active| active)
            {
                let _ = session_sender.send(());
            }
        }
    });

    tokio::spawn(async move {
        let Ok(connection) = Connection::system().await else {
            return;
        };
        let Ok(proxy) = Proxy::new(
            &connection,
            "org.freedesktop.login1",
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
        )
        .await
        else {
            return;
        };

        let Ok(mut signals) = proxy.receive_signal("PrepareForSleep").await else {
            return;
        };
        while let Some(signal) = signals.next().await {
            if signal
                .body()
                .deserialize::<bool>()
                .is_ok_and(|sleeping| sleeping)
            {
                let _ = sender.send(());
            }
        }
    });

    receiver
}

async fn wait_recording_deadline(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => sleep_until(deadline).await,
        None => std::future::pending::<()>().await,
    }
}

async fn stop_recording(
    overlay: &OverlayClient,
    is_recording: &mut bool,
    recorder: &mut Option<AudioRecorder>,
    waveform_task: &mut Option<JoinHandle<()>>,
    recording_deadline: &mut Option<Instant>,
) {
    *is_recording = false;
    *recording_deadline = None;

    if let Some(task) = waveform_task.take() {
        task.abort();
    }

    if let Some(audio_recorder) = recorder.take() {
        let _ = audio_recorder.stop();
    }

    overlay.send("STOP").await;
}

fn send_status(ui_events: &Sender<UiEvent>, kind: RuntimeStatusKind, detail: &str) {
    let _ = ui_events.send(UiEvent::StatusChanged {
        kind,
        detail: detail.to_owned(),
    });
}

async fn publish_worker_status(
    asr_worker: &crate::asr::AsrWorker,
    ui_events: &Sender<UiEvent>,
) {
    match asr_worker.status().await {
        Ok(status) => {
            let _ = ui_events.send(UiEvent::WorkerStatus {
                gpu_active: status.gpu_active,
                model_loaded: status.model_loaded,
            });
        }
        Err(error) => eprintln!("[Skript] Could not read worker status: {error}"),
    }
}

pub async fn run_with_commands(
    mut commands: UnboundedReceiver<BackendCommand>,
    ui_events: Sender<UiEvent>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let update_sender = ui_events.clone();
    tokio::spawn(async move {
        let output = tokio::process::Command::new("curl")
            .args(["-fsSL", "--max-time", "5", "https://api.github.com/repos/RudrajeetCodes/Skript/releases/latest"])
            .output().await;
        let Ok(output) = output else { return };
        if !output.status.success() { return; }
        let Ok(release) = serde_json::from_slice::<serde_json::Value>(&output.stdout) else { return };
        let Some(tag) = release.get("tag_name").and_then(serde_json::Value::as_str) else { return };
        let latest = tag.trim_start_matches('v');
        let current_version = if cfg!(debug_assertions) {
            env::var("SKRIPT_CURRENT_VERSION").unwrap_or_else(|_| env!("CARGO_PKG_VERSION").to_owned())
        } else {
            env!("CARGO_PKG_VERSION").to_owned()
        };
        if is_newer_version(latest, &current_version) {
            let _ = update_sender.send(UiEvent::UpdateAvailable(latest.to_owned()));
        }
    });

    let asr_worker = crate::asr::AsrWorker::start().await?;
    publish_worker_status(&asr_worker, &ui_events).await;
    send_status(&ui_events, RuntimeStatusKind::Idle, "Ready to record");

    ensure_overlay().await?;

    let overlay = Arc::new(OverlayClient::connect().await?);

    println!("[Skript] Registering application with desktop portal...");

    let app_id: AppID = APP_ID.try_into()?;
    register_host_app(app_id).await?;

    println!("[Skript] Application registered.");
    println!("[Skript] Initializing global shortcut portal...");

    let portal = GlobalShortcuts::new().await?;
    // Keep identifiers stable across launches so the desktop portal restores
    // saved bindings without showing its shortcut setup dialog again. Only a
    // newly selected push-to-talk key gets a fresh identifier.
    let keybind = crate::config::load_keybind();
    let mut push_to_talk_id =
        crate::config::load_shortcut_id().unwrap_or_else(|| SHORTCUT_ID_PREFIX.to_owned());
    println!("[Skript] Configured shortcut: {keybind}");

    // Bind all shortcuts in one request so the portal persists them together.
    let mut shortcut_session = portal.create_session().await?;
    let response =
        bind_skript_shortcuts(&portal, &shortcut_session, &push_to_talk_id, &keybind).await?;

    // These portal signal streams are session-independent and report events
    // for all shortcuts registered by this application. Keep them alive while
    // shortcut sessions are replaced.
    let mut activated = portal.receive_activated().await?;
    let mut deactivated = portal.receive_deactivated().await?;
    let mut shortcuts_changed = portal.receive_shortcuts_changed().await?;

    println!("[Skript] Shortcuts registered.");
    for shortcut in response.shortcuts() {
        println!(
            "[Skript] {} → {}",
            shortcut.id(),
            shortcut.trigger_description()
        );
        if shortcut.id() == push_to_talk_id.as_str() {
            let _ = ui_events.send(UiEvent::KeybindChanged(
                shortcut.trigger_description().to_owned(),
            ));
        }
    }

    println!("[Skript] Hold your shortcut to record. Release to transcribe.");
    println!("[Skript] Ctrl + Shift + S opens Settings.");
    println!("[Skript] Ctrl + Q quits Skript.");

    let heartbeat_task = start_overlay_heartbeat(Arc::clone(&overlay));
    let mut lock_events = spawn_lock_watchers();

    let mut is_recording = false;
    let mut recorder: Option<AudioRecorder> = None;
    let mut waveform_task: Option<JoinHandle<()>> = None;
    let mut recording_deadline: Option<Instant> = None;

    loop {
        tokio::select! {
            Some(command) = commands.recv() => {
                match command {
                    BackendCommand::Quit => {
                        println!("[Skript] Quit requested.");
                        break;
                    }
                    BackendCommand::OpenUpdate => {
                        let command = "curl -fL -o install.sh https://raw.githubusercontent.com/RudrajeetCodes/Skript/main/install.sh && chmod +x install.sh && ./install.sh";
                        let terminal = if Command::new("kgx").arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().await.is_ok() { "kgx" } else { "gnome-terminal" };
                        if let Err(error) = Command::new(terminal).args(["--", "bash", "-lc", command]).spawn() {
                            eprintln!("[Skript] Could not open installer terminal: {error}");
                            let _ = Command::new("xdg-open").arg("https://github.com/RudrajeetCodes/Skript/releases/latest").spawn();
                        }
                    }
                    BackendCommand::SetKeybind(new_keybind) => {
                        if is_recording {
                            eprintln!("[Skript] Cannot change the shortcut while recording.");
                            continue;
                        }

                        let new_keybind = new_keybind.trim().to_owned();
                        if new_keybind.is_empty() {
                            eprintln!("[Skript] Ignoring an empty shortcut.");
                            continue;
                        }

                        let new_push_to_talk_id = format!(
                            "{SHORTCUT_ID_PREFIX}-{}",
                            shortcut_generation()
                        );

                        println!("[Skript] Registering new push-to-talk shortcut: {new_keybind}");

                        let old_push_to_talk_id = push_to_talk_id.clone();
                        let old_keybind = crate::config::load_keybind();

                        let new_session = match portal.create_session().await {
                            Ok(session) => session,
                            Err(error) => {
                                eprintln!("[Skript] Could not create shortcut session: {error}");
                                continue;
                            }
                        };

                        // Closing the previous session releases Settings, Quit
                        // and the old push-to-talk trigger before the combined
                        // replacement request grabs them again.
                        if let Err(error) = shortcut_session.close().await {
                            eprintln!("[Skript] Could not close previous shortcut session: {error}");
                        }

                        let new_response = match bind_skript_shortcuts(
                            &portal,
                            &new_session,
                            &new_push_to_talk_id,
                            &new_keybind,
                        )
                        .await
                        {
                            Ok(response) => response,
                            Err(error) => {
                                eprintln!("[Skript] New shortcut registration failed: {error}");

                                // Restore the previous bindings; their IDs are
                                // still saved by the portal, so no dialog is needed.
                                let rollback_session = match portal.create_session().await {
                                    Ok(session) => session,
                                    Err(rollback_error) => {
                                        eprintln!(
                                            "[Skript] Could not create rollback shortcut session: {rollback_error}"
                                        );
                                        continue;
                                    }
                                };
                                match bind_skript_shortcuts(
                                    &portal,
                                    &rollback_session,
                                    &old_push_to_talk_id,
                                    &old_keybind,
                                )
                                .await
                                {
                                    Ok(_) => {
                                        shortcut_session = rollback_session;
                                        println!("[Skript] Restored previous shortcut bindings.");
                                    }
                                    Err(rollback_error) => {
                                        eprintln!(
                                            "[Skript] Could not restore previous shortcut bindings: {rollback_error}"
                                        );
                                    }
                                }
                                continue;
                            }
                        };

                        let actual_trigger = new_response
                            .shortcuts()
                            .iter()
                            .find(|shortcut| shortcut.id() == new_push_to_talk_id.as_str())
                            .map(|shortcut| shortcut.trigger_description().to_owned())
                            .unwrap_or_else(|| "Unknown shortcut".to_owned());

                        shortcut_session = new_session;
                        push_to_talk_id = new_push_to_talk_id.clone();

                        if let Err(error) =
                            crate::config::save_keybind(&new_keybind, &new_push_to_talk_id)
                        {
                            eprintln!("[Skript] Could not save keybind: {error}");
                        } else {
                            println!("[Skript] Keybind saved: {new_keybind}");
                        }

                        println!("[Skript] Active push-to-talk shortcut: {actual_trigger}");
                        let _ = ui_events.send(UiEvent::KeybindChanged(actual_trigger));
                    }
                }
            }

            Some(event) = activated.next() => {
                let shortcut_id = event.shortcut_id();

                println!("[Skript] HOTKEY ACTIVATED: {shortcut_id}");

                if shortcut_id == QUIT_SHORTCUT_ID {
                    println!("[Skript] Quit shortcut activated.");
                    break;
                }

                if shortcut_id == SETTINGS_SHORTCUT_ID {
                    let _ = ui_events.send(UiEvent::ShowSettings);
                    continue;
                }

                if shortcut_id == push_to_talk_id.as_str() && !is_recording {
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

                    let recording = match AudioRecorder::start_with_device(microphone) {
                        Err(error) if microphone.is_some() => {
                            eprintln!("[Skript] Selected microphone unavailable ({error}); falling back to system default.");
                            AudioRecorder::start_with_device(None)
                        }
                        result => result,
                    };
                    match recording {
                        Ok(audio_recorder) => {
                            let level = audio_recorder.level_handle();

                            recorder = Some(audio_recorder);
                            is_recording = true;
                            recording_deadline = Some(Instant::now() + MAX_RECORDING_DURATION);

                            println!("[Skript] RECORDING START");

                            overlay.send("START").await;
                            send_status(
                                &ui_events,
                                RuntimeStatusKind::Recording,
                                "Recording audio...",
                            );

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
                            send_status(
                                &ui_events,
                                RuntimeStatusKind::Error,
                                "Microphone unavailable",
                            );
                        }
                    }
                }
            }

            Some(event) = shortcuts_changed.next() => {
                for shortcut in event.shortcuts() {
                    if shortcut.id() == push_to_talk_id.as_str() {
                        let description = shortcut.trigger_description().to_owned();
                        println!("[Skript] Push-to-talk shortcut changed: {description}");
                        let _ = ui_events.send(UiEvent::KeybindChanged(description));
                    }
                }
            }

            Some(event) = deactivated.next() => {
                println!("[Skript] HOTKEY DEACTIVATED");

                if event.shortcut_id() == push_to_talk_id.as_str() && is_recording {
                    is_recording = false;
                    recording_deadline = None;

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
                        send_status(
                            &ui_events,
                            RuntimeStatusKind::Processing,
                            "Transcribing audio...",
                        );

                        let mut failure_detail = "Transcription failed";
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

                                        let insertion_text = if crate::config::load_processing() {
                                            send_status(
                                                &ui_events,
                                                RuntimeStatusKind::Processing,
                                                "Formatting transcript...",
                                            );
                                            match asr_worker.format_text(&text).await {
                                                Ok(formatted) if !formatted.trim().is_empty() => {
                                                    println!(
                                                        "[Skript] Local formatting completed."
                                                    );
                                                    formatted
                                                }
                                                Ok(_) => {
                                                    eprintln!(
                                                        "[Skript] Formatter returned empty text; using the original transcript."
                                                    );
                                                    text.clone()
                                                }
                                                Err(error) => {
                                                    eprintln!(
                                                        "[Skript] Formatting unavailable; using the original transcript: {error}"
                                                    );
                                                    text.clone()
                                                }
                                            }
                                        } else {
                                            text.clone()
                                        };

                                        match crate::injector::inject_text(&insertion_text).await {
                                            Ok(()) => true,

                                            Err(error) => {
                                                eprintln!(
                                                    "[Skript] Text injection failed: {error}"
                                                );
                                                failure_detail = "Could not insert text";
                                                false
                                            }
                                        }
                                    }

                                    Err(error) => {
                                        eprintln!(
                                            "[Skript] Transcription failed: {error}"
                                        );
                                        failure_detail = "Transcription failed";
                                        false
                                    }
                                }
                            }

                            Err(error) => {
                                eprintln!(
                                    "[Skript] Audio preprocessing failed: {error}"
                                );
                                failure_detail = "Audio processing failed";
                                false
                            }
                        };

                        publish_worker_status(&asr_worker, &ui_events).await;

                        if success {
                            overlay.send("SUCCESS").await;
                            send_status(
                                &ui_events,
                                RuntimeStatusKind::Idle,
                                "Ready to record",
                            );
                        } else {
                            overlay.send("ERROR").await;
                            send_status(
                                &ui_events,
                                RuntimeStatusKind::Error,
                                failure_detail,
                            );
                        }
                    }
                }
            }

            _ = wait_recording_deadline(recording_deadline) => {
                if is_recording {
                    eprintln!(
                        "[Skript] Recording exceeded {} seconds; cancelling.",
                        MAX_RECORDING_DURATION.as_secs()
                    );
                    stop_recording(
                        &overlay,
                        &mut is_recording,
                        &mut recorder,
                        &mut waveform_task,
                        &mut recording_deadline,
                    )
                    .await;
                    send_status(
                        &ui_events,
                        RuntimeStatusKind::Idle,
                        "Ready to record",
                    );
                }
            }

            Some(()) = lock_events.recv() => {
                if is_recording {
                    println!("[Skript] Screen locked or system suspending; cancelling recording.");
                    stop_recording(
                        &overlay,
                        &mut is_recording,
                        &mut recorder,
                        &mut waveform_task,
                        &mut recording_deadline,
                    )
                    .await;
                    send_status(
                        &ui_events,
                        RuntimeStatusKind::Idle,
                        "Ready to record",
                    );
                } else {
                    overlay.send("STOP").await;
                }
            }

            _ = tokio::signal::ctrl_c() => {
                println!("\n[Skript] Ctrl+C received. Shutting down...");
                break;
            }
        }
    }

    println!("[Skript] Cleaning up...");

    if let Some(task) = waveform_task.take() {
        task.abort();
    }

    if let Some(audio_recorder) = recorder.take() {
        let _ = audio_recorder.stop();
    }

    heartbeat_task.abort();

    overlay.send("STOP").await;

    asr_worker.shutdown().await;

    println!("[Skript] Shutdown complete.");

    Ok(())
}
