# Bundled Model Licenses

## Speech recognition model

Model: MSpider3/whisper-hindi2hinglish-swift-ct2 (CTranslate2 INT8 export)
Base model: Oriserve/Whisper-Hindi2Hinglish-Swift (fine-tune of openai/whisper-base)
Source: https://huggingface.co/MSpider3/whisper-hindi2hinglish-swift-ct2
Pinned revision: 484362f23d657c07c2762ce1c52d7b4a7ab49d25
Base model source: https://huggingface.co/Oriserve/Whisper-Hindi2Hinglish-Swift
Artifact directory: `models/hinglish/ct2/int8/` (about 73 MB for `model.bin`)
License: Apache-2.0 (declared by both the MSpider3 conversion and the Oriserve
base model cards)

The MSpider3 repository is an INT8 CTranslate2 conversion of Oriserve's
Hindi/Hinglish Whisper-base fine-tune. It writes Hindi and Hinglish speech in
Roman script while keeping English words in English, and is intended to be
decoded with `language="en"`. All model credit belongs to Oriserve; MSpider3
only converted the format.

Pinned required files and SHA256:

- `config.json`: `7dcc85f06f98312a1146df7f28959c358c87ab3d01c369eacd4b22f1ec2c43e4`
- `model.bin`: `223a6e80ea056a01a7bf748a44e7a1c11ab79601ce5f84720365aac38565b87f`
- `preprocessor_config.json`: `a6a76d28c93edb273669eb9e0b0636a2bddbb1272c3261e47b7ca6dfdbac1b8d`
- `tokenizer.json`: `7e146198186d5e3b9ce7d9d7f131b69b44569eaed9ad64a5516629a6c6a865c4`
- `vocabulary.json`: `22f3cb2fc2be1545b9a7db8e993ddd59aeccadfbc7d7b00ca517ca8960864766`

The release pipeline downloads this exact revision, verifies every packaged
model file against these SHA256 values, and includes the complete CTranslate2
INT8 export in the release archive. The archive checksum verifies the published
package containing these model files.

## Local text formatter

Model: Qwen2.5-1.5B-Instruct-GGUF, Q4_K_M quantization
Source: https://huggingface.co/Qwen/Qwen2.5-1.5B-Instruct-GGUF
Pinned revision: 91cad51170dc346986eccefdc2dd33a9da36ead9
Artifact: `qwen2.5-1.5b-instruct-q4_k_m.gguf` (1,117,320,736 bytes)
SHA256: `6a1a2eb6d15622bf3c96857206351ba97e1af16c30d7a74ee38970e434e9407e`

The upstream model repository declares Apache-2.0. The upstream license is
available at https://huggingface.co/Qwen/Qwen2.5-1.5B-Instruct-GGUF/blob/91cad51170dc346986eccefdc2dd33a9da36ead9/LICENSE.
The release pipeline pins this repository revision and verifies the downloaded
GGUF SHA256 before publishing it. The model is downloaded as a separate release
asset and installed locally; inference does not use the network. The upstream
Apache-2.0 license text is included with the app and installed at
`~/.local/share/skript/models/formatter/LICENSE`.

Among the transitive dependencies, `llama-cpp-python` is the local CPU inference
runtime and is distributed under the MIT license. Its source and license are at
https://github.com/abetlen/llama-cpp-python.
