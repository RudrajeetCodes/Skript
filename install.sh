#!/usr/bin/env bash
set -Eeuo pipefail

APP_NAME="Skript"
APP_ID="skript-overlay@local"
INSTALL_DIR="${HOME}/.local/share/skript"
BIN_DIR="${HOME}/.local/bin"
EXTENSION_DIR="${HOME}/.local/share/gnome-shell/extensions/${APP_ID}"
ARCHIVE_URL="${SKRIPT_ARCHIVE_URL:-https://github.com/RudrajeetCodes/Skript/releases/latest/download/skript-linux-x86_64.tar.gz}"

log()  { printf '\033[1;32m[Skript]\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33m[Warning]\033[0m %s\n' "$*" >&2; }
fail() { printf '\033[1;31m[Error]\033[0m %s\n' "$*" >&2; exit 1; }

[[ $EUID -ne 0 ]] || fail "Do not run this installer as root."
[[ -f /etc/fedora-release ]] || fail "This release currently supports Fedora only."
[[ "$(uname -m)" == "x86_64" ]] || fail "Only x86_64 is supported."
[[ "${XDG_SESSION_TYPE:-}" == "wayland" ]] || fail "Skript currently requires a Wayland session."
[[ "${XDG_CURRENT_DESKTOP:-}" == *GNOME* ]] || fail "Skript currently requires GNOME."

for cmd in curl tar python3 sudo; do
    command -v "$cmd" >/dev/null 2>&1 || fail "Missing required command: $cmd"
done

log "Installing system dependencies..."
sudo dnf install -y ydotool wl-clipboard python3 python3-pip

command -v ydotool >/dev/null || fail "ydotool installation failed."
command -v wl-copy >/dev/null || fail "wl-clipboard installation failed."

log "Enabling ydotool service..."
sudo systemctl enable --now ydotool.service

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

if [[ -n "${1:-}" ]]; then
    ARCHIVE="$(realpath "$1")"
    [[ -f "$ARCHIVE" ]] || fail "Archive not found: $ARCHIVE"
else
    ARCHIVE="${TMP_DIR}/skript-linux-x86_64.tar.gz"
    log "Downloading Skript release..."
    curl -fL "$ARCHIVE_URL" -o "$ARCHIVE"
fi

log "Extracting release..."
tar -xzf "$ARCHIVE" -C "$TMP_DIR"

PACKAGE_DIR="${TMP_DIR}/skript-linux-x86_64"

[[ -x "${PACKAGE_DIR}/bin/skript" ]] || fail "Release binary missing."
[[ -f "${PACKAGE_DIR}/worker/main.py" ]] || fail "Python worker missing."
[[ -f "${PACKAGE_DIR}/models/hinglish/ct2/int8/model.bin" ]] || fail "ASR model missing."
[[ -f "${PACKAGE_DIR}/gnome-extension/${APP_ID}/extension.js" ]] || fail "GNOME extension missing."

log "Installing application files..."
mkdir -p "$INSTALL_DIR" "$BIN_DIR" "$EXTENSION_DIR"

cp -a "${PACKAGE_DIR}/bin" "$INSTALL_DIR/"
cp -a "${PACKAGE_DIR}/worker" "$INSTALL_DIR/"
# Replace the bundled model safely; existing model files may be read-only.
rm -rf "$INSTALL_DIR/models"
cp -a "${PACKAGE_DIR}/models" "$INSTALL_DIR/"
cp -a "${PACKAGE_DIR}/gnome-extension/${APP_ID}/." "$EXTENSION_DIR/"

chmod +x "$INSTALL_DIR/bin/skript"

log "Creating isolated Python environment..."
if [[ ! -x "${INSTALL_DIR}/venv/bin/python" ]]; then
    python3 -m venv "${INSTALL_DIR}/venv"
fi

"${INSTALL_DIR}/venv/bin/python" -m pip install --upgrade pip
"${INSTALL_DIR}/venv/bin/python" -m pip install "faster-whisper==1.2.1"

log "Creating launcher..."
cat > "${BIN_DIR}/skript" <<'LAUNCHER'
#!/usr/bin/env bash
export SKRIPT_DATA_DIR="${HOME}/.local/share/skript"
exec "${SKRIPT_DATA_DIR}/bin/skript" "$@"
LAUNCHER
chmod +x "${BIN_DIR}/skript"

log "Enabling GNOME extension..."
if command -v gnome-extensions >/dev/null 2>&1; then
    gnome-extensions enable "$APP_ID" || warn "Extension installed, but enabling failed. You may need to log out and back in."
else
    warn "gnome-extensions command not found. Extension was installed but not enabled."
fi

if [[ ":${PATH}:" != *":${BIN_DIR}:"* ]]; then
    warn "${BIN_DIR} is not in PATH."
    warn "Add this to ~/.bashrc or ~/.zshrc:"
    printf 'export PATH="$HOME/.local/bin:$PATH"\n'
fi

log "Installation complete."
log "Launch with: ${BIN_DIR}/skript"
