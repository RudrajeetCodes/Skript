#!/usr/bin/env bash
set -Eeuo pipefail

APP="skript-overlay@local"
APP_ID="io.github.rudrajeetcodes.skript"
PKG="skript-linux-x86_64"
ROOT="${HOME}/.local/share/skript"
STATE="${HOME}/.local/state/skript"
ORIGINAL="${STATE}/original"
MANIFEST="${STATE}/manifest"
BIN="${HOME}/.local/bin"
DESKTOP="${HOME}/.local/share/applications"
DESKTOP_FILE="${DESKTOP}/${APP_ID}.desktop"
EXT="${HOME}/.local/share/gnome-shell/extensions/${APP}"
URL="https://github.com/RudrajeetCodes/Skript/releases/latest/download/${PKG}.tar.gz"

TMP="$(mktemp -d)"
SNAP=""
ACTIVE=0
CREATED_DROPIN=0
MANIFEST_EXISTED=0
SOCKET=""

log() { echo "[Skript] $*"; }
die() { echo "[Error] $*" >&2; exit 1; }
warn() { echo "[Warning] $*" >&2; }
key() { printf '%s' "$1" | sha256sum | cut -d' ' -f1; }

MODELS=(config.json model.bin tokenizer.json vocabulary.json preprocessor_config.json)

restore() {
    local target="$1" backup="$2"
    rm -rf -- "$target"
    if [[ -e "$backup" || -L "$backup" ]]; then
        mkdir -p "$(dirname "$target")"
        cp -a "$backup" "$target"
    fi
}

rollback() {
    [[ "$ACTIVE" == 1 ]] || return 0
    log "Installation failed; restoring previous files."
    while IFS='|' read -r target hash; do
        [[ -n "$target" ]] || continue
        restore "$target" "${SNAP}/${hash}"
    done < "${SNAP}/targets"

    if [[ "$MANIFEST_EXISTED" == 1 ]]; then
        cp -a "${SNAP}/manifest.before" "$MANIFEST"
    else
        rm -f "$MANIFEST"
    fi

    if [[ "$CREATED_DROPIN" == 1 ]]; then
        sudo rm -f /etc/systemd/system/ydotool.service.d/skript.conf
        sudo systemctl daemon-reload || true
        rm -f "${STATE}/created-ydotool-dropin"
    fi
}

cleanup() {
    local status=$?
    [[ "$status" -eq 0 ]] || rollback
    [[ -n "$SNAP" && -d "$SNAP" ]] && rm -rf "$SNAP"
    rm -rf "$TMP"
    exit "$status"
}
trap cleanup EXIT

[[ $EUID -ne 0 ]] || die "Do not run as root."
[[ -f /etc/fedora-release ]] || die "Fedora only."
[[ "$(uname -m)" == x86_64 ]] || die "x86_64 only."
[[ "${XDG_SESSION_TYPE:-}" == wayland ]] || die "Wayland required."
[[ "${XDG_CURRENT_DESKTOP:-}" == *GNOME* ]] || die "GNOME required."

for cmd in curl tar python3 sudo systemctl sha256sum cmp; do
    command -v "$cmd" >/dev/null || die "Missing command: $cmd"
done

ARCHIVE="${TMP}/${PKG}.tar.gz"
CHECKSUM="${ARCHIVE}.sha256"

if [[ -n "${1:-}" ]]; then
    SOURCE="$(realpath "$1")"
    [[ -f "$SOURCE" && -f "${SOURCE}.sha256" ]] ||
        die "Archive and matching .sha256 file required."
    cp "$SOURCE" "$ARCHIVE"
    cp "${SOURCE}.sha256" "$CHECKSUM"
else
    log "Downloading release..."
    curl -fLsS --retry 3 "$URL" -o "$ARCHIVE"
    curl -fLsS --retry 3 "${URL}.sha256" -o "$CHECKSUM"
fi

(cd "$TMP" && sha256sum -c "${PKG}.tar.gz.sha256") ||
    die "Checksum verification failed."

mkdir "${TMP}/extract"
tar -xzf "$ARCHIVE" -C "${TMP}/extract"
PACKAGE="${TMP}/extract/${PKG}"

[[ -x "${PACKAGE}/bin/skript" ]] || die "Binary missing."
[[ -f "${PACKAGE}/worker/main.py" ]] || die "Worker missing."
[[ -f "${PACKAGE}/LICENSE" ]] || die "LICENSE missing."
[[ -f "${PACKAGE}/MODEL-LICENSE.md" ]] || die "Model license missing."
[[ -f "${PACKAGE}/gnome-extension/${APP}/extension.js" ]] ||
    die "GNOME extension missing."

MODEL="${PACKAGE}/models/hinglish/ct2/int8"
for f in "${MODELS[@]}"; do
    [[ -s "${MODEL}/${f}" ]] || die "Model file missing: $f"
done

REUSE_VENV=0
if [[ -x "${ROOT}/venv/bin/python" ]] &&
   "${ROOT}/venv/bin/python" -c \
   "import faster_whisper; assert faster_whisper.__version__ == '1.2.1'; from faster_whisper import WhisperModel" \
   >/dev/null 2>&1; then
    REUSE_VENV=1
    log "Reusing existing Python environment."
else
    log "Preparing Python environment..."
    python3 -m venv "${TMP}/venv"
    "${TMP}/venv/bin/python" -m pip install --disable-pip-version-check \
        "faster-whisper==1.2.1"
    "${TMP}/venv/bin/python" -c \
        "from faster_whisper import WhisperModel" ||
        die "Python environment validation failed."
fi

log "Installing system dependencies..."
# Some Fedora installs have third-party repos that are unavailable or stale.
# Refresh enabled repositories first and fail only if core dependencies cannot
# be installed; a broken optional repo must not block Skript setup.
if ! sudo dnf makecache --refresh; then
    warn "Repository refresh reported errors; continuing with available metadata."
fi
if ! sudo dnf install -y --skip-unavailable ydotool wl-clipboard python3 python3-pip; then
    die "Could not install required packages. Check Fedora repositories and retry."
fi

OVERRIDE="/etc/systemd/system/ydotool.service.d/override.conf"
DROPIN="/etc/systemd/system/ydotool.service.d/skript.conf"
USER_ID="$(id -u)"
GROUP_ID="$(id -g)"

if sudo test -f "$OVERRIDE" || sudo test -f "$DROPIN"; then
    EXEC="$(systemctl show ydotool.service -p ExecStart --value)"
    [[ "$EXEC" =~ -p[[:space:]]([^[:space:]\;\}]+) ]] ||
        die "Cannot determine existing ydotool socket."
    SOCKET="${BASH_REMATCH[1]}"
else
    SOCKET="/run/ydotool/ydotool.sock"
fi

mkdir -p "$STATE" "$ORIGINAL" "$BIN" "$DESKTOP"

if [[ -f "$MANIFEST" ]]; then
    MANIFEST_EXISTED=1
else
    touch "$MANIFEST"
fi

TARGETS=(
    "${ROOT}/bin/skript"
    "${ROOT}/worker/main.py"
    "${ROOT}/LICENSE"
    "${ROOT}/MODEL-LICENSE.md"
    "${BIN}/skript"
    "${DESKTOP}/skript.desktop"
    "${DESKTOP}/${APP_ID}.desktop"
    "$EXT"
)
for f in "${MODELS[@]}"; do
    TARGETS+=("${ROOT}/models/hinglish/ct2/int8/${f}")
done
[[ "$REUSE_VENV" == 1 ]] || TARGETS+=("${ROOT}/venv")

SNAP="$(mktemp -d "${STATE}/transaction.XXXXXX")"
cp -a "$MANIFEST" "${SNAP}/manifest.before"
touch "${SNAP}/targets"
ACTIVE=1

for target in "${TARGETS[@]}"; do
    hash="$(key "$target")"
    backup="${ORIGINAL}/${hash}"

    if ! grep -Fq "${target}|" "$MANIFEST"; then
        if [[ -e "$target" || -L "$target" ]]; then
            cp -a "$target" "$backup"
        else
            touch "${backup}.absent"
        fi
        printf '%s|%s\n' "$target" "$hash" >> "$MANIFEST"
    fi

    if [[ -e "$target" || -L "$target" ]]; then
        cp -a "$target" "${SNAP}/${hash}"
    else
        touch "${SNAP}/${hash}.absent"
    fi
    printf '%s|%s\n' "$target" "$hash" >> "${SNAP}/targets"
done

log "Installing application..."
mkdir -p "${ROOT}/bin" "${ROOT}/worker" "${ROOT}/models/hinglish/ct2/int8"

install -m 755 "${PACKAGE}/bin/skript" "${ROOT}/bin/skript"
install -m 644 "${PACKAGE}/worker/main.py" "${ROOT}/worker/main.py"
install -m 644 "${PACKAGE}/LICENSE" "${ROOT}/LICENSE"
install -m 644 "${PACKAGE}/MODEL-LICENSE.md" "${ROOT}/MODEL-LICENSE.md"

for f in "${MODELS[@]}"; do
    target="${ROOT}/models/hinglish/ct2/int8/${f}"
    if [[ -s "$target" ]] && cmp -s "${MODEL}/${f}" "$target"; then
        log "Reusing model file: $f"
    else
        install -m 644 "${MODEL}/${f}" "$target"
    fi
done

if [[ "$REUSE_VENV" == 0 ]]; then
    rm -rf "${ROOT}/venv"
    mv "${TMP}/venv" "${ROOT}/venv"
fi

cat > "${BIN}/skript" <<LAUNCHER
#!/usr/bin/env bash
export SKRIPT_DATA_DIR="\${HOME}/.local/share/skript"
export YDOTOOL_SOCKET="${SOCKET}"
exec "\${SKRIPT_DATA_DIR}/bin/skript" "\$@"
LAUNCHER
chmod 755 "${BIN}/skript"

cat > "$DESKTOP_FILE" <<DESKTOP_ENTRY
[Desktop Entry]
Name=Skript
Comment=Offline voice-to-text
Exec=${BIN}/skript
Terminal=false
Type=Application
Categories=Utility;Accessibility;
StartupNotify=false
DESKTOP_ENTRY
chmod 644 "$DESKTOP_FILE"
# Remove the obsolete entry; its original state is recorded in the manifest.
rm -f "${DESKTOP}/skript.desktop"

EXT_STAGE="${TMP}/extension"
mkdir -p "$EXT_STAGE" "$(dirname "$EXT")"
cp -a "${PACKAGE}/gnome-extension/${APP}/." "$EXT_STAGE/"
rm -rf "$EXT"
mv "$EXT_STAGE" "$EXT"

"${ROOT}/venv/bin/python" -c "from faster_whisper import WhisperModel" ||
    die "Installed Python environment failed validation."

[[ -x "${ROOT}/bin/skript" ]] || die "Installed binary validation failed."

if ! sudo test -f "$OVERRIDE" && ! sudo test -f "$DROPIN"; then
    sudo mkdir -p "$(dirname "$DROPIN")"
    sudo tee "$DROPIN" >/dev/null <<SERVICE
[Service]
RuntimeDirectory=ydotool
RuntimeDirectoryMode=0755
ExecStart=
ExecStart=/usr/bin/ydotoold -p ${SOCKET} -P 0600 -o ${USER_ID}:${GROUP_ID}
SERVICE
    CREATED_DROPIN=1
    touch "${STATE}/created-ydotool-dropin"
    sudo systemctl daemon-reload
fi

sudo systemctl enable --now ydotool.service
sudo systemctl restart ydotool.service


if command -v gnome-extensions >/dev/null 2>&1; then
    ENABLED=0

    for _ in {1..5}; do
        if gnome-extensions enable "$APP" &&
           gsettings get org.gnome.shell enabled-extensions |
               grep -Fq "'${APP}'"; then
            ENABLED=1
            break
        fi

        sleep 1
    done

    if [[ "$ENABLED" == 1 ]]; then
        log "GNOME overlay successfully enabled."
    else
        warn "Could not enable the GNOME overlay automatically."
        warn "Try: gnome-extensions enable $APP"
        warn "You may need to log out and back in."
    fi
else
    warn "GNOME extensions CLI unavailable."
    warn "Enable $APP manually after installing the GNOME extensions CLI."
fi


ACTIVE=0
log "Installation successful."
log "Launch with: ${BIN}/skript"
case ":${PATH}:" in
    *":${BIN}:"*) ;;
    *) log "${BIN} is not on PATH; run '${BIN}/skript' or add 'export PATH=\"\$HOME/.local/bin:\$PATH\"' to your shell startup file." ;;
esac
