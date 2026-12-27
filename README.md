# Skript

**Your voice. Your machine. Your words.**

Skript is a lightweight, privacy-first, offline voice-to-text utility for Linux. Speak naturally and get text inserted directly into your active application.

## Features

- Global push-to-talk: `Ctrl + Shift + L`
- Local English and Hinglish speech recognition
- No cloud processing or voice uploads
- Minimal GNOME recording overlay
- Automatic text insertion
- CPU-based INT8 inference
- Optional on-device punctuation and light transcript cleanup

## Requirements

- Fedora Linux
- GNOME Shell 50
- Wayland
- x86_64 architecture
- Working microphone

## Installation

### Quick Install

Open a terminal and run:

```bash
curl -fL -o install.sh https://raw.githubusercontent.com/RudrajeetCodes/Skript/main/install.sh && chmod +x install.sh && ./install.sh
```

The installer automatically:

- Downloads the latest Skript release.
- Verifies the SHA256 checksum.
- Installs required system dependencies.
- Sets up the local Python environment.
- Installs the offline speech recognition model.
- Downloads and verifies the 1.1 GB Qwen GGUF text-formatting model.
- Configures the GNOME extension and ydotool.

The formatter adds about 1.04 GiB of model storage and is installed to
`~/.local/share/skript/models/formatter/`. The larger initial download is
verified with its published SHA256 file. The model is kept locally for offline
inference. You can turn formatting off in Settings → General.

### Launch

```bash
skript
```

If your shell reports `skript: command not found`, run `~/.local/bin/skript` or add `export PATH="$HOME/.local/bin:$PATH"` to your shell startup file and open a new terminal. The installer prints this guidance when `~/.local/bin` is missing from PATH.

## Usage

1. Press `Ctrl + Shift + L` to start recording.
2. Speak naturally.
3. Press `Ctrl + Shift + L` again to stop recording.
4. Your transcription is inserted into the active application.

When online, Skript checks GitHub for a newer release at startup. If one is available, Settings offers to open the installer in a terminal; choosing Later dismisses the prompt. The check is skipped silently when GitHub cannot be reached.

## Privacy

Skript processes speech locally on your machine.

- No cloud-based speech recognition.
- No voice uploads.
- No account required.
- Audio stays on your machine.
- English and Hinglish recognition use the bundled Whisper-small Hinglish model with automatic language detection. Hindi/Hinglish text is intended to remain in Roman Hindi (Latin letters); there is no separate English model.

Internet access is required for the initial installation. Once installed, speech recognition works offline.
The local formatter also runs offline after its model has been installed. If it
is unavailable, disabled, times out, or returns invalid text, Skript inserts
the original ASR transcript. The formatter is prompted to preserve Hinglish
code-switching in Roman Hindi and never translate it; its Hinglish quality still depends on
the spoken sample and is not guaranteed by the model's multilingual label.

## Technology

- Rust
- Python
- faster-whisper
- CTranslate2
- llama.cpp through `llama-cpp-python` (CPU backend)
- GNOME Shell
- ydotool
- wl-clipboard

## Uninstallation

Use the `uninstall.sh` script from the project repository:

```bash
./uninstall.sh
```

## License

Skript is licensed under the MIT License. See `LICENSE`.

The release pipeline downloads the pinned CTranslate2 INT8 export of `jatinbishla/whisper-small-hinglish-lora` (revision `4ded303944e89fdbef02c8b3b3dafc9afe818bba`, about 245 MB) and includes it in the release archive. Whisper uses automatic language detection for English and mixed speech; formatter output is validated to use Roman Hindi. See `MODEL-LICENSE.md` for model and dataset attribution/licensing details. The text formatter remains a separate local model.

## Troubleshooting

- If `skript` is not found after installation, start a new terminal or run `~/.local/bin/skript`.
- If the GNOME overlay is unavailable, run `gnome-extensions enable skript-overlay@local`, then log out and back in if GNOME requests it.
- If text is not inserted, confirm `ydotool.service` is active and `wl-clipboard` is installed.
- If the selected microphone was disconnected, Skript logs the issue and falls back to the system default input. Choose an available device in Settings.
