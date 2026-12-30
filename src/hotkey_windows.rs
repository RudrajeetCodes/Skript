use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, OnceLock};
use std::env;
use std::time::{Duration, Instant};

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_RCONTROL, VK_RMENU,
    VK_RSHIFT, VK_RWIN, VK_SPACE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, PeekMessageW, PostThreadMessageW,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, KBDLLHOOKSTRUCT, MSG,
    WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use crate::asr::AsrWorker;
use crate::audio::AudioRecorder;
use crate::audio_processor::preprocess;

pub fn gpu_acceleration_enabled() -> bool {
    crate::config::load_gpu_enabled()
}

pub enum BackendCommand {
    Quit,
    SetKeybind(String),
    SetDarkMode(bool),
    SetGpuEnabled(bool),
    OpenUpdate,
    SkipUpdate(String),
}

static HOTKEY_SPEC: AtomicU32 = AtomicU32::new(0);
static HOTKEY_SUPPRESSED_VK: AtomicU32 = AtomicU32::new(0);
static HOTKEY_EVENT_TX: OnceLock<UnboundedSender<HotkeyEvent>> = OnceLock::new();

#[derive(Clone, Copy, Debug)]
enum HotkeyEvent {
    Pressed,
    Released,
}

fn emit_hotkey_event(event: HotkeyEvent) {
    if let Some(sender) = HOTKEY_EVENT_TX.get() {
        let _ = sender.send(event);
    }
}

fn pack_shortcut(shortcut: &ParsedShortcut) -> u32 {
    let mut spec = (shortcut.vk as u32) & 0xFF;
    if shortcut.ctrl {
        spec |= 1 << 8;
    }
    if shortcut.shift {
        spec |= 1 << 9;
    }
    if shortcut.alt {
        spec |= 1 << 10;
    }
    if shortcut.win {
        spec |= 1 << 11;
    }
    spec
}

fn required_modifiers_down(spec: u32) -> bool {
    if spec & (1 << 8) != 0 && !is_any_down(&[VK_LCONTROL as i32, VK_RCONTROL as i32]) {
        return false;
    }
    if spec & (1 << 9) != 0 && !is_any_down(&[VK_LSHIFT as i32, VK_RSHIFT as i32]) {
        return false;
    }
    if spec & (1 << 10) != 0 && !is_any_down(&[VK_LMENU as i32, VK_RMENU as i32]) {
        return false;
    }
    if spec & (1 << 11) != 0 && !is_any_down(&[VK_LWIN as i32, VK_RWIN as i32]) {
        return false;
    }
    true
}

unsafe extern "system" fn keyboard_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let info = &*(lparam as *const KBDLLHOOKSTRUCT);
        let vk = info.vkCode;
        let message = wparam as u32;
        let is_down = message == WM_KEYDOWN || message == WM_SYSKEYDOWN;
        let is_up = message == WM_KEYUP || message == WM_SYSKEYUP;

        if is_up
            && HOTKEY_SUPPRESSED_VK
                .compare_exchange(vk, 0, Ordering::SeqCst, Ordering::Relaxed)
                .is_ok()
        {
            emit_hotkey_event(HotkeyEvent::Released);
            return 1;
        }

        if is_down {
            let spec = HOTKEY_SPEC.load(Ordering::Relaxed);
            let target = (spec & 0xFF) as u32;
            if target != 0 && vk == target {
                let suppressed = HOTKEY_SUPPRESSED_VK.load(Ordering::Relaxed);
                if suppressed == vk
                    || (suppressed == 0 && required_modifiers_down(spec))
                {
                    if suppressed == 0
                        && HOTKEY_SUPPRESSED_VK
                            .compare_exchange(0, vk, Ordering::SeqCst, Ordering::Relaxed)
                            .is_ok()
                    {
                        emit_hotkey_event(HotkeyEvent::Pressed);
                    }
                    return 1;
                }
            }
        }
    }

    CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
}

struct KeyboardHookGuard {
    thread_id: Arc<AtomicU32>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Drop for KeyboardHookGuard {
    fn drop(&mut self) {
        let thread_id = self.thread_id.load(Ordering::SeqCst);
        if thread_id != 0 {
            unsafe {
                PostThreadMessageW(thread_id, WM_QUIT, 0, 0);
            }
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn spawn_keyboard_hook() -> KeyboardHookGuard {
    let thread_id = Arc::new(AtomicU32::new(0));
    let thread_id_for_thread = thread_id.clone();

    let handle = std::thread::Builder::new()
        .name("skript-keyboard-hook".into())
        .spawn(move || unsafe {
            let mut message: MSG = std::mem::zeroed();
            PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, 0);
            thread_id_for_thread.store(GetCurrentThreadId(), Ordering::SeqCst);

            let module = GetModuleHandleW(std::ptr::null());
            let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), module, 0);
            if hook.is_null() {
                eprintln!(
                    "[Skript] Could not install keyboard hook: {}",
                    std::io::Error::last_os_error()
                );
                return;
            }

            while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }

            UnhookWindowsHookEx(hook);
        });

    match handle {
        Ok(handle) => KeyboardHookGuard {
            thread_id,
            handle: Some(handle),
        },
        Err(error) => {
            eprintln!("[Skript] Could not start keyboard hook thread: {error}");
            KeyboardHookGuard {
                thread_id,
                handle: None,
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

const MAX_RECORDING_DURATION: Duration = Duration::from_secs(60);
const WORKER_IDLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);

fn worker_idle_timeout() -> Duration {
    env::var("SKRIPT_WORKER_IDLE_SECONDS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|seconds| *seconds > 0)
        .map(Duration::from_secs)
        .unwrap_or(WORKER_IDLE_TIMEOUT)
}

struct ParsedShortcut {
    ctrl: bool,
    shift: bool,
    alt: bool,
    win: bool,
    vk: i32,
}

fn parse_shortcut(spec: &str) -> ParsedShortcut {
    let lower = spec.to_lowercase();
    let ctrl = lower.contains("<control>") || lower.contains("<ctrl>");
    let shift = lower.contains("<shift>");
    let alt = lower.contains("<alt>");
    let win = lower.contains("<super>") || lower.contains("<win>");

    let key_part = lower
        .rsplit('>')
        .next()
        .unwrap_or("")
        .trim();

    let vk = match key_part {
        "space" => VK_SPACE as i32,
        s if s.len() == 1 => {
            let ch = s.chars().next().unwrap().to_ascii_uppercase();
            ch as i32
        }
        _ => 'L' as i32,
    };

    ParsedShortcut {
        ctrl,
        shift,
        alt,
        win,
        vk,
    }
}

fn shortcut_display(spec: &str) -> String {
    let lower = spec.to_lowercase();
    let mut parts = Vec::new();
    if lower.contains("<control>") || lower.contains("<ctrl>") {
        parts.push("Ctrl".to_owned());
    }
    if lower.contains("<shift>") {
        parts.push("Shift".to_owned());
    }
    if lower.contains("<alt>") {
        parts.push("Alt".to_owned());
    }
    if lower.contains("<super>") || lower.contains("<win>") {
        parts.push("Super".to_owned());
    }
    let key = lower.rsplit('>').next().unwrap_or("").trim();
    if !key.is_empty() {
        parts.push(if key == "space" {
            "Space".to_owned()
        } else {
            key.to_uppercase()
        });
    }
    parts.join(" + ")
}

fn is_key_down(vk: i32) -> bool {
    unsafe { (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 }
}

fn is_any_down(keys: &[i32]) -> bool {
    keys.iter().any(|key| is_key_down(*key))
}

fn type_unicode_text(text: &str) {
    let mut inputs: Vec<INPUT> = Vec::new();
    for unit in text.encode_utf16() {
        inputs.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: 0,
                    wScan: unit,
                    dwFlags: KEYEVENTF_UNICODE,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        });
        inputs.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: 0,
                    wScan: unit,
                    dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        });
    }
    if !inputs.is_empty() {
        let sent = unsafe {
            SendInput(
                inputs.len() as u32,
                inputs.as_ptr(),
                std::mem::size_of::<INPUT>() as i32,
            )
        };
        if sent != inputs.len() as u32 {
            eprintln!("[Skript] Text injection was blocked by Windows.");
        }
    }
}

fn send_status(ui_events: &Sender<UiEvent>, kind: RuntimeStatusKind, detail: impl Into<String>) {
    let _ = ui_events.send(UiEvent::StatusChanged {
        kind,
        detail: detail.into(),
    });
}

pub async fn run_with_commands(
    mut commands: UnboundedReceiver<BackendCommand>,
    ui_events: Sender<UiEvent>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut asr_worker: Option<AsrWorker> = None;
    let initial_keybind = crate::config::load_keybind();
    let mut shortcut = parse_shortcut(&initial_keybind);
    HOTKEY_SPEC.store(pack_shortcut(&shortcut), Ordering::Relaxed);
    HOTKEY_SUPPRESSED_VK.store(0, Ordering::Relaxed);
    let _ = ui_events.send(UiEvent::KeybindChanged(shortcut_display(&initial_keybind)));

    let (hotkey_tx, mut hotkey_rx) = tokio::sync::mpsc::unbounded_channel();
    let _ = HOTKEY_EVENT_TX.set(hotkey_tx);
    let _keyboard_hook = spawn_keyboard_hook();

    let mut is_recording = false;
    let mut stop_requested = false;
    let mut recorder: Option<AudioRecorder> = None;
    let mut recording_level: Option<Arc<AtomicU32>> = None;
    let mut recording_deadline: Option<Instant> = None;
    let mut last_activity = Instant::now();
    let idle_timeout = worker_idle_timeout();
    let idle_check_interval = Duration::from_secs(idle_timeout.as_secs().clamp(1, 60));
    let mut worker_idle_tick = tokio::time::interval(idle_check_interval);

    println!("[Skript] Windows hotkey listener active.");
    send_status(&ui_events, RuntimeStatusKind::Idle, "Ready to record");

    let mut level_tick = tokio::time::interval(Duration::from_millis(16));
    level_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            Some(cmd) = commands.recv() => {
                match cmd {
                    BackendCommand::Quit => break,
                    BackendCommand::SetKeybind(kb) => {
                        let kb = kb.trim().to_owned();
                        if kb.is_empty() {
                            eprintln!("[Skript] Ignoring an empty shortcut.");
                            continue;
                        }
                        shortcut = parse_shortcut(&kb);
                        HOTKEY_SPEC.store(pack_shortcut(&shortcut), Ordering::Relaxed);
                        HOTKEY_SUPPRESSED_VK.store(0, Ordering::Relaxed);
                        let shortcut_id = crate::config::load_shortcut_id().unwrap_or_default();
                        if let Err(error) = crate::config::save_keybind(&kb, &shortcut_id) {
                            eprintln!("[Skript] Could not save keybind: {error}");
                        } else {
                            println!("[Skript] Keybind saved: {kb}");
                        }
                        let _ = ui_events
                            .send(UiEvent::KeybindChanged(shortcut_display(&kb)));
                    }
                    BackendCommand::SetGpuEnabled(_) => {
                        if let Some(worker) = asr_worker.as_mut() {
                            let _ = worker.restart().await;
                        }
                    }
                    BackendCommand::OpenUpdate => {
                        use std::os::windows::process::CommandExt;
                        let _ = std::process::Command::new("cmd")
                            .args(["/C", "start", "", "https://github.com/RudrajeetCodes/Skript/releases/latest"])
                            .creation_flags(0x08000000)
                            .spawn();
                    }
                    BackendCommand::SkipUpdate(v) => {
                        let _ = crate::config::save_skipped_update_version(&v);
                    }
                    BackendCommand::SetDarkMode(_) => {}
                }
            }
            Some(event) = hotkey_rx.recv() => {
                match event {
                    HotkeyEvent::Pressed => {
                        if !is_recording && !stop_requested {
                            let mic = crate::config::load_microphone();
                            let device = if mic == "Default Microphone" { None } else { Some(mic.as_str()) };
                            match AudioRecorder::start_with_device(device) {
                                Ok(rec) => {
                                    recording_level = Some(rec.level_handle());
                                    recorder = Some(rec);
                                    is_recording = true;
                                    recording_deadline = Some(Instant::now() + MAX_RECORDING_DURATION);
                                    println!("[Skript] Recording started.");
                                    send_status(&ui_events, RuntimeStatusKind::Recording, "Listening...");
                                }
                                Err(error) => {
                                    eprintln!("[Skript] Could not start microphone: {error}");
                                    send_status(
                                        &ui_events,
                                        RuntimeStatusKind::Error,
                                        &format!("Microphone error: {error}"),
                                    );
                                }
                            }
                        }
                    }
                    HotkeyEvent::Released => {
                        if is_recording {
                            stop_requested = true;
                        }
                    }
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
            _ = level_tick.tick(), if is_recording => {
                if recording_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    stop_requested = true;
                }
                if let Some(level) = recording_level.as_ref() {
                    let rms = f32::from_bits(level.load(Ordering::Relaxed));
                    let normalized = (rms * 6.0).clamp(0.05, 1.0);
                    let _ = ui_events.send(UiEvent::RecordingLevel(normalized));
                }
            }
        }

        if stop_requested && is_recording {
            stop_requested = false;
            is_recording = false;
            recording_deadline = None;
            recording_level = None;
            if let Some(rec) = recorder.take() {
                let audio = rec.stop();
                println!(
                    "[Skript] Recording stopped ({} samples at {} Hz).",
                    audio.samples.len(),
                    audio.sample_rate
                );
                send_status(&ui_events, RuntimeStatusKind::Processing, "Transcribing audio...");
                match preprocess(&audio) {
                    Ok(processed) => {
                        if asr_worker.is_none() {
                            match AsrWorker::start().await {
                                Ok(worker) => asr_worker = Some(worker),
                                Err(error) => {
                                    eprintln!("[Skript] ASR worker failed to start: {error}");
                                    send_status(
                                        &ui_events,
                                        RuntimeStatusKind::Error,
                                        &format!("ASR worker error: {error}"),
                                    );
                                }
                            }
                        }
                        if let Some(worker) = asr_worker.as_mut() {
                            match worker.transcribe(&processed, "hinglish").await {
                                Ok(text) => {
                                    let trimmed = text.trim();
                                    if !trimmed.is_empty() {
                                        println!("[Skript] Injecting transcription: {trimmed}");
                                        type_unicode_text(trimmed);
                                    } else {
                                        println!("[Skript] Transcription was empty.");
                                    }
                                    send_status(
                                        &ui_events,
                                        RuntimeStatusKind::Idle,
                                        "Ready to record",
                                    );
                                }
                                Err(error) => {
                                    eprintln!("[Skript] Transcription failed: {error}");
                                    send_status(
                                        &ui_events,
                                        RuntimeStatusKind::Error,
                                        &format!("Transcription error: {error}"),
                                    );
                                }
                            }
                        }
                    }
                    Err(error) => {
                        eprintln!("[Skript] Audio preprocessing failed: {error}");
                        send_status(
                            &ui_events,
                            RuntimeStatusKind::Error,
                            &format!("Audio error: {error}"),
                        );
                    }
                }
            }
            last_activity = Instant::now();
        }
    }

    HOTKEY_SPEC.store(0, Ordering::Relaxed);
    HOTKEY_SUPPRESSED_VK.store(0, Ordering::Relaxed);

    if let Some(worker) = asr_worker.take() {
        let _ = worker.shutdown().await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_default_shortcut() {
        let shortcut = parse_shortcut("<Control><Shift>l");
        assert!(shortcut.ctrl);
        assert!(shortcut.shift);
        assert!(!shortcut.alt);
        assert!(!shortcut.win);
        assert_eq!(shortcut.vk, 'L' as i32);
    }

    #[test]
    fn parses_space_and_windows_modifier() {
        let shortcut = parse_shortcut("<Super><Alt>space");
        assert!(shortcut.win);
        assert!(shortcut.alt);
        assert!(!shortcut.ctrl);
        assert_eq!(shortcut.vk, VK_SPACE as i32);
    }

    #[test]
    fn parses_uppercase_and_character_keys() {
        let shortcut = parse_shortcut("<Control>q");
        assert!(shortcut.ctrl);
        assert_eq!(shortcut.vk, 'Q' as i32);
    }

    #[test]
    fn packs_shortcut_for_keyboard_hook() {
        let shortcut = parse_shortcut("<Control><Shift>v");
        assert_eq!(
            pack_shortcut(&shortcut),
            ('V' as u32) | (1 << 8) | (1 << 9)
        );
    }
}
