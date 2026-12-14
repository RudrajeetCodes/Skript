#!/usr/bin/env bash
set -Eeuo pipefail

APP_ID="skript-overlay@local"
INSTALL_DIR="${HOME}/.local/share/skript"
BIN_DIR="${HOME}/.local/bin"
EXTENSION_DIR="${HOME}/.local/share/gnome-shell/extensions/${APP_ID}"
ARCHIVE_URL="${SKRIPT_ARCHIVE_URL:-https://github.com/RudrajeetCodes/Skript/releases/latest/download/skript-linux-x86_64.tar.gz}"

log()  { printf '\033[1;32m[Skript]\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33m[Warning]\033[0m %s\n' "$*" >&2; }
fail() { printf '\033[1;31m[Error]\033[0m %s\n' "$*" >&2; exit 1; }

[[ $EUID -ne 0 ]] || fail "Do not run as root."
[[ -f /etc/fedora-release ]] || fail "Fedora only."
[[ "$(uname -m)" == "x86_64" ]] || fail "x86_64 only."
[[ "${XDG_SESSION_TYPE:-}" == "wayland" ]] || fail "Wayland required."
[[ "${XDG_CURRENT_DESKTOP:-}" == *GNOME* ]] || fail "GNOME required."

for cmd in curl tar python3 sudo systemctl; do
    command -v "$cmd" >/dev/null 2>&1 || fail "Missing command: $cmd"
done

USER_ID="$(id -u)"
GROUP_ID="$(id -g)"
SOCKET_PATH=""

log "Installing dependencies..."
sudo dnf install -y ydotool wl-clipboard python3 python3-pip

command -v ydotool >/dev/null || fail "ydotool unavailable."
command -v wl-copy >/dev/null || fail "wl-clipboard unavailable."

CUSTOM_OVERRIDE="/etc/systemd/system/ydotool.service.d/override.conf"

if sudo test -f "$CUSTOM_OVERRIDE"; then
    log "Existing ydotool override detected; preserving it."

    EFFECTIVE_EXEC="$(systemctl show ydotool.service -p ExecStart --value)"
    if [[ "$EFFECTIVE_EXEC" =~ -p[[:space:]]([^[:space:]\;\}]+) ]]; then
        SOCKET_PATH="${BASH_REMATCH[1]}"
    else
        fail "Existing override has no detectable socket path. Refusing to change it."
    fi
else
    log "Configuring Skript ydotool socket..."

    DROPIN_DIR="/etc/systemd/system/ydotool.service.d"
    DROPIN_FILE="${DROPIN_DIR}/skript.conf"
    SOCKET_PATH="/run/ydotool/ydotool.sock"

    sudo mkdir -p "$DROPIN_DIR"

    if ! sudo test -f "$DROPIN_FILE"; then
        sudo tee "$DROPIN_FILE" >/dev/null <<EOF
[Service]
RuntimeDirectory=ydotool
RuntimeDirectoryMode=0755
ExecStart=
ExecStart=/usr/bin/ydotoold -p ${SOCKET_PATH} -P 0600 -o ${USER_ID}:${GROUP_ID}
EOF
    else
        warn "Existing Skript drop-in found; leaving it unchanged."
        EFFECTIVE_EXEC="$(systemctl show ydotool.service -p ExecStart --value)"
        if [[ "$EFFECTIVE_EXEC" =~ -p[[:space:]]([^[:space:]\;\}]+) ]]; then
            SOCKET_PATH="${BASH_REMATCH[1]}"
        else
            fail "Cannot determine socket path from existing service configuration."
        fi
    fi
fi

sudo systemctl daemon-reload
sudo systemctl enable --now ydotool.service
sudo systemctl restart ydotool.service

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

if [[ -n "${1:-}" ]]; then
    ARCHIVE="$(realpath "$1")"
    [[ -f "$ARCHIVE" ]] || fail "Archive not found: $ARCHIVE"
else
    ARCHIVE="${TMP_DIR}/skript-linux-x86_64.tar.gz"
    log "Downloading release..."
    curl -fL "$ARCHIVE_URL" -o "$ARCHIVE"
fi

log "Extracting release..."
tar -xzf "$ARCHIVE" -C "$TMP_DIR"
PACKAGE_DIR="${TMP_DIR}/skript-linux-x86_64"

[[ -x "${PACKAGE_DIR}/bin/skript" ]] || fail "Release binary missing."
[[ -f "${PACKAGE_DIR}/worker/main.py" ]] || fail "Worker missing."
[[ -f "${PACKAGE_DIR}/models/hinglish/ct2/int8/model.bin" ]] || fail "ASR model missing."
[[ -f "${PACKAGE_DIR}/gnome-extension/${APP_ID}/extension.js" ]] || fail "GNOME extension missing."

log "Installing application..."
mkdir -p "$INSTALL_DIR" "$BIN_DIR" "$EXTENSION_DIR"

cp -a "${PACKAGE_DIR}/bin" "$INSTALL_DIR/"
cp -a "${PACKAGE_DIR}/worker" "$INSTALL_DIR/"
rm -rf "$INSTALL_DIR/models"
cp -a "${PACKAGE_DIR}/models" "$INSTALL_DIR/"
cp -a "${PACKAGE_DIR}/gnome-extension/${APP_ID}/." "$EXTENSION_DIR/"
chmod +x "$INSTALL_DIR/bin/skript"

log "Preparing Python environment..."
if [[ ! -x "${INSTALL_DIR}/venv/bin/python" ]]; then
    python3 -m venv "${INSTALL_DIR}/venv"
fi

"${INSTALL_DIR}/venv/bin/python" -m pip install --upgrade pip
"${INSTALL_DIR}/venv/bin/python" -m pip install "faster-whisper==1.2.1"

log "Creating launcher..."
cat > "${BIN_DIR}/skript" <<LAUNCHER
#!/usr/bin/env bash
export SKRIPT_DATA_DIR="\${HOME}/.local/share/skript"
export YDOTOOL_SOCKET="${YDOTOOL_SOCKET:-${SOCKET_PATH}}"
exec "\${SKRIPT_DATA_DIR}/bin/skript" "\$@"
LAUNCHER
chmod +x "${BIN_DIR}/skript"

log "Enabling GNOME extension..."
if command -v gnome-extensions >/dev/null 2>&1; then
    gnome-extensions enable "$APP_ID" ||
        warn "Extension installed; enabling may require logout/login."
else
    warn "gnome-extensions unavailable."
fi

if [[ ":${PATH}:" != *":${BIN_DIR}:"* ]]; then
    warn "${BIN_DIR} is not in PATH. Add:"
    printf 'export PATH="$HOME/.local/bin:$PATH"\n'
fi

log "Installation complete."
log "Socket: ${SOCKET_PATH}"
log "Launch with: ${BIN_DIR}/skript"
