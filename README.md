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
curl -fL -o install.sh https://raw.githubusercontent.com/RudrajeetCodes/Skript/main/install.sh

chmod +x install.sh
./install.sh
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

## Usage

1. Press `Ctrl + Shift + L` to start recording.
2. Speak naturally.
3. Press `Ctrl + Shift + L` again to stop recording.
4. Your transcription is inserted into the active application.

## Privacy

Skript processes speech locally on your machine.

- No cloud-based speech recognition.
- No voice uploads.
- No account required.
- Audio stays on your machine.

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

The bundled speech recognition model has a separate license. See `MODEL-LICENSE.md`.