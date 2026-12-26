#!/usr/bin/env bash
set -Eeuo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PACKAGE_NAME="skript-linux-x86_64"
STAGING_DIR="${ROOT_DIR}/target/release-package"
OUTPUT_DIR="${ROOT_DIR}/dist"
PACKAGE_DIR="${STAGING_DIR}/${PACKAGE_NAME}"

MODEL_DIR="${ROOT_DIR}/models/hinglish/ct2/int8"
MODEL_REPO="abhishekgautamm/whisper-base-hinglish"
MODEL_REVISION="c780320f133e2dffccaa95275716506ec3441e89"
MODEL_SOURCE="https://huggingface.co/${MODEL_REPO}/resolve/${MODEL_REVISION}/ct2/int8"
EXTENSION_DIR="${ROOT_DIR}/packaging/gnome-extension/skript-overlay@local"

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

[[ "$(uname -m)" == "x86_64" ]] ||
    fail "Only x86_64 builds are supported."

log "Validating project files..."

[[ -f "${ROOT_DIR}/Cargo.lock" ]] ||
    fail "Cargo.lock missing."

[[ -f "${ROOT_DIR}/worker/main.py" ]] ||
    fail "Python worker missing."

[[ -f "${ROOT_DIR}/MODEL-LICENSE.md" ]] ||
    fail "Model license missing."

[[ -s "${ROOT_DIR}/LICENSE" ]] ||
    fail "Project LICENSE is empty. Resolve project licensing before release."

[[ -f "${EXTENSION_DIR}/extension.js" ]] ||
    fail "GNOME extension missing."

[[ -f "${EXTENSION_DIR}/metadata.json" ]] ||
    fail "GNOME extension metadata missing."

model_complete=1
for file in "${required_model_files[@]}"; do
    [[ -s "${MODEL_DIR}/${file}" ]] || model_complete=0
done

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
    "${PACKAGE_DIR}/gnome-extension/skript-overlay@local"

cp "${ROOT_DIR}/target/release/skript" \
    "${PACKAGE_DIR}/bin/"

cp "${ROOT_DIR}/worker/main.py" \
    "${PACKAGE_DIR}/worker/"

cp "${ROOT_DIR}/MODEL-LICENSE.md" "${PACKAGE_DIR}/"
cp "${ROOT_DIR}/LICENSE" "${PACKAGE_DIR}/"
cp "${ROOT_DIR}/README.md" "${PACKAGE_DIR}/"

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

grep -Fq "${PACKAGE_NAME}/LICENSE" "$ARCHIVE_LIST" ||
    fail "Archive is missing the project license."

grep -Fq "${PACKAGE_NAME}/MODEL-LICENSE.md" "$ARCHIVE_LIST" ||
    fail "Archive is missing the model license."

log "Generating SHA256 checksum..."

(
    cd "$OUTPUT_DIR"
    sha256sum "${PACKAGE_NAME}.tar.gz" \
        > "${PACKAGE_NAME}.tar.gz.sha256"
)

log "Verifying SHA256 checksum..."

(
    cd "$OUTPUT_DIR"
    sha256sum -c "${PACKAGE_NAME}.tar.gz.sha256"
)

log "Release package created successfully."

printf '\n'
ls -lh "$ARCHIVE" "$CHECKSUM"

printf '\n'
log "Package contents:"
tar -tzf "$ARCHIVE"

