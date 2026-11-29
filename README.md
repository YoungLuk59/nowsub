# NowSub

NowSub 是 Windows 本机实时字幕工具。桌面版可选择系统输入设备，声核 FX 可从宿主通道接收音频，两者调用同一套识别核心和模型文件。字幕可显示在桌面透明窗口，也可通过网页源放入 OBS。

## 从源码开始

需要 Windows x64、MSVC、Rust、.NET 8 SDK 和 CMake。默认构建桌面端、核心和三个模块。加 `-Fx` 时同时构建声核适配器。

```powershell
pwsh -File scripts/build.ps1
pwsh -File scripts/build.ps1 -Fx -Volcengine -Models '模型目录'
```

桌面端与核心生成到 `dist/runtime/`。使用 `NowSub.exe --demo` 可预览字幕样式。实时识别需要准备[模型文件](docs/models.md)，可以在构建时用 `-Models` 将校验过的模型复制到运行目录。桌面端默认启动同目录的核心，识别 API 使用 `ws://127.0.0.1:45261/v1/captions`。网页源使用独立的字幕采集端口。

声核 FX 默认从 `%LOCALAPPDATA%\NowSub\runtime` 查找运行目录。把已准备好的运行目录放到该位置，也可以在启动声核前用 `NOWSUB_HOME` 指定绝对路径。将 `dist/NowSub-v0.1.4.fx.audcore` 加入声核通道，再点「打开实时字幕」。FX 原样传递宿主音频。FX 沿用原实时字幕的效果器标识，版本由旧版的 0.1.3 延续到 0.1.4。

## 火山引擎

构建时加 `-Volcengine` 可在运行目录中安装 `volcengine.asr.nowsub`。设置环境变量 `NOWSUB_VOLC_API_KEY`，或设置 `NOWSUB_VOLC_APP_KEY` 和 `NOWSUB_VOLC_ACCESS_KEY` 使用旧版鉴权。`NOWSUB_VOLC_RESOURCE_ID` 可覆盖默认资源 ID。默认使用本机 SenseVoice。显式指定 `--recognizer volcengine` 后，语音片段将被发送到火山引擎识别。

```powershell
.\nowsub-core.exe --recognizer volcengine --live-language
.\NowSub.exe --ws ws://127.0.0.1:45261/v1/captions
```

火山引擎按语音片段返回结果。自动模式支持中文方言和英语。识别日语或韩语时，在优先语言中选对应语言。 [火山引擎文档](https://docs.volcengine.com/docs/doubao-voice/unidirectional-streaming-automatic-speech-recognition-websocket?lang=zh)

## 源码结构

| 目录 | 责任 |
| --- | --- |
| `core` | 读取音频块、管理识别流程、发布字幕 API |
| `input-api` | 版本化模块 ABI 及 C 头文件 |
| `inputs/device` | `device.in.nowsub` 系统设备输入 |
| `inputs/pcm` | `pcm.in.nowsub` 共享 PCM 输入 |
| `recognizers/sensevoice` | `sensevoice.asr.nowsub` 识别实现 |
| `recognizers/volcengine` | `volcengine.asr.nowsub` 云端识别实现 |
| `desktop` | 原生字幕、设备选择和设置 |
| `audcore-fx` | 声核通道适配器与运行时发现 |
| `web` | 透明字幕网页源 |

`.in.nowsub`、`.asr.nowsub`、`.tr.nowsub` 是 NowSub 原生模块。第一版提供翻译接口，具体翻译引擎可单独接入。每个取音会话独立运行，模型文件可以由多个会话复用。

[字幕 API](docs/api.md) · [模块开发](docs/modules.md) · [贡献指南](CONTRIBUTING.md) · [MIT 许可](LICENSE) · [第三方来源与模型](THIRD-PARTY.md)
