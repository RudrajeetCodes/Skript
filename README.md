# Skript

**Your voice. Your machine. Your words.**

Skript is a lightweight, privacy-first, offline voice-to-text utility for Linux. Speak naturally and get text inserted directly into your active application.

## Features

- Global push-to-talk with configurable keybinds (default `Ctrl + Shift + L`)
- Local English and Hinglish speech recognition in Roman script
- Offline on-device formatting for punctuation, capitalization and light grammar cleanup
- Roman Hindi preservation with safe fallback to the raw transcript
- No cloud processing or voice uploads
- Minimal GNOME recording overlay
- Official desktop settings interface with microphone selection and system details
- Automatic text insertion
- CPU-based INT8 inference by default, with optional NVIDIA GPU acceleration for speech recognition (automatic CPU fallback)

## Requirements

- Fedora Linux
- GNOME Shell 50
- Wayland
- x86_64 architecture
- Working microphone
- Optional: NVIDIA GPU with CUDA 12 cuBLAS and cuDNN 9 libraries for GPU speech recognition (CPU works without them)

Windows is not supported in v1.2.0; it remains a future roadmap item.

## Installation

### Quick Install

Open a terminal and run:

```bash
curl -fL -o install.sh https://raw.githubusercontent.com/RudrajeetCodes/Skript/main/install.sh && chmod +x install.sh && ./install.sh
```

The installer automatically:

- Downloads the latest Skript Linux release archive and verifies its SHA256 checksum.
- Installs required system dependencies (`ydotool`, `wl-clipboard`, Python).
- Sets up a local Python environment with pinned, checksum-verified dependencies.
- Installs the bundled offline speech recognition model.
- Downloads and verifies the 510 MB Vesper Quill GGUF text-formatting model.
- Configures the GNOME extension, ydotool system service and desktop integration.

The speech recognition model is included in the release archive (about 73 MB for
`model.bin` and roughly 78 MB including its tokenizer and configuration files)
and is installed to `~/.local/share/skript/models/hinglish/ct2/int8/`.

The formatter adds about 510 MB of model storage and is installed to
`~/.local/share/skript/models/formatter/`. The larger initial download is
verified with its published SHA256 file. The model is kept locally for offline
inference. You can turn formatting off in Settings → General.

### Launch

```bash
skript
```

If your shell reports `skript: command not found`, run `~/.local/bin/skript` or add `export PATH="$HOME/.local/bin:$PATH"` to your shell startup file and open a new terminal. The installer prints this guidance when `~/.local/bin` is missing from PATH.

## Usage

1. Press `Ctrl + Shift + L` (or your configured keybind) to start recording.
2. Speak naturally.
3. Press the keybind again to stop recording.
4. Your transcription is inserted into the active application.

When online, Skript checks GitHub for a newer release at startup and periodically afterward. If one is available, Settings offers to open the installer in a terminal; choosing Skip version suppresses that version until a newer one is published. Quit and reopen Skript after updating. The check is skipped silently when GitHub cannot be reached.

### Optional GPU acceleration

Speech recognition uses the CPU by default. To use an NVIDIA GPU, install the
optional CUDA 12 libraries into Skript's Python environment, restart Skript, and
turn on **Use GPU** in **Settings → General → System Status**:

```bash
~/.local/share/skript/venv/bin/pip install -r ~/.local/share/skript/worker/requirements-gpu.txt
```

If the GPU libraries are missing or GPU inference fails, Skript automatically
falls back to CPU and keeps transcribing. Text formatting remains CPU-only.

## Privacy

Skript processes speech and formatting locally on your machine.

- No cloud-based speech recognition.
- No voice uploads.
- No account required.
- Audio stays on your machine.
- Both English and Hinglish recognition use the bundled MSpider3/whisper-hindi2hinglish-swift-ct2 model (CTranslate2 INT8), which outputs Roman-script Hinglish and English. There is no separate English model. Optional GPU acceleration runs the same local model on the NVIDIA GPU; it does not send audio off the device.
- Optional formatting uses a local Vesper Quill 0.8B GGUF model (Qwen3.5-0.8B base) on the CPU through llama.cpp. No transcript leaves the device.

Internet access is required for the initial installation. Once installed, speech recognition and formatting work offline.
The local formatter also runs offline after its model has been installed. If it
is unavailable, disabled, times out, or returns invalid text, Skript inserts
the original ASR transcript. The formatter is prompted to preserve the
transcript's language and code-switching without translating Hinglish; its
Hinglish quality still depends on the spoken sample and is not guaranteed by the
model's multilingual label.

Common Indian first names and surnames are normalized to standard spelling and
capitalization (for example, `rahul` becomes `Rahul`, `pooja`/`puja` becomes
`Pooja`). To spell personal names the way you want, create a `names.txt` file
at `~/.config/skript/names.txt` (or `%APPDATA%\skript\names.txt` on Windows),
one entry per line. Put the canonical spelling on the left and, optionally,
its common alternate spellings after `=`:

```
Rahul = rahul, raahul
Priya Sharma = priya sharma, priya sarma
```

Lines starting with `#` are ignored. Set `SKRIPT_FORMATTER_NAMES_FILE` to use a
different file, or `SKRIPT_FORMATTER_NAMES` to pass names inline. Names in
emails, URLs, and file paths are left untouched.

## Technology

- Rust
- Python
- faster-whisper
- CTranslate2 (CPU or optional NVIDIA CUDA)
- llama.cpp through `llama-cpp-python` (CPU backend)
- Slint
- GNOME Shell
- ydotool
- wl-clipboard

## Uninstallation

Use the `uninstall.sh` script from the project repository:

```bash
./uninstall.sh
```

The uninstaller restores files recorded in the installation manifest, removes
Skript-managed assets, and leaves unrelated user data and configuration intact.

## License

Skript is licensed under the MIT License. See `LICENSE`.

The release pipeline downloads the pinned CTranslate2 INT8 export
`MSpider3/whisper-hindi2hinglish-swift-ct2` at revision
`484362f23d657c07c2762ce1c52d7b4a7ab49d25` (about 73 MB) and includes every
required model file in the release archive. It is an INT8 CTranslate2 conversion
of `Oriserve/Whisper-Hindi2Hinglish-Swift` (Apache-2.0), a fine-tune of
`openai/whisper-base` for Hindi and Hinglish speech that outputs Roman-script
Hinglish while keeping English in English. The model card declares the model
under Apache-2.0. See `MODEL-LICENSE.md` for model attribution and licensing
details.

The optional offline formatter is Vesper Quill 0.8B GGUF (Q4_K_M, Qwen3.5-0.8B
base), pinned at revision `ceb1029725f444419a157bf41e6920cc790df312` and
distributed as a separate release asset, `skript-format-model.gguf`
(534,702,880 bytes, Apache-2.0). It is downloaded separately and installed
locally; the upstream license text is installed at
`~/.local/share/skript/models/formatter/LICENSE`.

## Troubleshooting

- If `skript` is not found after installation, start a new terminal or run `~/.local/bin/skript`.
- If the GNOME overlay is unavailable, run `gnome-extensions enable skript-overlay@local`, then log out and back in if GNOME requests it.
- If text is not inserted, confirm `ydotool.service` is active and `wl-clipboard` is installed.
- If the selected microphone was disconnected, Skript logs the issue and falls back to the system default input. Choose an available device in Settings.
- If **Use GPU** is enabled but the GPU status stays inactive, install the optional GPU libraries with the command under “Optional GPU acceleration” and restart Skript. CPU fallback remains available.
