
slint::include_modules!();

use slint::{ModelRc, SharedString, VecModel};
use std::rc::Rc;

pub fn run() -> Result<(), slint::PlatformError> {
    let ui = Overlay::new()?;
    ui.run()
}

pub fn run_settings() -> Result<(), slint::PlatformError> {
    let ui = SettingsWindow::new()?;

    // Load saved configuration.
    let selected_microphone = crate::config::load_microphone();
    let selected_keybind = crate::config::load_keybind();

    // Populate microphone list.
    let mut microphones = vec![
        SharedString::from("Default Microphone"),
    ];

    if selected_microphone != "Default Microphone" {
        microphones.push(SharedString::from(selected_microphone.as_str()));
    }

    ui.set_microphones(ModelRc::from(Rc::new(
        VecModel::from(microphones),
    )));

    // Apply saved settings to UI.
    ui.set_microphone(SharedString::from(selected_microphone));
    ui.set_keybind(SharedString::from(selected_keybind));

    // Save microphone changes.
    ui.on_microphone_selected(|microphone| {
        if let Err(error) = crate::config::save_microphone(microphone.as_str()) {
            eprintln!("[Skript] Could not save microphone: {error}");
        } else {
            println!("[Skript] Microphone saved: {microphone}");
        }
    });

    // Save keybind changes.
    ui.on_keybind_changed(|keybind| {
        if let Err(error) = crate::config::save_keybind(keybind.as_str()) {
            eprintln!("[Skript] Could not save keybind: {error}");
        } else {
            println!("[Skript] Keybind saved: {keybind}");
        }
    });

    let weak = ui.as_weak();

    ui.on_close(move || {
        if let Some(ui) = weak.upgrade() {
            let _ = ui.window().hide();
        }
    });

    let weak = ui.as_weak();

    ui.on_minimize(move || {
        if let Some(ui) = weak.upgrade() {
            ui.window().set_minimized(true);
        }
    });

    ui.run()
}
