# Bundled Model Licenses

## Speech recognition model

Model: whisper-small-hinglish-lora (CTranslate2 INT8 export)
Author: Jatin Bishla
Source: https://huggingface.co/jatinbishla/whisper-small-hinglish-lora
Pinned revision: 4ded303944e89fdbef02c8b3b3dafc9afe818bba
Artifact directory: `ct2-int8/` (about 245 MB)
Model weights are distributed under CC BY-SA 4.0. The model is based on
OpenAI Whisper-small (Apache-2.0). Training data includes MUCS 2021
(CC BY-SA 4.0), IndicVoices (CC BY 4.0), Kathbath, FLEURS (CC BY 4.0), and
DEMAND noise (CC BY 4.0). See the upstream model card for attribution and
training-data licensing details:
https://huggingface.co/jatinbishla/whisper-small-hinglish-lora

The release pipeline downloads this exact revision and packages the complete
CTranslate2 INT8 export in the release archive. The archive checksum verifies
the published package containing these model files.

## Local text formatter

Model: Qwen2.5-1.5B-Instruct-GGUF, Q4_K_M quantization
Source: https://huggingface.co/Qwen/Qwen2.5-1.5B-Instruct-GGUF
Pinned revision: 91cad51170dc346986eccefdc2dd33a9da36ead9
Artifact: `qwen2.5-1.5b-instruct-q4_k_m.gguf` (1,117,320,736 bytes)

The upstream model repository declares Apache-2.0. The upstream license is
available at https://huggingface.co/Qwen/Qwen2.5-1.5B-Instruct-GGUF/blob/91cad51170dc346986eccefdc2dd33a9da36ead9/LICENSE.
The release pipeline pins this repository revision and verifies the downloaded
GGUF SHA256 before publishing it. The model is downloaded as a separate release
asset and installed locally; inference does not use the network. The upstream
Apache-2.0 license text is included with the app and installed at
`~/.local/share/skript/models/formatter/LICENSE`.

`llama-cpp-python` is the local CPU inference runtime and is distributed under
the MIT license. Its source and license are at
https://github.com/abetlen/llama-cpp-python.
