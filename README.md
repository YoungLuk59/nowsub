[![NowSub！实时字幕，斜切拼接初雪来信、薄荷汽水、樱雨物语与蜂蜜布丁](docs/readme-banner.png)](https://nowsub.magiconch.com/)

NowSub！是 Windows 本机实时字幕工具。桌面版可选择系统输入设备，声核 FX 可从宿主通道接收音频，两者调用同一套识别核心和模型文件。桌面透明窗口与 OBS 网页源共用一份字幕画布，设置会实时同步。

## 从源码开始

需要 Windows x64、MSVC 和 Rust。桌面端由原生 Win32 托管系统的 Microsoft Edge WebView2 Runtime。构建脚本自动准备固定版本的 WebView2 SDK，也可通过 `NOWSUB_WEBVIEW2_SDK` 指定已解包目录。加 `-Fx` 时需要 CMake。

```powershell
pwsh -File scripts/build.ps1
pwsh -File scripts/build.ps1 -Fx -Volcengine -Models '模型目录'
```

编译产物位于 `dist/runtime/`。桌面和识别服务共用 `NowSub.exe`，`modules/` 集中存放输入、识别和翻译组件。使用 `NowSub.exe --demo` 可预览字幕样式。首次启动时按需从[模型源](docs/models.md)校验并下载模型。识别 API 使用 `ws://127.0.0.1:45261/v1/captions`。网页源使用独立的字幕采集端口。

安装版程序为 `nowsub.exe`，状态保存在当前用户的 `%LOCALAPPDATA%\NowSub`。便携版从带版本号的 `-portable.exe` 启动，状态放在程序旁的 `nowsub-data`。各项设置集中在 `nowsub.json`，模型集中在 `assets/`。安装包及便携包可通过 [打包脚本](installer/README.md) 生成。

桌面与识别服务共用状态目录中的 `nowsub.log`。每行带 UTC 时间、进程与操作阶段，覆盖启动、输入、识别、下载、翻译、配置与退出。只记录流程和结果，不写入音频、字幕、译文或访问凭据。文件达到 4 MiB 后保留近期记录。

「关于」中的「检查更新」读取官网的 `/version.json`。公开版本下载上线后，将 `web/version.json` 的 `version` 改为实际公开版本号。暂无公开版本时保留 `null`。

独立版启动时显示字幕窗并驻留托盘。单击托盘或双击字幕窗可打开设置。托盘和字幕窗共用右键菜单，可调整窗体、优先语言、翻译和皮肤，复制网页源地址、重启本地服务或打开目录。悬停字幕窗可拖动蓝色圆点调整尺寸。

「优先语言」同时设置识别偏好和桌面界面语言，切换后立即生效，重启后保留。选择「自动」时，识别自动判断语言，界面使用 Windows 首个受支持的显示语言。界面缺少对应翻译时使用简体中文。

在 OBS 中可添加「窗口捕获」源并选择 NowSub！的字幕窗口。捕获方式支持「自动」及 Windows 图形捕获（Windows 10 1903 或更新版本）。已有来源若选用了 BitBlt，请切换捕获方式以保留背景透明度。

NowSub！默认关闭 Spout2 输出。使用时在「额外输出」开启，可在这里设置并保存输出宽高，默认 1000 × 300。安装 OBS 的 [Spout2 插件](https://github.com/Off-World-Live/obs-spout2-plugin) 后，在 OBS 添加「Spout2 Capture」，选择设置页显示的发送端（通常为 `NowSub`），混合模式选「Premultiplied Alpha」可保留透明背景。Spout2 使用独立的字幕页渲染，隐藏浮窗后仍可继续输出。网页源的推荐尺寸为 1000 × 300。

将 `NowSub-v0.1.7.fx.audcore` 加到声核的目标通道。双击「实时字幕」打开 NowSub！的「语音识别」页，NowSub！会锁定该插入点。旁通会保留锁定，效果器离线或被移除时恢复之前的输入。FX 原样传递宿主音频，也可以从 NowSub！的「人声输入」选择在线的字幕插入点。

此功能需要 NowSub！ 0.2.20 或更新版本，以及支持打开外部效果器界面的声核。FX 优先连接已打开的 NowSub！，未运行时查找默认安装目录 `%LOCALAPPDATA%\NowSub\runtime`。便携版可以先启动，也可在声核启动前通过 `NOWSUB_HOME` 指定所在目录。

VST3 版也可以作为 NowSub！输入，打开插件界面时进入同一设置页。声核直接打开 NowSub！。其他 Windows VST3 宿主可能保留自己的插件窗口，其中只显示打开结果。使用 `scripts/build.ps1 -Fx -Vst3Framework <包含 Interfaces.cpp 和 sdk 的目录>` 构建后打包，可从「语音识别」页的「宿主效果器输入」拖入声核版或查看 VST3 文件。

在「实时翻译」页分别安装所需方向，可同时启用中→英、英→中、中→日、日→中、粤→普通话。程序按识别语言匹配已启用的方向。部署本机翻译运行组件和配置模型下载镜像的方法见[本地模型](docs/models.md)。字幕组件可导入带版本号的 [.skin.nowsub 皮肤](docs/skins.md)。

## 火山引擎

构建时加 `-Volcengine` 可在运行目录中安装 `volcengine.asr.nowsub`。设置环境变量 `NOWSUB_VOLC_API_KEY`，或设置 `NOWSUB_VOLC_APP_KEY` 和 `NOWSUB_VOLC_ACCESS_KEY` 使用旧版鉴权。`NOWSUB_VOLC_RESOURCE_ID` 可覆盖默认资源 ID。默认使用本机 SenseVoice。显式指定 `--recognizer volcengine` 后，语音片段将被发送到火山引擎识别。

```powershell
.\NowSub.exe --service --recognizer volcengine --live-language --vad-model '<Silero VAD 文件路径>'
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
| `translations/local` | `local.tr.nowsub` 本机翻译适配器 |
| `desktop` | 托盘、窗口、WebView2 宿主和系统操作 |
| `audcore-fx` | 声核通道适配器与运行时发现 |
| `web` | 桌面设置、透明字幕画布和网页源 |

`.in.nowsub`、`.asr.nowsub`、`.tr.nowsub` 是 NowSub！原生模块。第一版提供翻译接口，具体翻译引擎可单独接入。每个取音会话独立运行，模型文件可以由多个会话复用。

[字幕 API](docs/api.md) · [模块开发](docs/modules.md) · [贡献指南](CONTRIBUTING.md) · [Apache-2.0 许可](LICENSE) · [第三方来源与模型](THIRD-PARTY.md)
