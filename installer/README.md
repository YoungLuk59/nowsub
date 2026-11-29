# Windows 安装包

先用 `scripts/build.ps1` 准备运行目录，再用 PowerShell 7 运行 `scripts/package-install.ps1`。安装包由 Inno Setup 6.3 或更高版本生成。可用 `-Compiler` 指定 `ISCC.exe`，或用 `-PortableOnly` 单独生成便携包。

默认读取 `dist/runtime`，在 `dist` 生成带实际版本号的安装包和便携 ZIP。安装包将 `nowsub.exe` 和运行模块安装到当前用户的 `%LOCALAPPDATA%\NowSub\runtime`。便携包解压后运行其中带版本号的 `-portable.exe`。

两个包都从相同清单取程序、模块和许可文件。运行目录已准备中日 ONNX 程序时，也会收录中日双向翻译程序。粤语 CPU 翻译引擎和各方向的模型由 NowSub 按需安装，安装和卸载保留另行下载的模型。
