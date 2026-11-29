# 本地模型

从桌面端 0.1.1 起，可以直接从已配置的上游站点安装模型。用 PowerShell 等待进程并查看结果：

```powershell
$download = Start-Process -FilePath .\NowSub.exe -ArgumentList '--download-models' -Wait -PassThru
Get-Content .\models\model-download.log -Tail 12
$download.ExitCode
```

默认写入程序旁的 `models/`。支持 `--models-dir` 和 `--download-log` 指定目录及日志。有效的本地文件直接复用。

大文件使用 4 MiB 分块。多条连接从同一个队列领取实际文件块，完成后沿原连接继续领取。失败的块重排队。每个下载域名的两个连接从系统 DNS 的不同结果开始，HTTPS 仍校验原域名。使用系统代理时会按实际代理连接取址，目标 CDN 的 IP 由代理决定。整文件通过固定 SHA-256 后才会替换本地文件。

| 文件 | 内置直链来源 |
| --- | --- |
| SenseVoice int8 | [Hugging Face 原始转换](https://huggingface.co/csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/main/model.int8.onnx) · [HF Mirror](https://hf-mirror.com/csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/main/model.int8.onnx) · [ModelScope](https://modelscope.cn/models/WEAAEW/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/master/model.int8.onnx) · [Hugging Face 备用仓库](https://huggingface.co/chris-cao/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-int8-2024-07-17/resolve/main/model.int8.onnx) · [备用仓库 HF Mirror](https://hf-mirror.com/chris-cao/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-int8-2024-07-17/resolve/main/model.int8.onnx) |
| SenseVoice 词表 | [Hugging Face](https://huggingface.co/csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/main/tokens.txt) · [HF Mirror](https://hf-mirror.com/csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/main/tokens.txt) · [ModelScope](https://modelscope.cn/models/WEAAEW/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/master/tokens.txt) |
| Silero VAD | [sherpa-onnx GitHub](https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/silero_vad.onnx) · [Hugging Face 镜像](https://huggingface.co/daxpatel235/silero-vad/resolve/main/silero_vad.onnx) · [HF Mirror](https://hf-mirror.com/daxpatel235/silero-vad/resolve/main/silero_vad.onnx) |

运行目录下的 `models/` 包含以下三个文件。也可以用构建脚本的 `-Models` 参数从已有目录找到并校验这些文件。

| 相对路径 | SHA-256 |
| --- | --- |
| `sense-voice/model.int8.onnx` | `c71f0ce00bec95b07744e116345e33d8cbbe08cef896382cf907bf4b51a2cd51` |
| `sense-voice/tokens.txt` | `f449eb28dc567533d7fa59be34e2abca8784f771850c78a47fb731a31429a1dc` |
| `silero_vad.onnx` | `9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6` |

从 sherpa-onnx 的发行资源下载 [SenseVoice int8 模型](https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-int8-2024-07-17.tar.bz2) 和 [Silero VAD](https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/silero_vad.onnx)。SenseVoice 解压后将 `model.int8.onnx` 和 `tokens.txt` 放在 `sense-voice/` 下。保留原模型的许可说明。
