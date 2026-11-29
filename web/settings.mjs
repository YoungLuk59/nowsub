import { defaultStyle, mergeStyle } from './protocol.mjs';

export function mountSettings(host) {
  document.body.append(document.querySelector('#settings').content.cloneNode(true));
  const status = document.querySelector('#status');
  const feedback = document.querySelector('#feedback');
  const device = document.querySelector('#input-device');
  const inputRow = document.querySelector('#input-row');
  const languages = document.querySelector('#languages');
  const translation = document.querySelector('#translation');
  const controls = [...document.querySelectorAll('[data-style]')];
  let style = { ...defaultStyle };
  let patch = {};
  let frame = 0;
  let readInputs = false;
  const dragging = new Set();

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
      case 'desktop':
        inputRow.hidden = Boolean(item.hostInput);
        translation.disabled = Boolean(item.demo);
        if (!item.hostInput && !item.demo && !readInputs) {
          readInputs = true;
          void call('getInputs');
        }
        break;
      case 'status':
        if (typeof payload === 'string') status.textContent = payload;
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
