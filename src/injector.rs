
use std::error::Error;
use std::process::Stdio;

use tokio::{
    io::AsyncWriteExt,
    process::Command,
    time::{sleep, Duration},
};

type InjectorResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

async fn set_clipboard(text: &str) -> InjectorResult<()> {
    let mut child = Command::new("wl-copy")
        .arg("--type")
        .arg("text/plain;charset=utf-8")
        .stdin(Stdio::piped())
        .spawn()?;

    let mut stdin = child.stdin.take().ok_or("Could not open wl-copy stdin")?;

    stdin.write_all(text.as_bytes()).await?;
    drop(stdin);

    let status = child.wait().await?;

    if !status.success() {
        return Err("wl-copy failed".into());
    }

    Ok(())
}

pub async fn inject_text(text: &str) -> InjectorResult<()> {
    if text.trim().is_empty() {
        return Ok(());
    }

    // Save the current text clipboard.
    let previous_clipboard = Command::new("wl-paste")
        .arg("--no-newline")
        .output()
        .await?;

    let previous_text = if previous_clipboard.status.success() {
        Some(String::from_utf8_lossy(&previous_clipboard.stdout).into_owned())
    } else {
        None
    };

    // Copy the transcription.
    set_clipboard(text).await?;

    // Paste into the currently focused application.
    let paste_result = Command::new("ydotool")
        .args(["key", "29:1", "47:1", "47:0", "29:0"])
        .status()
        .await;

    // Allow the target application to read the clipboard.
    sleep(Duration::from_millis(350)).await;

    // Restore previous text clipboard.
    if let Some(previous_text) = previous_text {
        if let Err(error) = set_clipboard(&previous_text).await {
            eprintln!("[Skript] Clipboard restoration failed: {error}");
        }
    }

    let status = paste_result?;

    if !status.success() {
        return Err("ydotool paste failed".into());
    }

    println!("[Skript] Text injected successfully.");

    Ok(())
}
