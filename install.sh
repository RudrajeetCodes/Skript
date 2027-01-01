#!/usr/bin/env bash
set -Eeuo pipefail

case "$(uname -s)" in
    MINGW*|MSYS*|CYGWIN*)
        echo "Windows detected. Please run the PowerShell installer instead:"
        echo "  irm https://raw.githubusercontent.com/RudrajeetCodes/Skript/main/install.ps1 | iex"
        exit 1
        ;;
esac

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
ICON_BASE="${HOME}/.local/share/icons/hicolor"
ICON_DIR="${ICON_BASE}/256x256/apps"
ICON_DIR_128="${ICON_BASE}/128x128/apps"
ICON_DIR_64="${ICON_BASE}/64x64/apps"
ICON_FILE="${ICON_DIR}/${APP_ID}.png"
ICON_FILE_128="${ICON_DIR_128}/${APP_ID}.png"
ICON_FILE_64="${ICON_DIR_64}/${APP_ID}.png"
EXT="${HOME}/.local/share/gnome-shell/extensions/${APP}"
URL="https://github.com/RudrajeetCodes/Skript/releases/latest/download/${PKG}.tar.gz"
RELEASE_BASE="https://github.com/RudrajeetCodes/Skript/releases/latest/download"
FORMATTER_ASSET="skript-format-model.gguf"
FORMATTER_FILENAME="vesper-quill-0.8b-Q4_K_M.gguf"
FORMATTER_PREVIOUS_FILENAME="qwen2.5-1.5b-instruct-q4_k_m.gguf"
FORMATTER_SIZE=534702880
LLAMA_VERSION="0.3.38"
LLAMA_WHEEL_NAME="llama_cpp_python-${LLAMA_VERSION}-py3-none-manylinux2014_x86_64.manylinux_2_17_x86_64.whl"
LLAMA_WHEEL_URL="https://github.com/abetlen/llama-cpp-python/releases/download/v${LLAMA_VERSION}/${LLAMA_WHEEL_NAME}"
LLAMA_WHEEL_SHA256="9a27213ff2b65614f3a25d87cf1721829588ed475650e84ded16a8dedb033426"

TMP="$(mktemp -d)"
SNAP=""
ACTIVE=0
CREATED_DROPIN=0
MANIFEST_EXISTED=0
EXT_WAS_ENABLED=0
SOCKET=""

log() { echo "[Skript] $*"; }
die() { echo "[Error] $*" >&2; exit 1; }
warn() { echo "[Warning] $*" >&2; }
key() { printf '%s' "$1" | sha256sum | cut -d' ' -f1; }

is_complete_zip() {
    python3 - "$1" <<'PY'
import sys
import zipfile

with zipfile.ZipFile(sys.argv[1]) as archive:
    if archive.testzip() is not None:
        raise SystemExit(1)
    if not archive.namelist():
        raise SystemExit(1)
PY
}

download_verified_wheel() {
    local url="$1" expected="$2" dest="$3"
    local part="${dest}.part"
    mkdir -p "$(dirname "$dest")"
    rm -f "$dest" "$part"

    local attempt
    for attempt in 1 2 3 4 5; do
        # Resume partial transfers; GitHub occasionally returns empty or
        # truncated responses for release assets. Never install unverified bytes.
        if curl -fLsS \
            --retry 5 --retry-all-errors --retry-delay 2 \
            --connect-timeout 20 --max-time 600 \
            --speed-time 120 --speed-limit 1000 \
            -C - "$url" -o "$part"; then
            if [[ ! -s "$part" ]]; then
                warn "Wheel download was empty (attempt ${attempt}); retrying."
                rm -f "$part"
            elif is_complete_zip "$part" &&
                 [[ "$(sha256sum "$part" | awk '{print $1}')" == "$expected" ]]; then
                mv "$part" "$dest"
                return 0
            else
                # Discard corrupt or mismatched bytes before retrying.
                warn "Wheel failed integrity verification (attempt ${attempt}); retrying."
                rm -f "$part"
            fi
        else
            warn "Wheel download failed (attempt ${attempt}); retrying."
            [[ -s "$part" ]] || rm -f "$part"
        fi
        sleep $((attempt * 2))
    done
    rm -f "$part"
    return 1
}

MODELS=(config.json model.bin tokenizer.json vocabulary.json preprocessor_config.json)

restore() {
    local target="$1" backup="$2"
    rm -rf -- "$target"
    if [[ -e "$backup" || -L "$backup" ]]; then
        mkdir -p "$(dirname "$target")"
        mv "$backup" "$target"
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

    if [[ "$EXT_WAS_ENABLED" == 1 ]] &&
       command -v gnome-extensions >/dev/null 2>&1; then
        gnome-extensions enable "$APP" >/dev/null 2>&1 || true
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

[[ $# -le 1 ]] || die "Usage: $0 [local-release-archive]"
[[ $EUID -ne 0 ]] || die "Do not run as root."
[[ -f /etc/fedora-release ]] || die "Fedora only."
[[ "$(uname -m)" == x86_64 ]] || die "x86_64 only."
[[ "${XDG_SESSION_TYPE:-}" == wayland ]] || die "Wayland required."
[[ "${XDG_CURRENT_DESKTOP:-}" == *GNOME* ]] || die "GNOME required."

for cmd in curl tar python3 sudo dnf systemctl sha256sum cut cmp grep awk stat install chmod mktemp realpath dirname tee id gnome-shell; do
    command -v "$cmd" >/dev/null || die "Missing command: $cmd"
done

GNOME_VERSION="$(gnome-shell --version 2>/dev/null || true)"
[[ "$GNOME_VERSION" == "GNOME Shell 50"* ]] ||
    die "GNOME Shell 50 is required (found: ${GNOME_VERSION:-unknown})."

ARCHIVE="${TMP}/${PKG}.tar.gz"
CHECKSUM="${ARCHIVE}.sha256"

if [[ -n "${1:-}" ]]; then
    SOURCE="$(realpath "$1")"
    [[ -f "$SOURCE" && -f "${SOURCE}.sha256" ]] ||
        die "Archive and matching .sha256 file required."
    cp "$SOURCE" "$ARCHIVE"
    cp "${SOURCE}.sha256" "$CHECKSUM"
    RELEASE_BASE="$(dirname "$SOURCE")"
    [[ -s "${RELEASE_BASE}/${FORMATTER_ASSET}" && -s "${RELEASE_BASE}/${FORMATTER_ASSET}.sha256" ]] ||
        die "Local archive install requires the matching formatter model and .sha256 beside the archive."
else
    log "Downloading release..."
    # Resolve latest exactly once, then fetch every asset from that immutable
    # release URL so a publication during install cannot mix versions.
    ARCHIVE_URL="$(curl -sS -o /dev/null -w '%{redirect_url}' "$URL")"
    [[ "$ARCHIVE_URL" =~ ^https://github\.com/RudrajeetCodes/Skript/releases/download/[^/]+/${PKG}\.tar\.gz$ ]] ||
        die "Could not resolve the latest release archive URL."
    RELEASE_BASE="${ARCHIVE_URL%/*}"
    curl -fLsS --retry 5 --retry-all-errors --retry-delay 2 \
        --connect-timeout 20 --speed-time 120 --speed-limit 1000 \
        "$ARCHIVE_URL" -o "$ARCHIVE"
    curl -fLsS --retry 5 --retry-all-errors --retry-delay 2 \
        --connect-timeout 20 "${ARCHIVE_URL}.sha256" -o "$CHECKSUM"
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
[[ -s "${PACKAGE}/assets/icon.png" ]] || die "Application icon missing."
[[ -s "${PACKAGE}/assets/icons/hicolor/64x64/apps/skript.png" ]] ||
    die "64x64 application icon missing."
[[ -s "${PACKAGE}/assets/icons/hicolor/128x128/apps/skript.png" ]] ||
    die "128x128 application icon missing."
[[ -s "${PACKAGE}/assets/icons/hicolor/256x256/apps/skript.png" ]] ||
    die "256x256 application icon missing."
[[ -f "${PACKAGE}/worker/text_formatter.py" ]] || die "Text formatter missing."
[[ -f "${PACKAGE}/worker/requirements.txt" ]] || die "Python requirements missing."
[[ -f "${PACKAGE}/worker/requirements-gpu.txt" ]] || die "Optional GPU requirements missing."
[[ -s "${PACKAGE}/models/formatter/LICENSE" ]] || die "Text formatter Apache-2.0 license text missing."
[[ -f "${PACKAGE}/gnome-extension/${APP}/extension.js" ]] ||
    die "GNOME extension missing."
[[ -f "${PACKAGE}/gnome-extension/${APP}/metadata.json" ]] ||
    die "GNOME extension metadata missing."
python3 - "$APP" "${PACKAGE}/gnome-extension/${APP}/metadata.json" <<'PY' ||
import json
import sys

with open(sys.argv[2], encoding="utf-8") as handle:
    metadata = json.load(handle)
if metadata.get("uuid") != sys.argv[1]:
    raise SystemExit(1)
if "50" not in metadata.get("shell-version", []):
    raise SystemExit(1)
PY
    die "GNOME extension metadata is invalid or incompatible with GNOME Shell 50."

MODEL="${PACKAGE}/models/hinglish/ct2/int8"
for f in "${MODELS[@]}"; do
    [[ -s "${MODEL}/${f}" ]] || die "Model file missing: $f"
done

FORMATTER_STAGE="${TMP}/${FORMATTER_ASSET}"
FORMATTER_CHECKSUM="${TMP}/${FORMATTER_ASSET}.sha256"
if [[ -n "${SOURCE:-}" ]]; then
    cp "${RELEASE_BASE}/${FORMATTER_ASSET}.sha256" "$FORMATTER_CHECKSUM"
else
    curl -fLsS --retry 3 "${RELEASE_BASE}/${FORMATTER_ASSET}.sha256" -o "$FORMATTER_CHECKSUM"
fi
FORMATTER_TARGET="${ROOT}/models/formatter/${FORMATTER_FILENAME}"
FORMATTER_EXPECTED_SHA="$(awk 'NR == 1 { print $1 }' "$FORMATTER_CHECKSUM")"
[[ "$FORMATTER_EXPECTED_SHA" =~ ^[[:xdigit:]]{64}$ ]] ||
    die "Text formatter checksum file is invalid."
FORMATTER_REUSE=0
if [[ -s "$FORMATTER_TARGET" ]] &&
   [[ "$(sha256sum "$FORMATTER_TARGET" | awk '{print $1}')" == "$FORMATTER_EXPECTED_SHA" ]]; then
    FORMATTER_STAGE="$FORMATTER_TARGET"
    FORMATTER_REUSE=1
    log "Reusing verified local text formatter model."
else
    if [[ -n "${SOURCE:-}" ]]; then
        cp "${RELEASE_BASE}/${FORMATTER_ASSET}" "$FORMATTER_STAGE"
    else
        log "Downloading the offline text formatter model (about 510 MB)..."
        curl -fLsS --retry 5 --retry-all-errors --speed-time 60 --speed-limit 100000 \
            -C - "${RELEASE_BASE}/${FORMATTER_ASSET}" -o "$FORMATTER_STAGE"
    fi
    (cd "$TMP" && sha256sum -c "${FORMATTER_ASSET}.sha256") ||
        die "Text formatter model checksum verification failed."
    [[ "$(stat -c %s "$FORMATTER_STAGE")" -eq "$FORMATTER_SIZE" ]] ||
        die "Downloaded text formatter model has unexpected size."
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
for cmd in ydotool ydotoold wl-copy wl-paste python3; do
    command -v "$cmd" >/dev/null ||
        die "Required command missing after dependency install: $cmd. Check Fedora repositories and retry."
done
python3 -m pip --version >/dev/null 2>&1 ||
    die "Python pip is unavailable after dependency install. Check Fedora repositories and retry."

REUSE_VENV=0
if [[ -x "${ROOT}/venv/bin/python" ]] &&
   "${ROOT}/venv/bin/python" -c \
   "import faster_whisper; assert faster_whisper.__version__ == '1.2.1'; from faster_whisper import WhisperModel; import llama_cpp; assert llama_cpp.__version__ == '0.3.38'" \
   >/dev/null 2>&1; then
    REUSE_VENV=1
    log "Reusing existing Python environment."
else
    log "Preparing Python environment..."
    REQ_FILE="${PACKAGE}/worker/requirements.txt"
    [[ -f "$REQ_FILE" ]] || die "Python requirements missing."
    grep -Eq "^llama-cpp-python==${LLAMA_VERSION//./\\.}([[:space:]]|$)" "$REQ_FILE" ||
        die "Python requirements do not pin llama-cpp-python==${LLAMA_VERSION}."

    WHEEL_STAGE="${TMP}/wheels"
    WHEEL_PATH="${WHEEL_STAGE}/${LLAMA_WHEEL_NAME}"
    log "Downloading the pinned llama-cpp-python CPU wheel..."
    download_verified_wheel "$LLAMA_WHEEL_URL" "$LLAMA_WHEEL_SHA256" "$WHEEL_PATH" ||
        die "Could not download and verify the pinned llama-cpp-python wheel."

    python3 -m venv "${TMP}/venv"
    "${TMP}/venv/bin/python" -m pip install --disable-pip-version-check \
        --only-binary=llama-cpp-python \
        -r "$REQ_FILE" "$WHEEL_PATH"
    "${TMP}/venv/bin/python" -c \
        "import faster_whisper, llama_cpp; assert faster_whisper.__version__ == '1.2.1'; assert llama_cpp.__version__ == '0.3.38'; from faster_whisper import WhisperModel" ||
        die "Python environment validation failed."
fi

OVERRIDE="/etc/systemd/system/ydotool.service.d/override.conf"
DROPIN="/etc/systemd/system/ydotool.service.d/skript.conf"
USER_ID="$(id -u)"
GROUP_ID="$(id -g)"
HAS_EXISTING_YDOTOOL_CONFIG=0

if sudo test -f "$OVERRIDE" || sudo test -f "$DROPIN" ||
   sudo test -f /etc/systemd/system/ydotool.service ||
   sudo test -f /usr/local/lib/systemd/system/ydotool.service; then
    HAS_EXISTING_YDOTOOL_CONFIG=1
    EXEC="$(systemctl show ydotool.service -p ExecStart --value)"
    if [[ "$EXEC" =~ (^|[[:space:]])-p[[:space:]]*([^[:space:]\;\}]+) ]]; then
        SOCKET="${BASH_REMATCH[2]}"
    elif [[ "$EXEC" =~ --socket[=[:space:]]+([^[:space:]\;\}]+) ]]; then
        SOCKET="${BASH_REMATCH[1]}"
    else
        die "Cannot determine existing ydotool socket."
    fi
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
    "${ROOT}/worker/text_formatter.py"
    "${ROOT}/worker/requirements-gpu.txt"
    "${ROOT}/models/formatter/LICENSE"
    "${ROOT}/LICENSE"
    "${ROOT}/MODEL-LICENSE.md"
    "${BIN}/skript"
    "${DESKTOP}/skript.desktop"
    "${DESKTOP}/${APP_ID}.desktop"
    "${ICON_FILE}"
    "${ICON_FILE_128}"
    "${ICON_FILE_64}"
    "$EXT"
)
for f in "${MODELS[@]}"; do
    TARGETS+=("${ROOT}/models/hinglish/ct2/int8/${f}")
done
[[ "$FORMATTER_REUSE" == 1 ]] || TARGETS+=("${FORMATTER_TARGET}")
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
        if [[ "$target" == "$FORMATTER_TARGET" ]]; then
            # The formatter is a large single file. Move it into the rollback
            # snapshot so an upgrade needs only one old-model copy.
            mv "$target" "${SNAP}/${hash}"
        else
            cp -a "$target" "${SNAP}/${hash}"
        fi
    else
        touch "${SNAP}/${hash}.absent"
    fi
    printf '%s|%s\n' "$target" "$hash" >> "${SNAP}/targets"
done

log "Installing application..."
mkdir -p "${ROOT}/bin" "${ROOT}/worker" "${ROOT}/models/hinglish/ct2/int8" "${ROOT}/models/formatter" \
    "${ICON_DIR}" "${ICON_DIR_128}" "${ICON_DIR_64}"

install -m 755 "${PACKAGE}/bin/skript" "${ROOT}/bin/skript"
install -m 644 "${PACKAGE}/worker/main.py" "${ROOT}/worker/main.py"
install -m 644 "${PACKAGE}/worker/text_formatter.py" "${ROOT}/worker/text_formatter.py"
install -m 644 "${PACKAGE}/worker/requirements-gpu.txt" "${ROOT}/worker/requirements-gpu.txt"
install -m 644 "${PACKAGE}/models/formatter/LICENSE" "${ROOT}/models/formatter/LICENSE"
install -m 644 "${PACKAGE}/LICENSE" "${ROOT}/LICENSE"
install -m 644 "${PACKAGE}/MODEL-LICENSE.md" "${ROOT}/MODEL-LICENSE.md"
install -m 644 "${PACKAGE}/assets/icons/hicolor/256x256/apps/skript.png" "${ICON_FILE}"
install -m 644 "${PACKAGE}/assets/icons/hicolor/128x128/apps/skript.png" "${ICON_FILE_128}"
install -m 644 "${PACKAGE}/assets/icons/hicolor/64x64/apps/skript.png" "${ICON_FILE_64}"

if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t "${HOME}/.local/share/icons/hicolor" >/dev/null 2>&1 || true
fi

for f in "${MODELS[@]}"; do
    target="${ROOT}/models/hinglish/ct2/int8/${f}"
    if [[ -s "$target" ]] && cmp -s "${MODEL}/${f}" "$target"; then
        log "Reusing model file: $f"
    else
        install -m 644 "${MODEL}/${f}" "$target"
    fi
done

if [[ "$FORMATTER_REUSE" == 1 ]]; then
    log "Reusing installed local text formatter model."
else
    install -m 644 "$FORMATTER_STAGE" "$FORMATTER_TARGET"
fi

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
Exec="${BIN}/skript"
Icon=${APP_ID}
Terminal=false
Type=Application
Categories=Utility;Accessibility;
StartupNotify=false
DESKTOP_ENTRY
chmod 644 "$DESKTOP_FILE"
# Remove the obsolete entry; its original state is recorded in the manifest.
rm -f "${DESKTOP}/skript.desktop"
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$DESKTOP" >/dev/null 2>&1 || true
fi

EXT_STAGE="${TMP}/extension"
mkdir -p "$EXT_STAGE" "$(dirname "$EXT")"
cp -a "${PACKAGE}/gnome-extension/${APP}/." "$EXT_STAGE/"
if command -v gnome-extensions >/dev/null 2>&1; then
    if command -v gsettings >/dev/null 2>&1; then
        ENABLED_LIST="$(gsettings get org.gnome.shell enabled-extensions 2>/dev/null || true)"
        if [[ "$ENABLED_LIST" == *"'${APP}'"* ]]; then
            EXT_WAS_ENABLED=1
        fi
    fi
    gnome-extensions disable "$APP" >/dev/null 2>&1 || true
fi
rm -rf "$EXT"
mv "$EXT_STAGE" "$EXT"

"${ROOT}/venv/bin/python" -c "import faster_whisper, llama_cpp; assert faster_whisper.__version__ == '1.2.1'; assert llama_cpp.__version__ == '0.3.38'; from faster_whisper import WhisperModel" ||
    die "Installed Python environment failed validation."

[[ -x "${ROOT}/bin/skript" ]] || die "Installed binary validation failed."
[[ -x "${BIN}/skript" ]] || die "Installed launcher validation failed."
[[ -f "$DESKTOP_FILE" ]] || die "Installed desktop entry validation failed."
[[ -s "$ICON_FILE" && -s "$ICON_FILE_128" && -s "$ICON_FILE_64" ]] ||
    die "Installed icon validation failed."
[[ -f "$EXT/extension.js" && -f "$EXT/metadata.json" ]] ||
    die "Installed GNOME extension validation failed."

if [[ "$HAS_EXISTING_YDOTOOL_CONFIG" == 0 ]]; then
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

for _ in {1..20}; do
    if [[ -S "$SOCKET" ]]; then
        break
    fi
    sleep 0.25
done
[[ -S "$SOCKET" ]] || die "ydotool daemon did not create socket: $SOCKET"

if command -v gnome-extensions >/dev/null 2>&1; then
    ENABLED=0

    for _ in {1..5}; do
        if gnome-extensions enable "$APP"; then
            ENABLED_LIST="$(gsettings get org.gnome.shell enabled-extensions 2>/dev/null || true)"
            if [[ "$ENABLED_LIST" == *"'${APP}'"* ]]; then
                ENABLED=1
                break
            fi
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
rm -f "${ROOT}/models/formatter/${FORMATTER_PREVIOUS_FILENAME}" \
    "${ROOT}/models/formatter/${FORMATTER_ASSET}"
log "Installation successful."
log "Launch with: ${BIN}/skript"
case ":${PATH}:" in
    *":${BIN}:"*) ;;
    *) log "${BIN} is not on PATH; run '${BIN}/skript' or add 'export PATH=\"\$HOME/.local/bin:\$PATH\"' to your shell startup file." ;;
esac
