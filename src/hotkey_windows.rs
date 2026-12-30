use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use tokio::sync::mpsc::UnboundedReceiver;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, VK_CONTROL, VK_LWIN, VK_MENU, VK_SHIFT, VK_SPACE,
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
}

const MAX_RECORDING_DURATION: Duration = Duration::from_secs(60);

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

fn is_key_down(vk: i32) -> bool {
    unsafe { (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 }
}

fn is_shortcut_pressed(s: &ParsedShortcut) -> bool {
    if s.ctrl && !is_key_down(VK_CONTROL as i32) {
        return false;
    }
    if s.shift && !is_key_down(VK_SHIFT as i32) {
        return false;
    }
    if s.alt && !is_key_down(VK_MENU as i32) {
        return false;
    }
    if s.win && !is_key_down(VK_LWIN as i32) {
        return false;
    }
    is_key_down(s.vk)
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
        unsafe {
            SendInput(
                inputs.len() as u32,
                inputs.as_ptr(),
                std::mem::size_of::<INPUT>() as i32,
            );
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
    let mut shortcut = parse_shortcut(&crate::config::load_keybind());
    let mut is_recording = false;
    let mut was_pressed = false;
    let mut recorder: Option<AudioRecorder> = None;
    let mut recording_deadline: Option<Instant> = None;

    println!("[Skript] Windows hotkey listener active.");
    send_status(&ui_events, RuntimeStatusKind::Idle, "Ready to record");

    let mut poll = tokio::time::interval(Duration::from_millis(25));

    loop {
        tokio::select! {
            Some(cmd) = commands.recv() => {
                match cmd {
                    BackendCommand::Quit => break,
                    BackendCommand::SetKeybind(kb) => {
                        shortcut = parse_shortcut(&kb);
                        let _ = ui_events.send(UiEvent::KeybindChanged(kb));
                    }
                    BackendCommand::SetGpuEnabled(_) => {
                        if let Some(worker) = asr_worker.as_mut() {
                            let _ = worker.restart().await;
                        }
                    }
                    BackendCommand::OpenUpdate => {
                        let _ = std::process::Command::new("cmd")
                            .args(["/C", "start", "", "https://github.com/RudrajeetCodes/Skript/releases/latest"])
                            .spawn();
                    }
                    BackendCommand::SkipUpdate(v) => {
                        let _ = crate::config::save_skipped_update_version(&v);
                    }
                    BackendCommand::SetDarkMode(_) => {}
                }
            }
            _ = poll.tick() => {
                let pressed = is_shortcut_pressed(&shortcut);
                if pressed && !was_pressed && !is_recording {
                    let mic = crate::config::load_microphone();
                    let device = if mic == "Default Microphone" { None } else { Some(mic.as_str()) };
                    if let Ok(rec) = AudioRecorder::start_with_device(device) {
                        recorder = Some(rec);
                        is_recording = true;
                        recording_deadline = Some(Instant::now() + MAX_RECORDING_DURATION);
                        send_status(&ui_events, RuntimeStatusKind::Recording, "Listening...");
                    }
                } else if (!pressed && was_pressed && is_recording)
                    || (is_recording && recording_deadline.is_some_and(|d| Instant::now() >= d))
                {
                    is_recording = false;
                    recording_deadline = None;
                    if let Some(rec) = recorder.take() {
                        let audio = rec.stop();
                        send_status(&ui_events, RuntimeStatusKind::Processing, "Transcribing audio...");
                        if let Ok(processed) = preprocess(&audio) {
                            if asr_worker.is_none() {
                                asr_worker = AsrWorker::start().await.ok();
                            }
                            if let Some(worker) = asr_worker.as_mut() {
                                if let Ok(text) = worker.transcribe(&processed, "default").await {
                                    let trimmed = text.trim();
                                    if !trimmed.is_empty() {
                                        type_unicode_text(trimmed);
                                    }
                                }
                            }
                        }
                        send_status(&ui_events, RuntimeStatusKind::Idle, "Ready to record");
                    }
                }
                was_pressed = pressed;
            }
        }
    }

    if let Some(worker) = asr_worker.take() {
        let _ = worker.shutdown().await;
    }
    Ok(())
}
