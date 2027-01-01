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
    KEYEVENTF_UNICODE, VK_BACK, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1, VK_HOME,
    VK_INSERT, VK_LCONTROL, VK_LEFT, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_NEXT, VK_PRIOR,
    VK_RCONTROL, VK_RETURN, VK_RIGHT, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SPACE, VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, PeekMessageW, PostThreadMessageW,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, KBDLLHOOKSTRUCT, MSG,
    WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use crate::asr::AsrWorker;
use crate::audio::AudioRecorder;
use crate::audio_processor::preprocess;
use crate::hotkey_common::{
    normalize_skipped_version, publish_worker_status, send_status, spawn_update_checker,
    transcribe_and_format, windows_installer_url_for_tag, MAX_RECORDING_DURATION,
};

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
    Locked,
    OpenSettings,
    Quit,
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

            let ctrl_down = is_any_down(&[VK_LCONTROL as i32, VK_RCONTROL as i32]);
            let shift_down = is_any_down(&[VK_LSHIFT as i32, VK_RSHIFT as i32]);
            let alt_down = is_any_down(&[VK_LMENU as i32, VK_RMENU as i32]);
            let win_down = is_any_down(&[VK_LWIN as i32, VK_RWIN as i32]);

            if vk == b'S' as u32 && ctrl_down && shift_down && !alt_down && !win_down {
                emit_hotkey_event(HotkeyEvent::OpenSettings);
                return 1;
            }
            if vk == b'Q' as u32 && ctrl_down && !shift_down && !alt_down && !win_down {
                emit_hotkey_event(HotkeyEvent::Quit);
                return 1;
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

fn spawn_session_watcher() {
    let _ = std::thread::Builder::new()
        .name("skript-session-watcher".into())
        .spawn(|| unsafe {
            use windows_sys::Win32::System::Power::{
                RegisterSuspendResumeNotification, UnregisterSuspendResumeNotification,
            };
            use windows_sys::Win32::System::RemoteDesktop::{
                WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
                NOTIFY_FOR_THIS_SESSION,
            };
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
                RegisterClassW, TranslateMessage, UnregisterClassW, DEVICE_NOTIFY_WINDOW_HANDLE,
                PBT_APMSUSPEND, WNDCLASSW, WM_POWERBROADCAST, WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK,
            };

            unsafe extern "system" fn session_window_proc(
                hwnd: windows_sys::Win32::Foundation::HWND,
                msg: u32,
                wparam: WPARAM,
                lparam: LPARAM,
            ) -> LRESULT {
                if msg == WM_WTSSESSION_CHANGE && wparam == WTS_SESSION_LOCK as WPARAM {
                    emit_hotkey_event(HotkeyEvent::Locked);
                    return 0;
                }
                if msg == WM_POWERBROADCAST && wparam == PBT_APMSUSPEND as WPARAM {
                    emit_hotkey_event(HotkeyEvent::Locked);
                    return 1;
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }

            let class_name: Vec<u16> = "SkriptSessionWatcher\0".encode_utf16().collect();
            let hinstance = GetModuleHandleW(std::ptr::null());
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(session_window_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinstance,
                hIcon: std::ptr::null_mut(),
                hCursor: std::ptr::null_mut(),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: class_name.as_ptr(),
            };
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                class_name.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinstance,
                std::ptr::null(),
            );
            if hwnd.is_null() {
                return;
            }
            WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION);
            let power_notify =
                RegisterSuspendResumeNotification(hwnd, DEVICE_NOTIFY_WINDOW_HANDLE);

            let mut message: MSG = std::mem::zeroed();
            while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }

            if power_notify != 0 {
                UnregisterSuspendResumeNotification(power_notify);
            }
            WTSUnRegisterSessionNotification(hwnd);
            DestroyWindow(hwnd);
            UnregisterClassW(class_name.as_ptr(), hinstance);
        });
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

const WORKER_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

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
        "return" | "enter" => VK_RETURN as i32,
        "tab" => VK_TAB as i32,
        "escape" | "esc" => VK_ESCAPE as i32,
        "backspace" => VK_BACK as i32,
        "delete" => VK_DELETE as i32,
        "insert" => VK_INSERT as i32,
        "home" => VK_HOME as i32,
        "end" => VK_END as i32,
        "pageup" => VK_PRIOR as i32,
        "pagedown" => VK_NEXT as i32,
        "left" => VK_LEFT as i32,
        "right" => VK_RIGHT as i32,
        "up" => VK_UP as i32,
        "down" => VK_DOWN as i32,
        s if s.len() == 1 => {
            let ch = s.chars().next().unwrap().to_ascii_uppercase();
            ch as i32
        }
        s if s.starts_with('f') && s[1..].parse::<i32>().is_ok_and(|n| (1..=24).contains(&n)) => {
            VK_F1 as i32 + s[1..].parse::<i32>().unwrap() - 1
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
        parts.push(match key {
            "space" => "Space".to_owned(),
            "return" | "enter" => "Enter".to_owned(),
            "escape" | "esc" => "Esc".to_owned(),
            "pageup" => "Page Up".to_owned(),
            "pagedown" => "Page Down".to_owned(),
            key => key.to_uppercase(),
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

fn release_modifiers_before_typing() {
    let modifiers = [
        VK_LCONTROL as i32,
        VK_RCONTROL as i32,
        VK_LSHIFT as i32,
        VK_RSHIFT as i32,
        VK_LMENU as i32,
        VK_RMENU as i32,
        VK_LWIN as i32,
        VK_RWIN as i32,
    ];
    for _ in 0..50 {
        if !is_any_down(&modifiers) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn type_unicode_text(text: &str) -> Result<(), ()> {
    let units: Vec<u16> = text.encode_utf16().collect();
    for chunk in units.chunks(16) {
        let mut inputs: Vec<INPUT> = Vec::with_capacity(chunk.len() * 2);
        for &unit in chunk {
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

        let mut offset = 0usize;
        for _ in 0..3 {
            let remaining = &inputs[offset..];
            if remaining.is_empty() {
                break;
            }
            let sent = unsafe {
                SendInput(
                    remaining.len() as u32,
                    remaining.as_ptr(),
                    std::mem::size_of::<INPUT>() as i32,
                )
            };
            offset += sent as usize;
            if offset >= inputs.len() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        if offset < inputs.len() {
            eprintln!("[Skript] Text injection was blocked by Windows.");
            return Err(());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    Ok(())
}

async fn wait_recording_deadline(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => {
            tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)).await
        }
        None => std::future::pending::<()>().await,
    }
}

pub async fn run_with_commands(
    mut commands: UnboundedReceiver<BackendCommand>,
    ui_events: Sender<UiEvent>,
) -> Result<(), Box<dyn std::error::Error>> {
    let latest_release_tag = spawn_update_checker(ui_events.clone());
    let mut asr_worker: Option<AsrWorker> = None;
    publish_worker_status(&asr_worker, &ui_events).await;
    let initial_keybind = crate::config::load_keybind();
    let mut shortcut = parse_shortcut(&initial_keybind);
    HOTKEY_SPEC.store(pack_shortcut(&shortcut), Ordering::Relaxed);
    HOTKEY_SUPPRESSED_VK.store(0, Ordering::Relaxed);
    let _ = ui_events.send(UiEvent::KeybindChanged(shortcut_display(&initial_keybind)));

    let (hotkey_tx, mut hotkey_rx) = tokio::sync::mpsc::unbounded_channel();
    let _ = HOTKEY_EVENT_TX.set(hotkey_tx);
    let _keyboard_hook = spawn_keyboard_hook();
    spawn_session_watcher();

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
    println!("[Skript] Hold your shortcut to record. Release to transcribe.");
    println!("[Skript] Ctrl + Shift + S opens Settings.");
    println!("[Skript] Ctrl + Q quits Skript.");
    send_status(&ui_events, RuntimeStatusKind::Idle, "Ready to record");

    let mut level_tick = tokio::time::interval(Duration::from_millis(16));
    level_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            Some(cmd) = commands.recv() => {
                match cmd {
                    BackendCommand::Quit => break,
                    BackendCommand::SetKeybind(kb) => {
                        if is_recording {
                            eprintln!("[Skript] Cannot change the shortcut while recording.");
                            continue;
                        }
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
                        let actual_trigger = shortcut_display(&kb);
                        println!("[Skript] Active push-to-talk shortcut: {actual_trigger}");
                        let _ = ui_events.send(UiEvent::KeybindChanged(actual_trigger));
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
                    BackendCommand::OpenUpdate => {
                        use std::os::windows::process::CommandExt;
                        let tag = latest_release_tag
                            .lock()
                            .ok()
                            .and_then(|stored_tag| stored_tag.clone());
                        let installer_url = windows_installer_url_for_tag(tag.as_deref());
                        let escaped = installer_url.replace('\'', "''");
                        let script = format!(
                            "$ProgressPreference='SilentlyContinue'; irm '{}' | iex",
                            escaped
                        );
                        let spawned = std::process::Command::new("powershell.exe")
                            .args([
                                "-NoProfile",
                                "-ExecutionPolicy",
                                "Bypass",
                                "-Command",
                                &script,
                            ])
                            .creation_flags(0x00000010)
                            .spawn();
                        match spawned {
                            Ok(_) => println!("[Skript] Update installer opened in PowerShell."),
                            Err(error) => {
                                eprintln!(
                                    "[Skript] Could not open update installer: {error}"
                                );
                                let _ = std::process::Command::new("cmd")
                                    .args([
                                        "/C",
                                        "start",
                                        "",
                                        crate::hotkey_common::releases_page_url(),
                                    ])
                                    .creation_flags(0x08000000)
                                    .spawn();
                            }
                        }
                    }
                    BackendCommand::SkipUpdate(v) => {
                        let Some(version) = normalize_skipped_version(&v) else {
                            eprintln!("[Skript] Ignoring an empty skipped update version.");
                            continue;
                        };
                        if let Err(error) =
                            crate::config::save_skipped_update_version(&version)
                        {
                            eprintln!(
                                "[Skript] Could not save skipped update version: {error}"
                            );
                        } else {
                            println!("[Skript] Skipping update version {version}.");
                        }
                    }
                    BackendCommand::SetDarkMode(_) => {}
                }
            }
            Some(event) = hotkey_rx.recv() => {
                match event {
                    HotkeyEvent::Pressed => {
                        if !is_recording && !stop_requested {
                            let selected_microphone = crate::config::load_microphone();
                            let microphone = if selected_microphone == "Default Microphone" {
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
                                    eprintln!(
                                        "[Skript] Selected microphone unavailable ({error}); falling back to system default."
                                    );
                                    AudioRecorder::start_with_device(None)
                                }
                                result => result,
                            };
                            match recording {
                                Ok(rec) => {
                                    recording_level = Some(rec.level_handle());
                                    recorder = Some(rec);
                                    is_recording = true;
                                    recording_deadline =
                                        Some(Instant::now() + MAX_RECORDING_DURATION);
                                    println!("[Skript] RECORDING START");
                                    send_status(
                                        &ui_events,
                                        RuntimeStatusKind::Recording,
                                        "Recording audio...",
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
                    HotkeyEvent::Released => {
                        if is_recording {
                            stop_requested = true;
                        }
                    }
                    HotkeyEvent::Locked => {
                        if is_recording {
                            println!("[Skript] Screen locked or system suspending; cancelling recording.");
                            is_recording = false;
                            stop_requested = false;
                            recording_deadline = None;
                            recording_level = None;
                            if let Some(rec) = recorder.take() {
                                let _ = rec.stop();
                            }
                            last_activity = Instant::now();
                            send_status(
                                &ui_events,
                                RuntimeStatusKind::Idle,
                                "Ready to record",
                            );
                        }
                    }
                    HotkeyEvent::OpenSettings => {
                        let _ = ui_events.send(UiEvent::ShowSettings);
                    }
                    HotkeyEvent::Quit => {
                        println!("[Skript] Quit shortcut activated.");
                        break;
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
                if let Some(level) = recording_level.as_ref() {
                    let rms = f32::from_bits(level.load(Ordering::Relaxed));
                    let normalized = (rms * 6.0).clamp(0.05, 1.0);
                    let _ = ui_events.send(UiEvent::RecordingLevel(normalized));
                }
            }
            _ = wait_recording_deadline(recording_deadline) => {
                if is_recording {
                    eprintln!(
                        "[Skript] Recording exceeded {} seconds; cancelling.",
                        MAX_RECORDING_DURATION.as_secs()
                    );
                    is_recording = false;
                    stop_requested = false;
                    recording_deadline = None;
                    recording_level = None;
                    if let Some(rec) = recorder.take() {
                        let _ = rec.stop();
                    }
                    last_activity = Instant::now();
                    send_status(
                        &ui_events,
                        RuntimeStatusKind::Idle,
                        "Ready to record",
                    );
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
                println!("[Skript] RECORDING STOP");
                println!(
                    "[Skript] Captured {:.2} seconds ({} samples).",
                    audio.duration_seconds(),
                    audio.samples.len()
                );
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
                        match transcribe_and_format(&mut asr_worker, &processed, &ui_events)
                            .await
                        {
                            Ok(insertion_text) => {
                                let trimmed = insertion_text.trim();
                                if !trimmed.is_empty() {
                                    release_modifiers_before_typing();
                                    println!("[Skript] Injecting transcription: {trimmed}");
                                    match type_unicode_text(trimmed) {
                                        Ok(()) => true,
                                        Err(()) => {
                                            eprintln!("[Skript] Text injection failed.");
                                            failure_detail = "Could not insert text";
                                            false
                                        }
                                    }
                                } else {
                                    println!("[Skript] Transcription was empty.");
                                    true
                                }
                            }
                            Err(error) => {
                                eprintln!("[Skript] Transcription failed: {error}");
                                failure_detail = "Transcription failed";
                                false
                            }
                        }
                    }
                    Err(error) => {
                        eprintln!("[Skript] Audio preprocessing failed: {error}");
                        failure_detail = "Audio processing failed";
                        false
                    }
                };

                publish_worker_status(&asr_worker, &ui_events).await;

                if success {
                    send_status(
                        &ui_events,
                        RuntimeStatusKind::Idle,
                        "Ready to record",
                    );
                } else {
                    send_status(
                        &ui_events,
                        RuntimeStatusKind::Error,
                        failure_detail,
                    );
                }
            }
            last_activity = Instant::now();
        }
    }

    if let Some(rec) = recorder.take() {
        let _ = rec.stop();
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
