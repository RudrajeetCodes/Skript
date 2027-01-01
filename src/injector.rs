use std::{error::Error, os::unix::fs::FileTypeExt, path::PathBuf, process::Stdio};

use tokio::{
    io::AsyncWriteExt,
    net::UnixDatagram,
    process::Command,
    time::{sleep, timeout, Duration},
};

type InjectorResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

fn is_socket(path: &PathBuf) -> bool {
    path.metadata()
        .is_ok_and(|metadata| metadata.file_type().is_socket())
}

async fn resolve_ydotool_socket() -> InjectorResult<PathBuf> {
    let mut candidates = Vec::new();

    // 1. Explicitly configured socket.
    if let Some(socket) = std::env::var_os("YDOTOOL_SOCKET") {
        candidates.push(PathBuf::from(socket));
    }

    // 2. Standard user runtime socket.
    if let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR") {
        candidates.push(PathBuf::from(runtime_dir).join(".ydotool_socket"));
    }

    // 3. Common system-wide socket locations.
    candidates.push(PathBuf::from("/tmp/.ydotool_socket"));
    candidates.push(PathBuf::from("/run/ydotool/ydotool.sock"));

    // Remove duplicate paths.
    let mut unique_candidates = Vec::new();

    for path in candidates {
        if !unique_candidates.contains(&path) {
            unique_candidates.push(path);
        }
    }

    for path in unique_candidates {
        if !is_socket(&path) {
            eprintln!("[Skript] Skipping unavailable socket: {}", path.display());
            continue;
        }

        // ydotoold uses a Unix datagram socket.
        // Verify that the socket can be connected.
        match timeout(Duration::from_millis(500), async {
            let socket = UnixDatagram::unbound()?;
            socket.connect(&path)?;
            Ok::<(), std::io::Error>(())
        })
        .await
        {
            Ok(Ok(())) => {
                println!("[Skript] Connected to ydotool socket: {}", path.display());

                return Ok(path);
            }

            Ok(Err(error)) => {
                eprintln!(
                    "[Skript] Socket connection failed ({}): {}",
                    path.display(),
                    error
                );
            }

            Err(_) => {
                eprintln!("[Skript] Socket connection timed out: {}", path.display());
            }
        }
    }

    Err("No responsive ydotool daemon found. Ensure ydotool.service is running.".into())
}

struct ClipboardSnapshot {
    mime: String,
    bytes: Vec<u8>,
}

async fn set_clipboard_bytes(bytes: &[u8], mime: &str) -> InjectorResult<()> {
    let mut child = Command::new("wl-copy")
        .arg("--type")
        .arg(mime)
        .stdin(Stdio::piped())
        .spawn()?;

    let mut stdin = child.stdin.take().ok_or("Could not open wl-copy stdin")?;

    stdin.write_all(bytes).await?;
    drop(stdin);

    let status = child.wait().await?;

    if !status.success() {
        return Err("wl-copy failed".into());
    }

    Ok(())
}

async fn set_clipboard(text: &str) -> InjectorResult<()> {
    set_clipboard_bytes(text.as_bytes(), "text/plain;charset=utf-8").await
}

async fn read_clipboard() -> Option<ClipboardSnapshot> {
    let types = Command::new("wl-paste")
        .arg("--list-types")
        .output()
        .await
        .ok()?;

    if !types.status.success() {
        return None;
    }

    let types_output = String::from_utf8_lossy(&types.stdout);
    let available: Vec<&str> = types_output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();

    let preferred = [
        "text/plain;charset=utf-8",
        "text/plain",
        "UTF8_STRING",
        "STRING",
        "TEXT",
    ];
    let mime = preferred
        .iter()
        .find(|candidate| available.contains(candidate))
        .copied()
        .or_else(|| available.first().copied())?
        .to_owned();

    let data = Command::new("wl-paste")
        .args(["--no-newline", "--type", &mime])
        .output()
        .await
        .ok()?;

    if !data.status.success() {
        return None;
    }

    Some(ClipboardSnapshot {
        mime,
        bytes: data.stdout,
    })
}

pub async fn inject_text(text: &str) -> InjectorResult<()> {
    if text.trim().is_empty() {
        return Ok(());
    }

    // Find a usable ydotool socket.
    let socket = resolve_ydotool_socket().await?;

    // Snapshot the clipboard before replacing it. Preserve its real MIME type
    // and raw bytes so non-text contents (images, files) are not corrupted.
    let previous_clipboard = read_clipboard().await;

    // Copy transcription.
    set_clipboard(text).await?;

    // Paste into the focused application.
    let paste_result = Command::new("ydotool")
        .env("YDOTOOL_SOCKET", &socket)
        .args(["key", "-d", "15", "29:1", "47:1", "47:0", "29:0"])
        .status()
        .await;

    // Check the paste result before restoring the clipboard.
    match paste_result {
        Ok(status) if status.success() => status,

        Ok(_) => {
            eprintln!("[Skript] Paste failed. Transcription remains in clipboard.");
            return Err("ydotool paste failed. Transcription remains in clipboard.".into());
        }

        Err(error) => {
            eprintln!(
                "[Skript] Could not execute ydotool. Transcription remains in clipboard: {error}"
            );
            return Err(error.into());
        }
    };

    // Allow the target application to read the clipboard before restoring it.
    sleep(Duration::from_millis(600)).await;

    // Restore the previous clipboard only after a successful paste.
    if let Some(previous) = previous_clipboard {
        if let Err(error) = set_clipboard_bytes(&previous.bytes, &previous.mime).await {
            eprintln!("[Skript] Clipboard restoration failed: {error}");
        }
    }

    println!("[Skript] Text injected successfully.");

    Ok(())
}
