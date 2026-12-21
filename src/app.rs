
slint::include_modules!();

use slint::{ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::rc::Rc;
use std::sync::mpsc::Receiver;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

use crate::hotkey::{BackendCommand, UiEvent};

pub fn run() -> Result<(), slint::PlatformError> {
    let ui = Overlay::new()?;
    ui.run()
}

pub fn run_settings(
    commands: UnboundedSender<BackendCommand>,
    ui_events: Receiver<UiEvent>,
) -> Result<(), slint::PlatformError> {
    let ui = SettingsWindow::new()?;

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

    // Load saved configuration.
    let selected_microphone = crate::config::load_microphone();
    let selected_keybind = crate::config::load_keybind();

    let mut microphones = vec![SharedString::from("Default Microphone")];

    if selected_microphone != "Default Microphone" {
        microphones.push(SharedString::from(selected_microphone.as_str()));
    }

    ui.set_microphones(ModelRc::from(Rc::new(VecModel::from(microphones))));

    ui.set_microphone(SharedString::from(selected_microphone));
    ui.set_keybind(SharedString::from(selected_keybind));

    // Microphone selection.
    ui.on_microphone_selected(|microphone| {
        if let Err(error) = crate::config::save_microphone(microphone.as_str()) {
            eprintln!("[Skript] Could not save microphone: {error}");
        } else {
            println!("[Skript] Microphone saved: {microphone}");
        }
    });

    // Keybind configuration.
    ui.on_keybind_changed(|keybind| {
        if let Err(error) = crate::config::save_keybind(keybind.as_str()) {
            eprintln!("[Skript] Could not save keybind: {error}");
        } else {
            println!("[Skript] Keybind saved: {keybind}");
        }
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

    // Poll backend events on the Slint UI thread.
    let weak = ui.as_weak();
    let timer = Timer::default();

    timer.start(TimerMode::Repeated, Duration::from_millis(100), move || {
        while let Ok(event) = ui_events.try_recv() {
            match event {
                UiEvent::ShowSettings => {
                    if let Some(ui) = weak.upgrade() {
                        let _ = ui.window().show();
                    }
                }
            }
        }
    });

    let _ = ui.show();

    slint::run_event_loop_until_quit()
}
