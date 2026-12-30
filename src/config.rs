use std::env;
use std::fs;
use std::path::PathBuf;

use serde_json::{json, Value};

const APP_DIR: &str = "skript";
const CONFIG_FILE: &str = "config.json";

const DEFAULT_MICROPHONE: &str = "Default Microphone";
const DEFAULT_KEYBIND: &str = "<Control><Shift>l";

fn config_path() -> PathBuf {
    #[cfg(windows)]
    let base_dir = env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join("AppData").join("Roaming")))
        .unwrap_or_else(|| PathBuf::from("."));

    #[cfg(not(windows))]
    let base_dir = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));

    base_dir.join(APP_DIR).join(CONFIG_FILE)
}

fn load_config() -> Value {
    fs::read_to_string(config_path())
        .ok()
        .and_then(|contents| serde_json::from_str(&contents).ok())
        .unwrap_or_else(|| json!({}))
}

fn save_config(config: &Value) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let path = config_path();

    let parent = path.parent().ok_or("Invalid configuration directory")?;

    fs::create_dir_all(parent)?;

    let contents = serde_json::to_string_pretty(config)?;
    let temporary_path = path.with_extension("json.tmp");

    fs::write(&temporary_path, contents)?;
    fs::rename(&temporary_path, &path)?;

    Ok(())
}

pub fn load_microphone() -> String {
    load_config()
        .get("microphone")
        .and_then(Value::as_str)
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(DEFAULT_MICROPHONE)
        .to_string()
}

pub fn save_microphone(name: &str) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut config = load_config();
    config["microphone"] = json!(name);
    save_config(&config)
}

pub fn load_keybind() -> String {
    load_config()
        .get("keybind")
        .and_then(Value::as_str)
        .filter(|key| !key.trim().is_empty())
        .unwrap_or(DEFAULT_KEYBIND)
        .to_string()
}

pub fn load_shortcut_id() -> Option<String> {
    load_config()
        .get("shortcut_id")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .map(ToOwned::to_owned)
}

pub fn save_keybind(
    keybind: &str,
    shortcut_id: &str,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut config = load_config();
    config["keybind"] = json!(keybind);
    config["shortcut_id"] = json!(shortcut_id);
    save_config(&config)
}

pub fn load_skipped_update_version() -> Option<String> {
    load_config()
        .get("skipped_update_version")
        .and_then(Value::as_str)
        .filter(|version| !version.trim().is_empty())
        .map(ToOwned::to_owned)
}

pub fn save_skipped_update_version(
    version: &str,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut config = load_config();
    config["skipped_update_version"] = json!(version);
    save_config(&config)
}

pub fn load_dark_mode() -> bool {
    load_config()
        .get("dark_mode")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

pub fn save_dark_mode(enabled: bool) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut config = load_config();
    config["dark_mode"] = json!(enabled);
    save_config(&config)
}

pub fn load_processing() -> bool {
    load_config()
        .get("processing")
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

pub fn save_processing(enabled: bool) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut config = load_config();
    config["processing"] = json!(enabled);
    save_config(&config)
}

pub fn load_gpu_enabled() -> bool {
    load_config()
        .get("gpu_enabled")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

pub fn save_gpu_enabled(enabled: bool) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut config = load_config();
    config["gpu_enabled"] = json!(enabled);
    save_config(&config)
}
