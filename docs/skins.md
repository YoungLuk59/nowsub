# NowSub 字幕皮肤

发布文件使用 `名称-v0.1.123.skin.nowsub` 的格式，版本与包内清单一致。文件为 ZIP，根目录包含 `manifest.json`，并在其中指定横向矩形 PNG 封面。导入后，NowSub 在用户的 `skins/` 库目录保存独立副本，同名文件自动编号。

```json
{
  "schema": 1,
  "id": "example.clear-outline",
  "name": "清晰描边",
  "version": "0.1.123",
  "author": { "name": "作者", "link": "https://example.com/author" },
  "link": "https://example.com/skin",
  "preview": "cover.png",
  "style": { "outline": 7, "textColor": "#f5fcff" },
  "settings": [
    {
      "key": "edge",
      "label": "描边粗细",
      "type": "range",
      "min": 0,
      "max": 16,
      "step": 1,
      "default": 7,
      "styleKey": "outline"
    }
  ]
}
```

`id` 是长期稳定的皮肤标识，升级时继续使用。设置值按皮肤 ID 保存。作者链接可选，皮肤链接使用 HTTPS。封面宽度应大于高度，最大 2048×1536，文件不超过 768 KiB。

设置类型支持 `range`、`toggle`、`select`、`color` 和 `text`。滑块需要 `min`、`max` 和 `step`。选项需要 `options` 列表，每项有 `label` 和 `value`。可选的 `styleKey` 将该项绑定到现有字幕参数，同步应用到桌面和浏览器源。

所有皮肤默认同时渲染原文和译文。原文在上，译文采用同一套样式并缩小字号。译文到达前显示原文，两段文字随同一条字幕一起清除。

宿主向本机设置页注入 `window.nowsub.skin.get()`、`window.nowsub.skin.set({ edge: 6 })` 和 `window.nowsub.skin.subscribe(callback)`。快照包含当前皮肤、设置项定义和当前值。更新只提交变化的键，宿主按清单校验类型和粒度。当前格式使用清单的样式和控件声明。
