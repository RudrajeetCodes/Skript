#!/usr/bin/env bash
set -Eeuo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PACKAGE_NAME="skript-linux-x86_64"
STAGING_DIR="${ROOT_DIR}/target/release-package"
OUTPUT_DIR="${ROOT_DIR}/dist"
PACKAGE_DIR="${STAGING_DIR}/${PACKAGE_NAME}"

MODEL_DIR="${ROOT_DIR}/models/hinglish/ct2/int8"
MODEL_REPO="MSpider3/whisper-hindi2hinglish-swift-ct2"
MODEL_REVISION="484362f23d657c07c2762ce1c52d7b4a7ab49d25"
MODEL_SOURCE="https://huggingface.co/${MODEL_REPO}/resolve/${MODEL_REVISION}"
MODEL_BIN_SHA256="223a6e80ea056a01a7bf748a44e7a1c11ab79601ce5f84720365aac38565b87f"
MODEL_FILE_SHA256=(
    "config.json:7dcc85f06f98312a1146df7f28959c358c87ab3d01c369eacd4b22f1ec2c43e4"
    "model.bin:223a6e80ea056a01a7bf748a44e7a1c11ab79601ce5f84720365aac38565b87f"
    "preprocessor_config.json:a6a76d28c93edb273669eb9e0b0636a2bddbb1272c3261e47b7ca6dfdbac1b8d"
    "tokenizer.json:7e146198186d5e3b9ce7d9d7f131b69b44569eaed9ad64a5516629a6c6a865c4"
    "vocabulary.json:22f3cb2fc2be1545b9a7db8e993ddd59aeccadfbc7d7b00ca517ca8960864766"
)
EXTENSION_DIR="${ROOT_DIR}/packaging/gnome-extension/skript-overlay@local"
FORMATTER_MODEL_DIR="${ROOT_DIR}/models/formatter"
FORMATTER_MODEL_FILE="vesper-quill-0.8b-Q4_K_M.gguf"
FORMATTER_ASSET="skript-format-model.gguf"
FORMATTER_REPO="rahulsharmavishwakarma/vesper-quill-0.8b-GGUF"
FORMATTER_REVISION="ceb1029725f444419a157bf41e6920cc790df312"
FORMATTER_SOURCE="https://huggingface.co/${FORMATTER_REPO}/resolve/${FORMATTER_REVISION}/${FORMATTER_MODEL_FILE}"
# SHA-256 for this pinned upstream artifact; checked against downloaded bytes.
FORMATTER_SHA256="8dd71716a2991f1577784628043383f149cb3c25f775e0c52bc32f9462d41ff2"
FORMATTER_SIZE=534702880

log() {
    printf '\033[1;32m[Skript Release]\033[0m %s\n' "$*"
}

fail() {
    printf '\033[1;31m[Error]\033[0m %s\n' "$*" >&2
    exit 1
}

required_model_files=(
    config.json
    model.bin
    tokenizer.json
    vocabulary.json
    preprocessor_config.json
)

log "Checking build environment..."

command -v cargo >/dev/null || fail "Cargo is required."
command -v tar >/dev/null || fail "tar is required."
command -v sha256sum >/dev/null || fail "sha256sum is required."
command -v grep >/dev/null || fail "grep is required."
command -v curl >/dev/null || fail "curl is required to fetch the pinned model."
command -v python3 >/dev/null || fail "python3 is required."

[[ "$(uname -m)" == "x86_64" ]] ||
    fail "Only x86_64 builds are supported."

log "Validating project files..."

[[ -f "${ROOT_DIR}/Cargo.lock" ]] ||
    fail "Cargo.lock missing."

[[ -f "${ROOT_DIR}/worker/main.py" ]] ||
    fail "Python worker missing."

[[ -f "${ROOT_DIR}/worker/text_formatter.py" ]] ||
    fail "Text formatter missing."

[[ -f "${ROOT_DIR}/worker/requirements.txt" ]] ||
    fail "Python requirements missing."

[[ -f "${ROOT_DIR}/MODEL-LICENSE.md" ]] ||
    fail "Model license missing."

required_ui_assets=(
    assets/icon.png
    assets/logo.png
    assets/header-art.png
    assets/header-art-dark.png
    assets/sidebar-art.png
    assets/sidebar-art-dark.png
    assets/fonts/PixelifySans.ttf
    assets/icons/hicolor/64x64/apps/skript.png
    assets/icons/hicolor/128x128/apps/skript.png
    assets/icons/hicolor/256x256/apps/skript.png
)
for asset in "${required_ui_assets[@]}"; do
    [[ -s "${ROOT_DIR}/${asset}" ]] ||
        fail "Required UI asset missing: ${asset}"
done

[[ -s "${ROOT_DIR}/licenses/QWEN-APACHE-2.0.txt" ]] ||
    fail "Pinned Apache-2.0 formatter license text missing."

[[ -s "${ROOT_DIR}/LICENSE" ]] ||
    fail "Project LICENSE is empty. Resolve project licensing before release."

[[ -f "${EXTENSION_DIR}/extension.js" ]] ||
    fail "GNOME extension missing."

[[ -f "${EXTENSION_DIR}/metadata.json" ]] ||
    fail "GNOME extension metadata missing."

python3 - "${EXTENSION_DIR}/metadata.json" <<'PY' ||
import json
import sys

with open(sys.argv[1], encoding="utf-8") as handle:
    metadata = json.load(handle)
if metadata.get("uuid") != "skript-overlay@local":
    raise SystemExit(1)
if "50" not in metadata.get("shell-version", []):
    raise SystemExit(1)
PY
    fail "GNOME extension metadata is invalid or incompatible with GNOME Shell 50."

model_complete=1
for file in "${required_model_files[@]}"; do
    [[ -s "${MODEL_DIR}/${file}" ]] || model_complete=0
done

mkdir -p "$FORMATTER_MODEL_DIR"
FORMATTER_LOCAL="${FORMATTER_MODEL_DIR}/${FORMATTER_MODEL_FILE}"
if [[ ! -s "$FORMATTER_LOCAL" ]] ||
   [[ "$(sha256sum "$FORMATTER_LOCAL" | awk '{print $1}')" != "$FORMATTER_SHA256" ]]; then
    log "Fetching pinned Vesper Quill 0.8B Q4_K_M formatter model (about 510 MB)..."
    curl -fL --retry 5 --retry-all-errors --speed-time 60 --speed-limit 100000 \
        -C - "$FORMATTER_SOURCE" -o "${FORMATTER_LOCAL}.download"
    [[ "$(stat -c %s "${FORMATTER_LOCAL}.download")" == "$FORMATTER_SIZE" ]] ||
        fail "Formatter model size does not match the pinned upstream artifact."
    [[ "$(sha256sum "${FORMATTER_LOCAL}.download" | awk '{print $1}')" == "$FORMATTER_SHA256" ]] ||
        fail "Formatter model SHA256 does not match the pinned upstream artifact."
    mv "${FORMATTER_LOCAL}.download" "$FORMATTER_LOCAL"
fi

[[ "$(stat -c %s "$FORMATTER_LOCAL")" == "$FORMATTER_SIZE" ]] ||
    fail "Formatter model is incomplete."
[[ "$(sha256sum "$FORMATTER_LOCAL" | awk '{print $1}')" == "$FORMATTER_SHA256" ]] ||
    fail "Formatter model SHA256 verification failed."

if [[ "$model_complete" == 0 ]]; then
    log "Fetching pinned CTranslate2 INT8 model (${MODEL_REPO}@${MODEL_REVISION})..."
    mkdir -p "$MODEL_DIR"
    for file in "${required_model_files[@]}"; do
        [[ -s "${MODEL_DIR}/${file}" ]] && continue
        curl -fL --retry 3 "${MODEL_SOURCE}/${file}" -o "${MODEL_DIR}/${file}.download"
        [[ -s "${MODEL_DIR}/${file}.download" ]] || fail "Downloaded model file is empty: ${file}"
        mv "${MODEL_DIR}/${file}.download" "${MODEL_DIR}/${file}"
    done
fi

for file in "${required_model_files[@]}"; do
    [[ -s "${MODEL_DIR}/${file}" ]] ||
        fail "Required model file missing or empty: ${MODEL_DIR}/${file}. Provide the pinned CTranslate2 model files."
done
for entry in "${MODEL_FILE_SHA256[@]}"; do
    file="${entry%%:*}"
    expected="${entry#*:}"
    [[ "$(sha256sum "${MODEL_DIR}/${file}" | awk '{print $1}')" == "$expected" ]] ||
        fail "Pinned speech model file checksum verification failed: ${file}"
done
[[ "$(sha256sum "${MODEL_DIR}/model.bin" | awk '{print $1}')" == "$MODEL_BIN_SHA256" ]] ||
    fail "Pinned Whisper model checksum verification failed."

log "Building Rust application..."

cd "$ROOT_DIR"
cargo build --release --locked

[[ -x "${ROOT_DIR}/target/release/skript" ]] ||
    fail "Release binary missing."

log "Preparing release package..."

rm -rf "$STAGING_DIR"

mkdir -p \
    "${PACKAGE_DIR}/bin" \
    "${PACKAGE_DIR}/worker" \
    "${PACKAGE_DIR}/models/hinglish/ct2/int8" \
    "${PACKAGE_DIR}/models/formatter" \
    "${PACKAGE_DIR}/assets/icons/hicolor/64x64/apps" \
    "${PACKAGE_DIR}/assets/icons/hicolor/128x128/apps" \
    "${PACKAGE_DIR}/assets/icons/hicolor/256x256/apps" \
    "${PACKAGE_DIR}/gnome-extension/skript-overlay@local"

cp "${ROOT_DIR}/target/release/skript" \
    "${PACKAGE_DIR}/bin/"

cp "${ROOT_DIR}/worker/main.py" \
    "${PACKAGE_DIR}/worker/"
cp "${ROOT_DIR}/worker/text_formatter.py" \
    "${PACKAGE_DIR}/worker/"
cp "${ROOT_DIR}/worker/requirements.txt" \
    "${PACKAGE_DIR}/worker/"
cp "${ROOT_DIR}/worker/requirements-gpu.txt" \
    "${PACKAGE_DIR}/worker/"

cp "${ROOT_DIR}/MODEL-LICENSE.md" "${PACKAGE_DIR}/"
cp "${ROOT_DIR}/licenses/QWEN-APACHE-2.0.txt" \
    "${PACKAGE_DIR}/models/formatter/LICENSE"
cp "${ROOT_DIR}/LICENSE" "${PACKAGE_DIR}/"
cp "${ROOT_DIR}/README.md" "${PACKAGE_DIR}/"
cp "${ROOT_DIR}/assets/icon.png" "${PACKAGE_DIR}/assets/"
cp "${ROOT_DIR}/assets/icons/hicolor/64x64/apps/skript.png" \
    "${PACKAGE_DIR}/assets/icons/hicolor/64x64/apps/"
cp "${ROOT_DIR}/assets/icons/hicolor/128x128/apps/skript.png" \
    "${PACKAGE_DIR}/assets/icons/hicolor/128x128/apps/"
cp "${ROOT_DIR}/assets/icons/hicolor/256x256/apps/skript.png" \
    "${PACKAGE_DIR}/assets/icons/hicolor/256x256/apps/"

cp -a "${EXTENSION_DIR}/." \
    "${PACKAGE_DIR}/gnome-extension/skript-overlay@local/"

log "Copying speech recognition model..."

# Dereference the development model symlink.
for file in "${required_model_files[@]}"; do
    cp -L "${MODEL_DIR}/${file}" \
        "${PACKAGE_DIR}/models/hinglish/ct2/int8/"
done

log "Validating package contents..."

for file in "${required_model_files[@]}"; do
    [[ -s "${PACKAGE_DIR}/models/hinglish/ct2/int8/${file}" ]] ||
        fail "Packaged model file is empty or missing: ${file}"
done

[[ -x "${PACKAGE_DIR}/bin/skript" ]] ||
    fail "Packaged binary is not executable."

[[ -f "${PACKAGE_DIR}/README.md" ]] || fail "Packaged README missing."
[[ -f "${PACKAGE_DIR}/worker/main.py" ]] ||
    fail "Packaged Python worker missing."
[[ -f "${PACKAGE_DIR}/worker/text_formatter.py" ]] ||
    fail "Packaged text formatter missing."
[[ -f "${PACKAGE_DIR}/worker/requirements.txt" ]] ||
    fail "Packaged Python requirements missing."
[[ -f "${PACKAGE_DIR}/worker/requirements-gpu.txt" ]] ||
    fail "Packaged optional GPU requirements missing."
[[ -f "${PACKAGE_DIR}/LICENSE" ]] ||
    fail "Packaged project license missing."
[[ -f "${PACKAGE_DIR}/MODEL-LICENSE.md" ]] ||
    fail "Packaged model license missing."
[[ -s "${PACKAGE_DIR}/models/formatter/LICENSE" ]] ||
    fail "Packaged formatter license text missing."

[[ -f "${PACKAGE_DIR}/gnome-extension/skript-overlay@local/extension.js" ]] ||
    fail "Packaged GNOME extension missing."
[[ -f "${PACKAGE_DIR}/gnome-extension/skript-overlay@local/metadata.json" ]] ||
    fail "Packaged GNOME extension metadata missing."

[[ -s "${PACKAGE_DIR}/assets/icon.png" ]] ||
    fail "Packaged application icon missing."
for size in 64x64 128x128 256x256; do
    [[ -s "${PACKAGE_DIR}/assets/icons/hicolor/${size}/apps/skript.png" ]] ||
        fail "Packaged ${size} application icon missing."
done

log "Preparing output directory..."

mkdir -p "$OUTPUT_DIR"

ARCHIVE="${OUTPUT_DIR}/${PACKAGE_NAME}.tar.gz"
CHECKSUM="${ARCHIVE}.sha256"
ARCHIVE_LIST="${STAGING_DIR}/archive-list.txt"

log "Creating release archive..."

rm -f "$ARCHIVE" "$CHECKSUM"

tar -czf "$ARCHIVE" \
    -C "$STAGING_DIR" \
    "$PACKAGE_NAME"

log "Verifying archive..."

# Save the complete listing first. Avoid tar | grep -q with pipefail.
tar -tzf "$ARCHIVE" > "$ARCHIVE_LIST"

for file in "${required_model_files[@]}"; do
    if ! grep -Fq \
        "${PACKAGE_NAME}/models/hinglish/ct2/int8/${file}" \
        "$ARCHIVE_LIST"; then
        fail "Archive is missing ${file}"
    fi
done

grep -Fq "${PACKAGE_NAME}/bin/skript" "$ARCHIVE_LIST" ||
    fail "Archive is missing the application binary."

grep -Fq "${PACKAGE_NAME}/worker/main.py" "$ARCHIVE_LIST" ||
    fail "Archive is missing the Python worker."

grep -Fq "${PACKAGE_NAME}/worker/text_formatter.py" "$ARCHIVE_LIST" ||
    fail "Archive is missing the text formatter."

grep -Fq "${PACKAGE_NAME}/worker/requirements.txt" "$ARCHIVE_LIST" ||
    fail "Archive is missing Python requirements."

grep -Fq "${PACKAGE_NAME}/LICENSE" "$ARCHIVE_LIST" ||
    fail "Archive is missing the project license."

grep -Fq "${PACKAGE_NAME}/MODEL-LICENSE.md" "$ARCHIVE_LIST" ||
    fail "Archive is missing the model license."

grep -Fq "${PACKAGE_NAME}/models/formatter/LICENSE" "$ARCHIVE_LIST" ||
    fail "Archive is missing the formatter model's Apache license text."

grep -Fq "${PACKAGE_NAME}/gnome-extension/skript-overlay@local/extension.js" "$ARCHIVE_LIST" ||
    fail "Archive is missing the GNOME extension."

grep -Fq "${PACKAGE_NAME}/gnome-extension/skript-overlay@local/metadata.json" "$ARCHIVE_LIST" ||
    fail "Archive is missing the GNOME extension metadata."

grep -Fq "${PACKAGE_NAME}/assets/icon.png" "$ARCHIVE_LIST" ||
    fail "Archive is missing the application icon."
for size in 64x64 128x128 256x256; do
    grep -Fq "${PACKAGE_NAME}/assets/icons/hicolor/${size}/apps/skript.png" "$ARCHIVE_LIST" ||
        fail "Archive is missing the ${size} application icon."
done

log "Generating SHA256 checksum..."

(
    cd "$OUTPUT_DIR"
    sha256sum "${PACKAGE_NAME}.tar.gz" \
        > "${PACKAGE_NAME}.tar.gz.sha256"
)

log "Preparing separately downloadable formatter model asset..."
cp -L "$FORMATTER_LOCAL" "${OUTPUT_DIR}/${FORMATTER_ASSET}"
(
    cd "$OUTPUT_DIR"
    printf '%s  %s\n' "$FORMATTER_SHA256" "$FORMATTER_ASSET" \
        > "${FORMATTER_ASSET}.sha256"
    sha256sum -c "${FORMATTER_ASSET}.sha256"
)

log "Verifying SHA256 checksum..."

(
    cd "$OUTPUT_DIR"
    sha256sum -c "${PACKAGE_NAME}.tar.gz.sha256"
)

log "Release package created successfully."

printf '\n'
ls -lh "$ARCHIVE" "$CHECKSUM" \
    "${OUTPUT_DIR}/${FORMATTER_ASSET}" "${OUTPUT_DIR}/${FORMATTER_ASSET}.sha256"

printf '\n'
log "Package contents:"
tar -tzf "$ARCHIVE"

