# 本机字幕翻译模块

构建产物 `nowsub_translate_local.dll` 以 `modules/local.tr.nowsub` 加载。它按识别结果里的语言选择已启动的本机翻译服务。遇到未知语种、服务不可用、超时或无有效译文时，字幕保留原文。

| 识别语言 | 默认方向 | 现有服务默认端口 | 可选端口环境变量 |
| --- | --- | --- | --- |
| 中文 | 中 → 日 | 8090 | `NOWSUB_ZH_JA_PORT` |
| 日语 | 日 → 中 | 8091 | `NOWSUB_JA_ZH_PORT` |
| 粤语 | 粤 → 中 | 8085 | `NOWSUB_YUE_ZH_PORT` |

API 调用仅限 IPv4 回环。中日双向使用 Marian ONNX 服务。粤语使用 CPU 版 llama.cpp 提供的 HY-MT 推理接口。

命令行指定 `--translator local --target-language auto` 使用自动方向。用 `ja` 或 `zh` 可限制译文语言。
