# 字幕 WebSocket API v1

默认端点为 `ws://127.0.0.1:45261/v1/captions`。核心仅监听本机回环。用 `--port` 指定端口。该端点供本机原生程序、脚本和其他客户端连接，网页捕获通过独立的透明字幕网页源。

连接后接收 UTF-8 JSON 文本帧。`channel` 默认是 `speech`。`final` 为 `false` 时，字幕会在后续帧中更新。正式结果可携带 Unix 毫秒时间 `t0` 和时长 `dur`。

```json
{"type":"caption","channel":"speech","data":{"text":"你好","lang":"zh","final":false}}
```

以 `--live-language` 启动时，可以发送语言设置。支持 `auto`、`zh`、`ja`、`yue`、`en`、`ko`。返回同一语言表示已经应用。启用翻译模块时，字幕数据额外包含 `translation`，其中有 `text` 和翻译后的 `lang`。

```json
{"type":"set_language","lang":"ja"}
{"type":"language","lang":"ja"}
```

系统音频输入可查询并切换设备。`get_inputs` 返回 `type` 为 `inputs` 的列表，在 `set_input` 中传入本次列表的 `id`。`default` 表示系统默认设备。共享 PCM 输入返回 `selectable: false`。

```json
{"type":"get_inputs"}
{"type":"set_input","id":"default"}
```

可以查询或切换实时翻译。启用时按识别语种选择方向。翻译模块需由客户端或部署程序先准备。

```json
{"type":"get_translation"}
{"type":"set_translation","enabled":true}
{"type":"translation","enabled":true}
```
