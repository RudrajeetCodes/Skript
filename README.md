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
- Configures the GNOME extension and ydotool.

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
- English and Hinglish recognition currently use the bundled Hinglish model with English decoding; a separate English model is not bundled.

Internet access is required for the initial installation. Once installed, speech recognition works offline.

## Technology

- Rust
- Python
- faster-whisper
- CTranslate2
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

The release pipeline downloads the pinned `ct2/int8` conversion of `abhishekgautamm/whisper-base-hinglish` from revision `c780320f133e2dffccaa95275716506ec3441e89` and includes it in the release archive. The worker requires `config.json`, `model.bin`, `tokenizer.json`, `vocabulary.json`, and `preprocessor_config.json` in `models/hinglish/ct2/int8`. See `MODEL-LICENSE.md` and its upstream model card for model and training data terms.

## Troubleshooting

- If `skript` is not found after installation, start a new terminal or run `~/.local/bin/skript`.
- If the GNOME overlay is unavailable, run `gnome-extensions enable skript-overlay@local`, then log out and back in if GNOME requests it.
- If text is not inserted, confirm `ydotool.service` is active and `wl-clipboard` is installed.
- If the selected microphone was disconnected, Skript logs the issue and falls back to the system default input. Choose an available device in Settings.
