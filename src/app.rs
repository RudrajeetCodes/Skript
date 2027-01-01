slint::include_modules!();

use slint::{ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::Receiver;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

use crate::hotkey::{BackendCommand, UiEvent};
#[cfg(not(windows))]
use std::process::{Command, Stdio};

#[cfg(not(windows))]
fn play_sound(sound_paths: &[&str]) {
    let paths: Vec<String> = sound_paths.iter().map(|s| (*s).to_string()).collect();
    std::thread::spawn(move || {
        for path in &paths {
            if !std::path::Path::new(path).exists() {
                continue;
            }
            for binary in &["paplay", "aplay", "canberra-gtk-play"] {
                if let Ok(mut child) = Command::new(binary)
                    .arg(path)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                {
                    let _ = child.wait();
                    return;
                }
            }
        }
    });
}

#[cfg(windows)]
fn play_sound(sound_paths: &[&str]) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Media::Audio::{
        PlaySoundW, SND_ALIAS, SND_ASYNC, SND_FILENAME, SND_NODEFAULT,
    };

    let paths: Vec<String> = sound_paths.iter().map(|s| (*s).to_string()).collect();
    std::thread::spawn(move || {
        for path in &paths {
            if !std::path::Path::new(path).exists() {
                continue;
            }
            let wide: Vec<u16> = std::ffi::OsStr::new(path)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            let played = unsafe {
                PlaySoundW(
                    wide.as_ptr(),
                    std::ptr::null_mut(),
                    SND_FILENAME | SND_ASYNC | SND_NODEFAULT,
                )
            };
            if played != 0 {
                return;
            }
        }
        let alias: Vec<u16> = "SystemAsterisk\0".encode_utf16().collect();
        unsafe {
            PlaySoundW(
                alias.as_ptr(),
                std::ptr::null_mut(),
                SND_ALIAS | SND_ASYNC | SND_NODEFAULT,
            );
        }
    });
}

fn play_ui_click() {
    let local_click = format!("{}/assets/sounds/click.wav", env!("CARGO_MANIFEST_DIR"));
    let exe_click = std::env::current_exe()
        .ok()
        .and_then(|path| {
            path.parent()
                .map(|dir| dir.join("assets").join("sounds").join("click.wav"))
        })
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    play_sound(&[
        exe_click.as_str(),
        local_click.as_str(),
        "/usr/share/skript/assets/sounds/click.wav",
        "/usr/share/sounds/freedesktop/stereo/message.oga",
        "/usr/share/sounds/freedesktop/stereo/audio-volume-change.oga",
    ]);
}

fn play_ui_sound() {
    play_sound(&[
        "/usr/share/sounds/freedesktop/stereo/complete.oga",
        "/usr/share/sounds/freedesktop/stereo/dialog-information.oga",
        "/usr/share/sounds/freedesktop/stereo/camera-shutter.oga",
    ]);
}

pub fn run() -> Result<(), slint::PlatformError> {
    let ui = Overlay::new()?;
    ui.run()
}

#[cfg(windows)]
struct OverlayAnimation {
    phase: i32,
    started: std::time::Instant,
    clock_started: std::time::Instant,
    level: f32,
    target_level: f32,
    success: bool,
}

#[cfg(windows)]
fn show_windows_overlay(overlay: &Overlay) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetSystemMetrics, SetForegroundWindow, SM_CXSCREEN, SM_CYSCREEN,
    };

    overlay.set_dark_mode(crate::config::load_dark_mode());
    let previous = unsafe { GetForegroundWindow() };
    let scale = overlay.window().scale_factor().max(0.5);
    let screen_width = unsafe { GetSystemMetrics(SM_CXSCREEN) } as f32;
    let screen_height = unsafe { GetSystemMetrics(SM_CYSCREEN) } as f32;
    let x = ((screen_width - 156.0 * scale) / 2.0).max(0.0) as i32;
    let y = (screen_height - 160.0 * scale).max(0.0) as i32;

    overlay
        .window()
        .set_position(slint::PhysicalPosition::new(x, y));
    let _ = overlay.window().show();

    if !previous.is_null() && unsafe { GetForegroundWindow() } != previous {
        unsafe {
            SetForegroundWindow(previous);
        }
    }
}

#[cfg(windows)]
fn update_overlay_animation(overlay: &Overlay, anim: &mut OverlayAnimation) {
    let elapsed = anim.started.elapsed().as_secs_f32() * 1000.0;

    match anim.phase {
        1 if elapsed >= 440.0 => {
            anim.phase = 2;
            anim.started = std::time::Instant::now();
        }
        2 if elapsed >= 500.0 => {
            anim.phase = 3;
            anim.started = std::time::Instant::now();
        }
        5 if elapsed >= 1170.0 => {
            anim.phase = 6;
            anim.started = std::time::Instant::now();
        }
        6 if elapsed >= 480.0 => {
            anim.phase = 0;
            anim.level = 0.0;
            anim.target_level = 0.0;
            let _ = overlay.window().hide();
        }
        _ => {}
    }

    let elapsed = if anim.phase == 0 {
        0.0
    } else {
        anim.started.elapsed().as_secs_f32() * 1000.0
    };
    if anim.phase == 3 {
        anim.level += (anim.target_level - anim.level) * 0.35;
    } else if anim.phase == 0 {
        anim.level = 0.0;
    }
    overlay.set_phase(anim.phase);
    overlay.set_elapsed(elapsed);
    if anim.phase == 3 || anim.phase == 4 {
        overlay.set_t(anim.clock_started.elapsed().as_secs_f32());
    }
    if anim.phase == 3 {
        overlay.set_level(anim.level.clamp(0.0, 1.0));
    }
    overlay.set_success(anim.success);
}

struct UiPump {
    weak: slint::Weak<SettingsWindow>,
    ui_events: Receiver<UiEvent>,
    #[cfg(windows)]
    tray_events: Receiver<crate::tray_windows::TrayEvent>,
    #[cfg(windows)]
    commands: UnboundedSender<BackendCommand>,
    #[cfg(windows)]
    weak_overlay: slint::Weak<Overlay>,
    #[cfg(windows)]
    overlay_anim: Rc<RefCell<OverlayAnimation>>,
}

impl UiPump {
    fn drain(&mut self) {
        #[cfg(windows)]
        while let Ok(event) = self.tray_events.try_recv() {
            match event {
                crate::tray_windows::TrayEvent::Open => {
                    if let Some(ui) = self.weak.upgrade() {
                        let _ = ui.window().set_minimized(false);
                        let _ = ui.window().show();
                    }
                }
                crate::tray_windows::TrayEvent::Quit => {
                    let _ = self.commands.send(BackendCommand::Quit);
                    let _ = slint::quit_event_loop();
                }
            }
        }

        while let Ok(event) = self.ui_events.try_recv() {
            match event {
                UiEvent::ShowSettings => {
                    if let Some(ui) = self.weak.upgrade() {
                        let _ = ui.window().set_minimized(false);
                        let _ = ui.window().show();
                    }
                }
                UiEvent::KeybindChanged(keybind) => {
                    if let Some(ui) = self.weak.upgrade() {
                        ui.set_keybind(SharedString::from(keybind));
                    }
                }
                UiEvent::UpdateAvailable(version) => {
                    if let Some(ui) = self.weak.upgrade() {
                        ui.set_update_version(SharedString::from(version));
                        ui.set_show_update(true);
                    }
                }
                UiEvent::StatusChanged { kind, detail } => {
                    if let Some(ui) = self.weak.upgrade() {
                        ui.set_status_kind(SharedString::from(kind.as_str()));
                        ui.set_status_label(SharedString::from(kind.label()));
                        ui.set_status_detail(SharedString::from(detail));
                    }
                    #[cfg(windows)]
                    if let Some(overlay) = self.weak_overlay.upgrade() {
                        let mut anim = self.overlay_anim.borrow_mut();
                        let was_hidden = anim.phase == 0;
                        match kind {
                            crate::hotkey::RuntimeStatusKind::Recording => {
                                if was_hidden || anim.phase == 6 {
                                    anim.phase = 1;
                                    anim.started = std::time::Instant::now();
                                    anim.level = 0.0;
                                    anim.target_level = 0.0;
                                    anim.success = true;
                                    show_windows_overlay(&overlay);
                                } else if anim.phase == 5 {
                                    anim.phase = 3;
                                    anim.started = std::time::Instant::now();
                                    anim.level = 0.0;
                                    anim.target_level = 0.0;
                                }
                            }
                            crate::hotkey::RuntimeStatusKind::Processing => {
                                if was_hidden {
                                    show_windows_overlay(&overlay);
                                }
                                anim.phase = 4;
                                anim.started = std::time::Instant::now();
                            }
                            crate::hotkey::RuntimeStatusKind::Idle => {
                                if anim.phase != 0 && anim.phase != 6 {
                                    anim.phase = 5;
                                    anim.started = std::time::Instant::now();
                                    anim.success = true;
                                }
                            }
                            crate::hotkey::RuntimeStatusKind::Error => {
                                if was_hidden {
                                    show_windows_overlay(&overlay);
                                }
                                anim.phase = 5;
                                anim.started = std::time::Instant::now();
                                anim.success = false;
                            }
                        }
                    }
                }
                UiEvent::RecordingLevel(level) => {
                    #[cfg(windows)]
                    {
                        let mut anim = self.overlay_anim.borrow_mut();
                        anim.target_level = level.clamp(0.0, 1.0);
                    }
                    #[cfg(not(windows))]
                    let _ = level;
                }
                UiEvent::WorkerStatus {
                    gpu_active,
                    model_loaded,
                } => {
                    if let Some(ui) = self.weak.upgrade() {
                        ui.set_gpu_active(gpu_active);
                        ui.set_model_loaded(model_loaded);
                    }
                }
            }
        }
    }

    #[cfg(windows)]
    fn animate(&self) {
        if let Some(overlay) = self.weak_overlay.upgrade() {
            let mut anim = self.overlay_anim.borrow_mut();
            if anim.phase != 0 {
                update_overlay_animation(&overlay, &mut anim);
            }
        }
    }

    fn delay(&self) -> Duration {
        #[cfg(windows)]
        if self.overlay_anim.borrow().phase != 0 {
            return Duration::from_millis(16);
        }
        Duration::from_millis(50)
    }

    fn run_cycle(mut self) {
        self.drain();
        #[cfg(windows)]
        self.animate();
        let delay = self.delay();
        slint::Timer::single_shot(delay, move || self.run_cycle());
    }
}

pub fn run_settings(
    commands: UnboundedSender<BackendCommand>,
    ui_events: Receiver<UiEvent>,
) -> Result<(), slint::PlatformError> {
    let ui = SettingsWindow::new()?;
    let _ = slint::set_xdg_app_id("io.github.rudrajeetcodes.skript");

    #[cfg(windows)]
    let overlay = Overlay::new()?;
    #[cfg(windows)]
    let _ = overlay.window().hide();
    #[cfg(windows)]
    overlay.set_dark_mode(crate::config::load_dark_mode());
    #[cfg(windows)]
    let weak_overlay = overlay.as_weak();
    #[cfg(windows)]
    let overlay_anim = Rc::new(RefCell::new(OverlayAnimation {
        phase: 0,
        started: std::time::Instant::now(),
        clock_started: std::time::Instant::now(),
        level: 0.0,
        target_level: 0.0,
        success: true,
    }));
    #[cfg(windows)]
    {
        show_windows_overlay(&overlay);
        let _ = overlay.window().hide();
        ui.window()
            .on_close_requested(|| slint::CloseRequestResponse::HideWindow);
    }

    #[cfg(windows)]
    let (tray_events_tx, tray_events_rx) = std::sync::mpsc::channel();
    #[cfg(windows)]
    let _tray_handle = {
        let icon_path = std::env::current_exe()
            .ok()
            .and_then(|path| path.parent().map(|dir| dir.join("assets").join("icon.ico")))
            .filter(|path| path.is_file())
            .or_else(|| {
                let dev = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("assets")
                    .join("icon.ico");
                dev.is_file().then_some(dev)
            });
        crate::tray_windows::spawn(tray_events_tx, icon_path)
    };
    #[cfg(windows)]
    let commands_for_tray = commands.clone();

    // Collect system information.
    let system_info = crate::system_info::collect();

    // Populate system information in Settings UI.
    ui.set_gpu_name(SharedString::from(system_info.gpu_name));
    ui.set_cpu_name(SharedString::from(system_info.cpu_name));
    ui.set_cpu_cores(SharedString::from(system_info.cpu_cores));
    ui.set_memory_total(SharedString::from(system_info.memory_total));
    ui.set_memory_available(SharedString::from(system_info.memory_available));
    ui.set_gpu_vram(SharedString::from(system_info.gpu_vram));
    ui.set_integrated_gpu(SharedString::from(system_info.integrated_gpu));
    ui.set_os_name(SharedString::from(system_info.os_name));
    ui.set_kernel_version(SharedString::from(system_info.kernel_version));
    ui.set_app_version(SharedString::from(env!("CARGO_PKG_VERSION")));

    // Load saved configuration. The portal's actual trigger description will
    // replace this initial value once the backend finishes registering.
    let configured_microphone = crate::config::load_microphone();
    let selected_keybind = crate::config::load_keybind();

    let microphone_names = crate::audio::input_device_names();
    let selected_microphone = if microphone_names.contains(&configured_microphone) {
        configured_microphone.clone()
    } else {
        crate::audio::default_input_device_name()
            .filter(|name| microphone_names.contains(name))
            .or_else(|| microphone_names.first().cloned())
            .unwrap_or_else(|| configured_microphone.clone())
    };
    if selected_microphone != configured_microphone {
        if let Err(error) = crate::config::save_microphone(&selected_microphone) {
            eprintln!("[Skript] Could not save microphone: {error}");
        }
    }
    let known_microphones = Rc::new(RefCell::new(microphone_names.clone()));
    let microphones = microphone_names.into_iter().map(SharedString::from).collect::<Vec<_>>();

    ui.set_microphones(ModelRc::from(Rc::new(VecModel::from(microphones))));

    ui.set_microphone(SharedString::from(selected_microphone));
    ui.set_keybind(SharedString::from(selected_keybind));
    ui.set_processing(crate::config::load_processing());
    let initial_dark_mode = crate::config::load_dark_mode();
    ui.set_dark_mode(initial_dark_mode);
    let _ = commands.send(BackendCommand::SetDarkMode(initial_dark_mode));
    ui.set_gpu_enabled(crate::config::load_gpu_enabled());

    // Refresh the microphone list while Settings is open so newly plugged
    // microphones appear without restarting Skript.
    let weak = ui.as_weak();
    let microphone_timer = Timer::default();
    microphone_timer.start(TimerMode::Repeated, Duration::from_secs(2), move || {
        let Some(ui) = weak.upgrade() else {
            return;
        };
        if !ui.window().is_visible() {
            return;
        }

        let Some(latest) = crate::audio::refresh_input_device_names() else {
            return;
        };
        if latest.is_empty() || *known_microphones.borrow() == latest {
            return;
        }
        *known_microphones.borrow_mut() = latest.clone();

        let current = ui.get_microphone().to_string();
        let selected = if latest.iter().any(|name| name == &current) {
            current.clone()
        } else {
            crate::audio::default_input_device_name()
                .filter(|name| latest.iter().any(|available| available == name))
                .or_else(|| latest.first().cloned())
                .unwrap_or_else(|| current.clone())
        };
        let microphones = latest.into_iter().map(SharedString::from).collect::<Vec<_>>();
        ui.set_microphones(ModelRc::from(Rc::new(VecModel::from(microphones))));
        if selected != current {
            ui.set_microphone(SharedString::from(selected.clone()));
            if let Err(error) = crate::config::save_microphone(&selected) {
                eprintln!("[Skript] Could not save microphone: {error}");
            }
        }
    });

    // Microphone selection.
    ui.on_microphone_selected(|microphone| {
        if let Err(error) = crate::config::save_microphone(microphone.as_str()) {
            eprintln!("[Skript] Could not save microphone: {error}");
        } else {
            println!("[Skript] Microphone saved: {microphone}");
        }
    });

    ui.on_processing_toggled(|enabled| {
        play_ui_click();
        if let Err(error) = crate::config::save_processing(enabled) {
            eprintln!("[Skript] Could not save local formatting setting: {error}");
        } else {
            println!(
                "[Skript] Local AI formatting {}.",
                if enabled { "enabled" } else { "disabled" }
            );
        }
    });

    let commands_for_gpu = commands.clone();
    ui.on_gpu_toggled(move |enabled| {
        play_ui_click();
        if let Err(error) = crate::config::save_gpu_enabled(enabled) {
            eprintln!("[Skript] Could not save GPU acceleration setting: {error}");
            return;
        }
        println!(
            "[Skript] GPU acceleration {}.",
            if enabled { "enabled" } else { "disabled" }
        );
        let _ = commands_for_gpu.send(BackendCommand::SetGpuEnabled(enabled));
    });

    let commands_for_theme = commands.clone();
    #[cfg(windows)]
    let weak_overlay_for_theme = weak_overlay.clone();
    ui.on_dark_mode_toggled(move |enabled| {
        play_ui_click();
        #[cfg(windows)]
        if let Some(overlay) = weak_overlay_for_theme.upgrade() {
            overlay.set_dark_mode(enabled);
        }
        let _ = commands_for_theme.send(BackendCommand::SetDarkMode(enabled));
        if let Err(error) = crate::config::save_dark_mode(enabled) {
            eprintln!("[Skript] Could not save appearance setting: {error}");
        } else {
            println!(
                "[Skript] Dark mode {}.",
                if enabled { "enabled" } else { "disabled" }
            );
        }
    });

    // Save the shortcut captured by the Settings UI and ask the backend to
    // register it with the desktop portal using a fresh shortcut ID.
    let commands_for_keybind = commands.clone();
    ui.on_keybind_changed(move |keybind| {
        if commands_for_keybind
            .send(BackendCommand::SetKeybind(keybind.to_string()))
            .is_err()
        {
            eprintln!("[Skript] Could not update keybind: backend unavailable");
        }
    });

    // The edit callback only opens the in-app key capture popup.
    ui.on_edit_keybind(|| {});

    let commands_for_update = commands.clone();
    ui.on_update_install(move || {
        play_ui_sound();
        let _ = commands_for_update.send(BackendCommand::OpenUpdate);
    });

    let commands_for_skip = commands.clone();
    let weak_for_skip = ui.as_weak();
    ui.on_update_skip(move || {
        play_ui_sound();
        let version = weak_for_skip
            .upgrade()
            .map(|ui| ui.get_update_version().to_string())
            .unwrap_or_default();
        if version.trim().is_empty() {
            return;
        }
        if commands_for_skip
            .send(BackendCommand::SkipUpdate(version))
            .is_err()
        {
            eprintln!("[Skript] Could not skip update version: backend unavailable");
        }
    });

    ui.on_tab_selected(move |_| {
        play_ui_click();
    });

    // Close settings window.
    let weak = ui.as_weak();

    ui.on_request_close(move || {
        if let Some(ui) = weak.upgrade() {
            let _ = ui.window().hide();
        }
    });

    // Minimize settings window.
    let weak = ui.as_weak();

    ui.on_minimize(move || {
        if let Some(ui) = weak.upgrade() {
            ui.window().set_minimized(true);
        }
    });

    // Quit application.
    let commands_for_quit = commands.clone();

    ui.on_quit(move || {
        let _ = commands_for_quit.send(BackendCommand::Quit);
        let _ = slint::quit_event_loop();
    });

    let pump = UiPump {
        weak: ui.as_weak(),
        ui_events,
        #[cfg(windows)]
        tray_events: tray_events_rx,
        #[cfg(windows)]
        commands: commands_for_tray,
        #[cfg(windows)]
        weak_overlay: weak_overlay.clone(),
        #[cfg(windows)]
        overlay_anim,
    };
    slint::Timer::single_shot(Duration::from_millis(50), move || pump.run_cycle());

    let _ = ui.show();

    slint::run_event_loop_until_quit()
}
