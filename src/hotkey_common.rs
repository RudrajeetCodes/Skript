use std::env;
use std::error::Error;
use std::sync::{mpsc::Sender, Arc, Mutex};
use std::time::Duration;

use tokio::process::Command;
use tokio::time::sleep;

use crate::asr::AsrWorker;
use crate::audio_processor::ProcessedAudio;
use crate::hotkey::{RuntimeStatusKind, UiEvent};

type BoxError = Box<dyn Error + Send + Sync>;

pub(crate) const MAX_RECORDING_DURATION: Duration = Duration::from_secs(120);
const RELEASES_PAGE_URL: &str = "https://github.com/RudrajeetCodes/Skript/releases/latest";
const RELEASE_TAG_URL_PREFIX: &str = "https://raw.githubusercontent.com/RudrajeetCodes/Skript/";
const UPDATE_CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

#[cfg(windows)]
const NULL_DEVICE: &str = "NUL";
#[cfg(not(windows))]
const NULL_DEVICE: &str = "/dev/null";

pub(crate) fn gpu_acceleration_enabled() -> bool {
    env::var("SKRIPT_USE_GPU")
        .ok()
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or_else(crate::config::load_gpu_enabled)
}

pub(crate) fn send_status(
    ui_events: &Sender<UiEvent>,
    kind: RuntimeStatusKind,
    detail: impl Into<String>,
) {
    let _ = ui_events.send(UiEvent::StatusChanged {
        kind,
        detail: detail.into(),
    });
}

pub(crate) async fn ensure_worker(
    asr_worker: &mut Option<AsrWorker>,
) -> Result<&AsrWorker, BoxError> {
    if asr_worker.is_none() {
        println!("[Skript] Starting ASR worker on demand...");
        *asr_worker = Some(AsrWorker::start().await?);
    }
    Ok(asr_worker.as_ref().expect("ASR worker initialized"))
}

pub(crate) async fn publish_worker_status(
    asr_worker: &Option<AsrWorker>,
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

pub(crate) async fn transcribe_and_format(
    asr_worker: &mut Option<AsrWorker>,
    processed: &ProcessedAudio,
    ui_events: &Sender<UiEvent>,
) -> Result<String, BoxError> {
    println!("[Skript] Sending audio to ASR worker...");
    let worker = ensure_worker(asr_worker).await?;
    let text = worker.transcribe(processed, "hinglish").await?;
    println!("[Skript] TRANSCRIPTION: {text}");

    if !crate::config::load_processing() {
        return Ok(text);
    }

    send_status(ui_events, RuntimeStatusKind::Processing, "Formatting transcript...");
    match worker.format_text(&text).await {
        Ok(formatted) if !formatted.trim().is_empty() => {
            println!("[Skript] Local formatting completed.");
            Ok(formatted)
        }
        Ok(_) => {
            eprintln!(
                "[Skript] Formatter returned empty text; using the original transcript."
            );
            Ok(text)
        }
        Err(error) => {
            eprintln!(
                "[Skript] Formatting unavailable; using the original transcript: {error}"
            );
            Ok(text)
        }
    }
}

pub(crate) fn release_tag_from_effective_url(url: &str) -> Option<&str> {
    let tag = url.trim().trim_end_matches('/').rsplit('/').next()?;
    if tag.is_empty() || tag == "latest" || tag == "releases" || tag == "tag" {
        return None;
    }
    Some(tag)
}

pub(crate) fn installer_url_for_tag(tag: Option<&str>) -> String {
    match tag {
        Some(tag) => format!("{RELEASE_TAG_URL_PREFIX}{tag}/install.sh"),
        None => "https://raw.githubusercontent.com/RudrajeetCodes/Skript/main/install.sh".to_owned(),
    }
}

#[cfg(windows)]
pub(crate) fn windows_installer_url_for_tag(tag: Option<&str>) -> String {
    match tag {
        Some(tag) => format!("{RELEASE_TAG_URL_PREFIX}{tag}/install.ps1"),
        None => "https://raw.githubusercontent.com/RudrajeetCodes/Skript/main/install.ps1".to_owned(),
    }
}

pub(crate) fn releases_page_url() -> &'static str {
    RELEASES_PAGE_URL
}

pub(crate) fn is_newer_version(latest: &str, current: &str) -> bool {
    let parse = |version: &str| -> Option<Vec<u64>> {
        version
            .trim_start_matches('v')
            .split('.')
            .map(|part| part.parse::<u64>().ok())
            .collect()
    };
    let (Some(mut latest), Some(mut current)) = (parse(latest), parse(current)) else {
        return false;
    };
    let width = latest.len().max(current.len());
    latest.resize(width, 0);
    current.resize(width, 0);
    latest > current
}

pub(crate) async fn fetch_latest_release_tag() -> Option<String> {
    let mut command = Command::new("curl");
    command.args([
        "-fsSL",
        "--max-time",
        "5",
        "-o",
        NULL_DEVICE,
        "-w",
        "%{url_effective}",
        RELEASES_PAGE_URL,
    ]);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    let output = command.output().await.ok()?;
    if !output.status.success() {
        return None;
    }
    release_tag_from_effective_url(&String::from_utf8_lossy(&output.stdout)).map(ToOwned::to_owned)
}

fn current_version() -> String {
    if cfg!(debug_assertions) {
        env::var("SKRIPT_CURRENT_VERSION").unwrap_or_else(|_| env!("CARGO_PKG_VERSION").to_owned())
    } else {
        env!("CARGO_PKG_VERSION").to_owned()
    }
}

pub(crate) fn spawn_update_checker(
    ui_events: Sender<UiEvent>,
) -> Arc<Mutex<Option<String>>> {
    let latest_release_tag = Arc::new(Mutex::new(None::<String>));
    let latest_release_tag_for_check = Arc::clone(&latest_release_tag);
    tokio::spawn(async move {
        let mut last_prompted_version: Option<String> = None;
        loop {
            if let Some(tag) = fetch_latest_release_tag().await {
                let latest = tag.trim_start_matches('v').to_owned();
                let skipped = crate::config::load_skipped_update_version();
                if is_newer_version(&latest, &current_version())
                    && skipped.as_deref() != Some(latest.as_str())
                    && last_prompted_version.as_deref() != Some(latest.as_str())
                {
                    if let Ok(mut stored_tag) = latest_release_tag_for_check.lock() {
                        *stored_tag = Some(tag);
                    }
                    last_prompted_version = Some(latest.clone());
                    let _ = ui_events.send(UiEvent::UpdateAvailable(latest));
                }
            }
            sleep(UPDATE_CHECK_INTERVAL).await;
        }
    });
    latest_release_tag
}

pub(crate) fn normalize_skipped_version(version: &str) -> Option<String> {
    let version = version.trim().trim_start_matches('v');
    if version.is_empty() {
        None
    } else {
        Some(version.to_owned())
    }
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
}

#[cfg(test)]
mod update_url_tests {
    use super::{installer_url_for_tag, normalize_skipped_version, release_tag_from_effective_url};

    #[test]
    fn release_redirect_parsing_and_installer_urls_are_pinned_to_tags() {
        assert_eq!(
            release_tag_from_effective_url(
                "https://github.com/RudrajeetCodes/Skript/releases/tag/v1.2.3"
            ),
            Some("v1.2.3")
        );
        assert_eq!(
            release_tag_from_effective_url(
                "https://github.com/RudrajeetCodes/Skript/releases/latest"
            ),
            None
        );
        assert_eq!(
            release_tag_from_effective_url(
                "https://github.com/RudrajeetCodes/Skript/releases"
            ),
            None
        );
        assert_eq!(
            installer_url_for_tag(Some("v1.2.3")),
            "https://raw.githubusercontent.com/RudrajeetCodes/Skript/v1.2.3/install.sh"
        );
        assert_eq!(
            installer_url_for_tag(None),
            "https://raw.githubusercontent.com/RudrajeetCodes/Skript/main/install.sh"
        );
    }

    #[test]
    fn skipped_version_normalization_matches_config() {
        assert_eq!(normalize_skipped_version(" v1.2.3 "), Some("1.2.3".into()));
        assert_eq!(normalize_skipped_version(""), None);
        assert_eq!(normalize_skipped_version("v"), None);
    }
}
