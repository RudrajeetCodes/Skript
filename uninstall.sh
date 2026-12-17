#!/usr/bin/env bash
set -Eeuo pipefail

ROOT="${HOME}/.local/share/skript"
STATE="${HOME}/.local/state/skript"
ORIGINAL="${STATE}/original"
MANIFEST="${STATE}/manifest"

[[ $EUID -ne 0 ]] || {
    echo "Do not run as root." >&2
    exit 1
}
[[ -f "$MANIFEST" ]] || {
    echo "Skript manifest not found. Nothing removed."
    exit 1
}

read -r -p "Uninstall Skript and restore original files? [y/N] " answer
[[ "$answer" =~ ^[Yy]$ ]] || exit 0

if command -v gnome-extensions >/dev/null 2>&1; then
    gnome-extensions disable skript-overlay@local 2>/dev/null || true
fi

while IFS='|' read -r target hash; do
    [[ -n "$target" && -n "$hash" ]] || continue
    backup="${ORIGINAL}/${hash}"

    rm -rf -- "$target"

    if [[ -e "${backup}.absent" ]]; then
        continue
    fi

    if [[ -e "$backup" || -L "$backup" ]]; then
        mkdir -p "$(dirname "$target")"
        cp -a "$backup" "$target"
    else
        echo "Warning: missing original backup for $target" >&2
    fi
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
rmdir "${ROOT}/models/hinglish/ct2" 2>/dev/null || true
rmdir "${ROOT}/models/hinglish" 2>/dev/null || true
rmdir "${ROOT}/models" 2>/dev/null || true

rm -rf "$STATE"
echo "Skript uninstalled. Unrelated user data and ydotool package preserved."
EOF
chmod +x uninstall.sh

