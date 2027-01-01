#!/usr/bin/env bash
set -Eeuo pipefail

ROOT="${HOME}/.local/share/skript"
STATE="${HOME}/.local/state/skript"
ORIGINAL="${STATE}/original"
MANIFEST="${STATE}/manifest"
BIN="${HOME}/.local/bin"
DESKTOP="${HOME}/.local/share/applications"
APP="skript-overlay@local"

[[ $EUID -ne 0 ]] || {
    echo "Do not run as root." >&2
    exit 1
}

[[ -f "$MANIFEST" ]] || {
    echo "Skript manifest not found. Nothing removed."
    exit 1
}

key() {
    printf '%s' "$1" | sha256sum | cut -d' ' -f1
}

# Only permit paths that the Skript installer is expected to manage.
allowed_target() {
    case "$1" in
        "${ROOT}/bin/skript" | \
        "${ROOT}/worker/main.py" | \
        "${ROOT}/worker/text_formatter.py" | \
        "${ROOT}/worker/requirements-gpu.txt" | \
        "${ROOT}/LICENSE" | \
        "${ROOT}/MODEL-LICENSE.md" | \
        "${ROOT}/venv" | \
        "${BIN}/skript" | \
        "${DESKTOP}/skript.desktop" | \
        "${DESKTOP}/io.github.rudrajeetcodes.skript.desktop" | \
        "${HOME}/.local/share/icons/hicolor/64x64/apps/io.github.rudrajeetcodes.skript.png" | \
        "${HOME}/.local/share/icons/hicolor/128x128/apps/io.github.rudrajeetcodes.skript.png" | \
        "${HOME}/.local/share/icons/hicolor/256x256/apps/io.github.rudrajeetcodes.skript.png" | \
        "${HOME}/.local/share/gnome-shell/extensions/${APP}" )
            return 0
            ;;
        "${ROOT}/models/hinglish/ct2/int8/config.json" | \
        "${ROOT}/models/hinglish/ct2/int8/model.bin" | \
        "${ROOT}/models/hinglish/ct2/int8/tokenizer.json" | \
        "${ROOT}/models/hinglish/ct2/int8/vocabulary.json" | \
        "${ROOT}/models/hinglish/ct2/int8/preprocessor_config.json" )
            return 0
            ;;
        "${ROOT}/models/formatter/vesper-quill-0.8b-Q4_K_M.gguf" | \
        "${ROOT}/models/formatter/qwen2.5-1.5b-instruct-q4_k_m.gguf" )
            return 0
            ;;
        "${ROOT}/models/formatter/LICENSE" )
            return 0
            ;;
        *)
            return 1
            ;;
    esac
}

# Validate every manifest entry before making any changes.
while IFS='|' read -r target hash extra; do
    [[ -n "$target" && -n "$hash" && -z "${extra:-}" ]] || {
        echo "Invalid manifest entry. Aborting." >&2
        exit 1
    }

    allowed_target "$target" || {
        echo "Unsafe manifest path: $target" >&2
        exit 1
    }

    [[ "$hash" =~ ^[a-f0-9]{64}$ ]] || {
        echo "Invalid backup key for: $target" >&2
        exit 1
    }

    [[ "$(key "$target")" == "$hash" ]] || {
        echo "Manifest hash mismatch for: $target" >&2
        exit 1
    }

    backup="${ORIGINAL}/${hash}"

    if [[ ! -e "$backup" && ! -L "$backup" &&
          ! -f "${backup}.absent" ]]; then
        echo "Missing original backup for: $target" >&2
        exit 1
    fi
done < "$MANIFEST"

read -r -p "Uninstall Skript and restore original files? [y/N] " answer
[[ "$answer" =~ ^[Yy]$ ]] || exit 0

if command -v gnome-extensions >/dev/null 2>&1; then
    gnome-extensions disable "$APP" 2>/dev/null || true
fi

while IFS='|' read -r target hash; do
    backup="${ORIGINAL}/${hash}"

    rm -rf -- "$target"

    if [[ -f "${backup}.absent" ]]; then
        continue
    fi

    mkdir -p "$(dirname "$target")"
    cp -a "$backup" "$target"
done < "$MANIFEST"

if [[ -f "${STATE}/created-ydotool-dropin" ]]; then
    DROPIN="/etc/systemd/system/ydotool.service.d/skript.conf"
    if sudo test -f "$DROPIN"; then
        sudo rm -f "$DROPIN"
        sudo systemctl daemon-reload
    fi
fi

rmdir "${ROOT}/bin" 2>/dev/null || true
rmdir "${ROOT}/worker" 2>/dev/null || true
rmdir "${ROOT}/models/hinglish/ct2/int8" 2>/dev/null || true
rmdir "${ROOT}/models/formatter" 2>/dev/null || true
rmdir "${ROOT}/models/hinglish/ct2" 2>/dev/null || true
rmdir "${ROOT}/models/hinglish" 2>/dev/null || true
rmdir "${ROOT}/models" 2>/dev/null || true
rmdir "${ROOT}" 2>/dev/null || true
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$DESKTOP" >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t "${HOME}/.local/share/icons/hicolor" >/dev/null 2>&1 || true
fi
for size in 64x64 128x128 256x256; do
    rmdir "${HOME}/.local/share/icons/hicolor/${size}/apps" 2>/dev/null || true
    rmdir "${HOME}/.local/share/icons/hicolor/${size}" 2>/dev/null || true
done
rmdir "${HOME}/.local/share/icons/hicolor" 2>/dev/null || true

rm -rf -- "$STATE"

echo "Skript uninstalled. Original files restored; unrelated user data and ydotool package preserved."
