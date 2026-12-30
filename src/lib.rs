pub mod app;
pub mod asr;
pub mod audio;
pub mod audio_processor;
pub mod config;
#[cfg(target_os = "linux")]
pub mod hotkey;
#[cfg(target_os = "windows")]
pub mod hotkey_windows;
#[cfg(target_os = "windows")]
pub use hotkey_windows as hotkey;
#[cfg(target_os = "linux")]
pub mod injector;
pub mod instance_lock;
pub mod speech;
pub mod system_info;
#[cfg(target_os = "windows")]
pub mod tray_windows;
