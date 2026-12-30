use std::env;
use std::io::ErrorKind;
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
const WORKER_IDLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);

pub(crate) fn gpu_acceleration_enabled() -> bool {
    env::var("SKRIPT_USE_GPU")
        .ok()
        .map(|value| matches!(value.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
        .unwrap_or_else(crate::config::load_gpu_enabled)
}

fn worker_idle_timeout() -> Duration {
    env::var("SKRIPT_WORKER_IDLE_SECONDS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|seconds| *seconds > 0)
        .map(Duration::from_secs)
        .unwrap_or(WORKER_IDLE_TIMEOUT)
}
const RELEASES_PAGE_URL: &str = "https://github.com/RudrajeetCodes/Skript/releases/latest";
const RELEASE_TAG_URL_PREFIX: &str = "https://raw.githubusercontent.com/RudrajeetCodes/Skript/";
const UPDATE_CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
const UPDATE_INSTALL_SCRIPT_TEMPLATE: &str = r#"set -u
cache_dir="${XDG_CACHE_HOME:-$HOME/.cache}"
tmp_dir=""
cleanup() {
    if [ -n "$tmp_dir" ]; then
        rm -rf -- "$tmp_dir"
    fi
}
trap cleanup EXIT
status=0
if mkdir -p "$cache_dir" && tmp_dir="$(mktemp -d "$cache_dir/skript-update.XXXXXX")"; then
    if curl -fL --retry 5 --retry-all-errors --retry-delay 2 --connect-timeout 20 \
        -o "$tmp_dir/install.sh" __INSTALLER_URL__; then
        chmod +x "$tmp_dir/install.sh"
        "$tmp_dir/install.sh" || status=$?
    else
        echo "Could not download the Skript installer." >&2
        status=1
    fi
else
    echo "Could not create a temporary update directory." >&2
    status=1
fi
echo
if [ "$status" -eq 0 ]; then
    echo "Skript update finished. Quit and reopen Skript to use the new version."
    echo "If the desktop overlay still looks unchanged, log out and back in once."
else
    echo "Skript update failed (exit $status)." >&2
fi
read -r -p "Press Enter to close this window..." _ || true
exit "$status"
"#;

fn release_tag_from_effective_url(url: &str) -> Option<&str> {
    let tag = url.trim().trim_end_matches('/').rsplit('/').next()?;
    if tag.is_empty() || tag == "latest" || tag == "releases" || tag == "tag" {
        return None;
    }
    Some(tag)
}

fn installer_url_for_tag(tag: Option<&str>) -> String {
    match tag {
        Some(tag) => format!("{RELEASE_TAG_URL_PREFIX}{tag}/install.sh"),
        None => {
            "https://raw.githubusercontent.com/RudrajeetCodes/Skript/main/install.sh".to_owned()
        }
    }
}

fn shell_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn update_install_script(installer_url: &str) -> String {
    UPDATE_INSTALL_SCRIPT_TEMPLATE.replace("__INSTALLER_URL__", &shell_single_quote(installer_url))
}

async fn fetch_latest_release_tag() -> Option<String> {
    let output = Command::new("curl")
        .args([
            "-fsSL",
            "--max-time",
            "5",
            "-o",
            "/dev/null",
            "-w",
            "%{url_effective}",
            RELEASES_PAGE_URL,
        ])
        .output()
        .await
        .ok()?;
    if !output.status.success() {
        return None;
    }
    release_tag_from_effective_url(&String::from_utf8_lossy(&output.stdout)).map(ToOwned::to_owned)
}

const TERMINAL_CANDIDATES: [&str; 5] = ["ptyxis", "kgx", "gnome-terminal", "kitty", "xterm"];

fn launch_update_terminal(script: &str) -> std::io::Result<()> {
    for terminal in TERMINAL_CANDIDATES {
        let mut command = std::process::Command::new(terminal);
        match terminal {
            "ptyxis" => command.args(["--new-window", "--", "bash", "-lc", script]),
            "kgx" | "gnome-terminal" => command.args(["--", "bash", "-lc", script]),
            "kitty" => command.args(["--hold", "bash", "-lc", script]),
            "xterm" => command.args(["-e", "bash", "-lc", script]),
            _ => unreachable!(),
        };

        match command.stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
            Ok(_) => {
                println!("[Skript] Update installer opened in {terminal}.");
                return Ok(());
            }
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        }
    }

    Err(std::io::Error::new(
        ErrorKind::NotFound,
        "No supported terminal emulator found (tried ptyxis, kgx, gnome-terminal, kitty, xterm)",
    ))
}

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
        assert!(is_newer_version("1.0.7", "1.0.6"));
        assert!(!is_newer_version("1.0.6", "1.0.6"));
        assert!(!is_newer_version("1.0.5", "1.0.6"));
        assert!(!is_newer_version("not-a-version", "1.0.6"));
    }

    #[test]
    fn version_comparison_handles_edge_cases() {
        assert!(is_newer_version("v1.2", "1.1.9"));
        assert!(!is_newer_version("1.2", "1.2.0"));
        assert!(is_newer_version("1.1.0.1", "1.1.0"));
        assert!(!is_newer_version("1.1.0", "1.1.0.0"));
        assert!(is_newer_version("v2.0.0", "1.99.99"));
        assert!(!is_newer_version("v1.1.0-beta", "1.0.0"));
        assert!(!is_newer_version("1.1..0", "1.0.0"));
        assert!(!is_newer_version("", "1.0.0"));
        assert!(!is_newer_version("v1.1.0", "1.1.0"));
    }

    #[test]
    fn update_installer_script_is_valid_bash_and_quotes_url() {
        let script = super::update_install_script(
            "https://raw.githubusercontent.com/RudrajeetCodes/Skript/v1.2.3/install.sh",
        );
        let output = std::process::Command::new("bash")
            .args(["-n", "-c", &script])
            .output()
            .expect("bash should be available");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(script.contains("mktemp -d"));
        assert!(script.contains("read -r -p"));
        assert!(script.contains(
            "'https://raw.githubusercontent.com/RudrajeetCodes/Skript/v1.2.3/install.sh'"
        ));
        assert!(script.contains("log out and back in"));
    }

    #[test]
    fn release_redirect_parsing_and_installer_urls_are_pinned_to_tags() {
        assert_eq!(
            super::release_tag_from_effective_url(
                "https://github.com/RudrajeetCodes/Skript/releases/tag/v1.2.3"
            ),
            Some("v1.2.3")
        );
        assert_eq!(
            super::release_tag_from_effective_url(
                "https://github.com/RudrajeetCodes/Skript/releases/latest"
            ),
            None
        );
        assert_eq!(
            super::release_tag_from_effective_url(
                "https://github.com/RudrajeetCodes/Skript/releases"
            ),
            None
        );
        assert_eq!(
            super::installer_url_for_tag(Some("v1.2.3")),
            "https://raw.githubusercontent.com/RudrajeetCodes/Skript/v1.2.3/install.sh"
        );
        assert_eq!(
            super::installer_url_for_tag(None),
            "https://raw.githubusercontent.com/RudrajeetCodes/Skript/main/install.sh"
        );
        assert_eq!(super::shell_single_quote("a'b"), "'a'\\''b'");
    }

    #[test]
    fn terminal_launcher_tries_ptyxis_first_for_modern_gnome() {
        assert_eq!(
            super::TERMINAL_CANDIDATES,
            ["ptyxis", "kgx", "gnome-terminal", "kitty", "xterm"]
        );
    }
}

pub enum BackendCommand {
    Quit,
    SetKeybind(String),
    SetDarkMode(bool),
    SetGpuEnabled(bool),
    OpenUpdate,
    SkipUpdate(String),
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
    RecordingLevel(f32),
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

fn start_overlay_heartbeat_if_needed(
    heartbeat_task: &mut Option<JoinHandle<()>>,
    overlay: &Arc<OverlayClient>,
) {
    if heartbeat_task.is_none() {
        *heartbeat_task = Some(start_overlay_heartbeat(Arc::clone(overlay)));
    }
}

fn stop_overlay_heartbeat(heartbeat_task: &mut Option<JoinHandle<()>>) {
    if let Some(task) = heartbeat_task.take() {
        task.abort();
    }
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
    heartbeat_task: &mut Option<JoinHandle<()>>,
    recording_deadline: &mut Option<Instant>,
) {
    *is_recording = false;
    *recording_deadline = None;

    if let Some(task) = waveform_task.take() {
        task.abort();
    }

    stop_overlay_heartbeat(heartbeat_task);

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

async fn ensure_worker(
    asr_worker: &mut Option<crate::asr::AsrWorker>,
) -> Result<&crate::asr::AsrWorker, Box<dyn std::error::Error + Send + Sync>> {
    if asr_worker.is_none() {
        println!("[Skript] Starting ASR worker on demand...");
        *asr_worker = Some(crate::asr::AsrWorker::start().await?);
    }
    Ok(asr_worker.as_ref().expect("ASR worker initialized"))
}

async fn publish_worker_status(
    asr_worker: &Option<crate::asr::AsrWorker>,
    ui_events: &Sender<UiEvent>,
) {
    let Some(asr_worker) = asr_worker else {
        let _ = ui_events.send(UiEvent::WorkerStatus {
            gpu_active: false,
            model_loaded: false,
        });
        return;
    };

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
    let latest_release_tag = Arc::new(std::sync::Mutex::new(None::<String>));
    let latest_release_tag_for_check = Arc::clone(&latest_release_tag);
    tokio::spawn(async move {
        let mut last_prompted_version: Option<String> = None;
        loop {
            if let Some(tag) = fetch_latest_release_tag().await {
                let latest = tag.trim_start_matches('v').to_owned();
                let current_version = if cfg!(debug_assertions) {
                    env::var("SKRIPT_CURRENT_VERSION")
                        .unwrap_or_else(|_| env!("CARGO_PKG_VERSION").to_owned())
                } else {
                    env!("CARGO_PKG_VERSION").to_owned()
                };
                let skipped = crate::config::load_skipped_update_version();
                if is_newer_version(&latest, &current_version)
                    && skipped.as_deref() != Some(latest.as_str())
                    && last_prompted_version.as_deref() != Some(latest.as_str())
                {
                    if let Ok(mut stored_tag) = latest_release_tag_for_check.lock() {
                        *stored_tag = Some(tag);
                    }
                    last_prompted_version = Some(latest.clone());
                    let _ = update_sender.send(UiEvent::UpdateAvailable(latest));
                }
            }
            sleep(UPDATE_CHECK_INTERVAL).await;
        }
    });

    let mut asr_worker: Option<crate::asr::AsrWorker> = None;
    publish_worker_status(&asr_worker, &ui_events).await;
    send_status(&ui_events, RuntimeStatusKind::Idle, "Ready to record");

    ensure_overlay().await?;

    let overlay = Arc::new(OverlayClient::connect().await?);
    overlay
        .send(if crate::config::load_dark_mode() {
            "THEME:DARK"
        } else {
            "THEME:LIGHT"
        })
        .await;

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

    let mut heartbeat_task: Option<JoinHandle<()>> = None;
    let mut lock_events = spawn_lock_watchers();

    let mut is_recording = false;
    let mut recorder: Option<AudioRecorder> = None;
    let mut waveform_task: Option<JoinHandle<()>> = None;
    let mut recording_deadline: Option<Instant> = None;
    let mut last_activity = Instant::now();
    let idle_timeout = worker_idle_timeout();
    let idle_check_interval = Duration::from_secs(idle_timeout.as_secs().clamp(1, 60));
    let mut worker_idle_tick = tokio::time::interval(idle_check_interval);

    loop {
        tokio::select! {
            Some(command) = commands.recv() => {
                match command {
                    BackendCommand::Quit => {
                        println!("[Skript] Quit requested.");
                        break;
                    }
                    BackendCommand::OpenUpdate => {
                        let tag = latest_release_tag
                            .lock()
                            .ok()
                            .and_then(|stored_tag| stored_tag.clone());
                        let script = update_install_script(&installer_url_for_tag(tag.as_deref()));
                        if let Err(error) = launch_update_terminal(&script) {
                            eprintln!("[Skript] Could not open installer terminal: {error}");
                            if let Err(open_error) = std::process::Command::new("xdg-open")
                                .arg(RELEASES_PAGE_URL)
                                .spawn()
                            {
                                eprintln!("[Skript] Could not open releases page: {open_error}");
                            }
                        }
                    }
                    BackendCommand::SkipUpdate(version) => {
                        let version = version.trim().trim_start_matches('v').to_owned();
                        if version.is_empty() {
                            eprintln!("[Skript] Ignoring an empty skipped update version.");
                            continue;
                        }
                        if let Err(error) = crate::config::save_skipped_update_version(&version) {
                            eprintln!("[Skript] Could not save skipped update version: {error}");
                        } else {
                            println!("[Skript] Skipping update version {version}.");
                        }
                    }
                    BackendCommand::SetDarkMode(dark) => {
                        overlay
                            .send(if dark { "THEME:DARK" } else { "THEME:LIGHT" })
                            .await;
                    }
                    BackendCommand::SetGpuEnabled(enabled) => {
                        println!(
                            "[Skript] Applying GPU acceleration: {}.",
                            if enabled { "enabled" } else { "disabled" }
                        );
                        if let Some(worker) = asr_worker.as_ref() {
                            match worker.restart().await {
                                Ok(status) => {
                                    let _ = ui_events.send(UiEvent::WorkerStatus {
                                        gpu_active: status.gpu_active,
                                        model_loaded: status.model_loaded,
                                    });
                                }
                                Err(error) => {
                                    eprintln!("[Skript] Could not restart ASR worker: {error}");
                                }
                            }
                        } else {
                            let _ = ui_events.send(UiEvent::WorkerStatus {
                                gpu_active: false,
                                model_loaded: false,
                            });
                        }
                        last_activity = Instant::now();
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
                            start_overlay_heartbeat_if_needed(
                                &mut heartbeat_task,
                                &overlay,
                            );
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

                                let transcription = match ensure_worker(&mut asr_worker).await {
                                    Ok(worker) => worker.transcribe(&processed, "hinglish").await,
                                    Err(error) => Err(error),
                                };
                                match transcription {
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
                                            let formatted = match asr_worker.as_ref() {
                                                Some(worker) => worker.format_text(&text).await,
                                                None => Err("ASR worker unavailable".into()),
                                            };
                                            match formatted {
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

                    stop_overlay_heartbeat(&mut heartbeat_task);
                    last_activity = Instant::now();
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
                        &mut heartbeat_task,
                        &mut recording_deadline,
                    )
                    .await;
                    last_activity = Instant::now();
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
                        &mut heartbeat_task,
                        &mut recording_deadline,
                    )
                    .await;
                    last_activity = Instant::now();
                    send_status(
                        &ui_events,
                        RuntimeStatusKind::Idle,
                        "Ready to record",
                    );
                } else {
                    stop_overlay_heartbeat(&mut heartbeat_task);
                    overlay.send("STOP").await;
                }
            }

            _ = worker_idle_tick.tick() => {
                if !is_recording && last_activity.elapsed() >= idle_timeout {
                    if let Some(worker) = asr_worker.as_ref() {
                        worker.stop_for_idle().await;
                    }
                    last_activity = Instant::now();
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

    stop_overlay_heartbeat(&mut heartbeat_task);

    overlay.send("STOP").await;

    if let Some(worker) = asr_worker.take() {
        worker.shutdown().await;
    }

    println!("[Skript] Shutdown complete.");

    Ok(())
}
