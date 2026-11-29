import { defaultStyle, mergeStyle } from './protocol.mjs';
import { createRenderer } from './renderer.mjs';
import { mountSkins } from './skins.mjs';

export function mountSettings(host) {
  document.body.append(document.querySelector('#settings').content.cloneNode(true));
  const feedback = document.querySelector('#feedback');
  const device = document.querySelector('#input-device');
  const inputRow = document.querySelector('#input-row');
  const languages = document.querySelector('#languages');
  const translation = document.querySelector('#translation');
  const controls = [...document.querySelectorAll('[data-style]')];
  const preview = document.querySelector('#settings-preview');
  const navigation = document.querySelector('.settings-nav');
  const title = document.querySelector('#settings-title');
  const apiAddress = document.querySelector('#settings-api-address');
  const version = document.querySelector('#settings-version');
  const windowInputs = document.querySelectorAll('[data-window]');
  const updateSkins = mountSkins(host, (method, argument) => call(method, argument));
  const [raster, composite] = preview.querySelectorAll('canvas');
  const draw = createRenderer(preview, raster, composite);
  let style = { ...defaultStyle };
  let patch = {};
  let frame = 0;
  let readInputs = false;
  const dragging = new Set();
  const paintPreview = () => draw(['实时字幕', 'リアルタイム字幕'], style);
  new ResizeObserver(paintPreview).observe(preview);
  title.textContent = navigation.querySelector('[aria-current="page"]').dataset.title;
  navigation.addEventListener('click', event => {
    const selected = event.target.closest('[data-page]');
    if (!selected || selected.hasAttribute('aria-current')) return;
    title.textContent = selected.dataset.title;
    for (const option of navigation.querySelectorAll('[data-page]')) {
      const current = option === selected;
      if (current) option.setAttribute('aria-current', 'page');
      else option.removeAttribute('aria-current');
      document.getElementById(option.getAttribute('aria-controls')).hidden = !current;
    }
  });
  for (const input of windowInputs) {
    input.addEventListener('change', () => {
      const key = input.dataset.window;
      const value = input.type === 'checkbox' ? input.checked : input.value;
      if (key === 'background') preview.dataset.background = value;
      if (typeof host.setWindow === 'function') void call('setWindow', { [key]: value });
    });
  }

  function inform(text) {
    feedback.textContent = text || '';
    feedback.title = feedback.textContent;
  }

  async function call(method, ...args) {
    try {
      return await host[method](...args);
    } catch (error) {
      inform(error?.message || String(error));
      return undefined;
    }
  }

  function formatRange(input) {
    const output = input.parentElement.querySelector('output');
    if (output) output.value = input.value + input.dataset.unit;
  }

  function renderStyle() {
    for (const control of controls) {
      const key = control.dataset.style;
      if (dragging.has(key) || Object.hasOwn(patch, key)
          || (key === 'font' && document.activeElement === control)) continue;
      const value = String(style[key] ?? '');
      if (control.value !== value) control.value = value;
      formatRange(control);
    }
    paintPreview();
  }

  function flush() {
    frame = 0;
    const update = patch;
    patch = {};
    void call('setStyle', update);
  }

  for (const control of controls) {
    const key = control.dataset.style;
    const isRange = control.type === 'range';
    if (isRange) {
      control.addEventListener('pointerdown', () => dragging.add(key));
      for (const event of ['pointerup', 'pointercancel', 'change', 'blur']) {
        control.addEventListener(event, () => dragging.delete(key));
      }
    }
    control.addEventListener(key === 'font' ? 'change' : 'input', () => {
      const value = isRange ? Number(control.value) : control.value || null;
      const update = { [key]: value };
      style = mergeStyle(style, update);
      patch[key] = style[key];
      formatRange(control);
      paintPreview();
      if (!frame) frame = requestAnimationFrame(flush);
    });
  }
  renderStyle();

  languages.addEventListener('change', event => {
    if (event.target.name === 'language') void call('setLanguage', event.target.value);
  });
  device.addEventListener('change', () => {
    if (device.value) void call('setInput', device.value);
  });
  translation.addEventListener('change', () => {
    void call('setTranslation', translation.checked);
  });

  document.querySelector('[data-action="copy"]').addEventListener('click', async () => {
    if (await call('copySource') !== undefined) inform('已复制网页源地址');
  });
  document.querySelector('[data-action="docs"]').addEventListener('click', () => void call('openApiDocs'));
  document.querySelector('[data-action="hide"]').addEventListener('click', () => void call('hideWindow'));
  if (typeof host.moveWindow === 'function') {
    document.querySelector('.settings-header').addEventListener('pointerdown', event => {
      if (event.button === 0 && !event.target.closest('button')) void call('moveWindow');
    });
  }
  if (typeof host.getFonts === 'function') void call('getFonts').then(names => {
    if (!Array.isArray(names) || !names.length) return;
    const options = document.createDocumentFragment();
    for (const name of names) {
      if (typeof name !== 'string' || !name.trim()) continue;
      const option = document.createElement('option');
      option.value = name;
      options.append(option);
    }
    document.querySelector('#font-list').replaceChildren(options);
  });

  const selectDevice = item => {
    const devices = Array.isArray(item.devices) ? item.devices : [];
    const usable = item.selectable !== false && devices.length > 0;
    if (!usable) {
      // 查询失败时保留上一份可选列表，避免网络重连造成控件跳动。
      if (item.error && !device.disabled) return;
      device.replaceChildren(new Option(item.error ? '无法读取设备' : '由上游提供音频', ''));
      device.disabled = true;
      return;
    }
    const entries = document.createDocumentFragment();
    for (const entry of devices) {
      if (entry?.id == null) continue;
      const option = new Option(entry.name ?? '系统默认', String(entry.id));
      if (entry.id === item.active || (entry.name && entry.name === item.active)) option.selected = true;
      entries.append(option);
    }
    device.replaceChildren(entries);
    device.disabled = false;
  };

  return message => {
    const payload = message?.data;
    const item = payload && typeof payload === 'object' ? payload : message;
    switch (message?.type) {
      case 'style':
        style = mergeStyle(style, payload);
        renderStyle();
        break;
      case 'window':
        for (const input of windowInputs) {
          const value = item[input.dataset.window];
          if (input.type === 'checkbox' && typeof value === 'boolean') input.checked = value;
          if (input.type === 'radio' && typeof value === 'string') input.checked = input.value === value;
        }
        if (typeof item.background === 'string') preview.dataset.background = item.background;
        break;
      case 'skins':
        updateSkins(item);
        break;
      case 'desktop':
        if (typeof item.api === 'string') {
          apiAddress.textContent = item.api;
          apiAddress.hidden = false;
        }
        if (typeof item.version === 'string') version.textContent = `v${item.version}`;
        inputRow.hidden = Boolean(item.hostInput);
        translation.disabled = Boolean(item.demo);
        if (!item.hostInput && !item.demo && !readInputs) {
          readInputs = true;
          void call('getInputs');
        }
        break;
      case 'feedback':
        if (typeof payload === 'string') inform(payload);
        break;
      case 'language': {
        const language = item.lang ?? payload;
        for (const control of languages.querySelectorAll('input')) {
          if (control.value === language) control.checked = true;
        }
        break;
      }
      case 'inputs':
        selectDevice(item);
        if (item.error) inform(item.error);
        break;
      case 'translation':
        if (typeof item.enabled === 'boolean') translation.checked = item.enabled;
        if (item.error) inform(item.error);
        break;
    }
  };
}
