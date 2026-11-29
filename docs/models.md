# 本地模型

运行目录下的 `models/` 包含以下三个文件。也可以用构建脚本的 `-Models` 参数从已有目录找到并校验这些文件。

| 相对路径 | SHA-256 |
| --- | --- |
| `sense-voice/model.int8.onnx` | `c71f0ce00bec95b07744e116345e33d8cbbe08cef896382cf907bf4b51a2cd51` |
| `sense-voice/tokens.txt` | `f449eb28dc567533d7fa59be34e2abca8784f771850c78a47fb731a31429a1dc` |
| `silero_vad.onnx` | `9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6` |

从 sherpa-onnx 的发行资源下载 [SenseVoice int8 模型](https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-int8-2024-07-17.tar.bz2) 和 [Silero VAD](https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/silero_vad.onnx)。SenseVoice 解压后将 `model.int8.onnx` 和 `tokens.txt` 放在 `sense-voice/` 下。保留原模型的许可说明。
