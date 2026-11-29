import { defaultStyle, mergeStyle } from './protocol.mjs';
import { mountSkins } from './skins.mjs';

export function mountSettings(host) {
  document.body.append(document.querySelector('#settings').content.cloneNode(true));
  const settingsPane = document.querySelector('.settings');
  const feedback = document.querySelector('#feedback');
  const device = document.querySelector('#input-device');
  const inputRow = document.querySelector('#input-row');
  const languages = document.querySelector('#languages');
  const languageMenu = languages.querySelector('select');
  const languageTabs = [...languages.querySelectorAll('input[name="language"]')];
  languageMenu.replaceChildren(...languageTabs.map(tab =>
    new Option(tab.labels[0].textContent.trim(), tab.value, tab.defaultChecked)));
  const translation = document.querySelector('#page-translation');
  const downloads = translation.querySelector('.translation-downloads');
  const translationModules = new Map();
  for (const card of translation.querySelectorAll('[data-direction]')) {
    const { direction } = card.dataset;
    const download = downloads.querySelector(`[data-download="${direction}"]`);
    const input = card.querySelector('input');
    const button = card.querySelector('button');
    const status = card.querySelector('.translation-status');
    const progress = download.querySelector('progress');
    const percentage = download.querySelector('output');
    const name = card.querySelector('strong').textContent;
    translationModules.set(direction, { input, button, status, download, progress, percentage, name });
    button.addEventListener('click', () => void call(button.dataset.method, direction));
  }
  const controls = [...document.querySelectorAll('[data-style]')];
  const navigation = document.querySelector('.settings-nav');
  const title = document.querySelector('#settings-title');
  const panel = document.querySelector('.settings-content');
  const apiAddress = document.querySelector('#settings-api-address');
  const sourceAddress = document.querySelector('#settings-source-address');
  const thirdParty = document.querySelector('#third-party-notices');
  const version = document.querySelector('#settings-version');
  const windowInputs = document.querySelectorAll('[data-window]');
  const backgroundMenu = document.querySelector('select[data-window="background"]');
  backgroundMenu.replaceChildren(...[...document.querySelectorAll('input[data-window="background"]')].map(tab =>
    new Option(tab.labels[0].textContent.trim(), tab.value, tab.defaultChecked)));
  const updateSkins = mountSkins(host, (method, argument) => {
    if (method === 'selectSkin' && frame) {
      cancelAnimationFrame(frame);
      flush();
    }
    return call(method, argument);
  });
  let style = { ...defaultStyle };
  let skinDefaults = {};
  const sharedLayout = new Set(['size', 'letterSpacing', 'lineHeight']);
  let patch = {};
  let frame = 0;
  let readInputs = false;
  const dragging = new Set();
  title.textContent = navigation.querySelector('[aria-current="page"]').dataset.title;
  navigation.addEventListener('click', event => {
    const selected = event.target.closest('[data-page]');
    if (!selected || selected.hasAttribute('aria-current')) return;
    title.textContent = selected.dataset.title;
    panel.scrollTop = 0;
    for (const option of navigation.querySelectorAll('[data-page]')) {
      const current = option === selected;
      if (current) option.setAttribute('aria-current', 'page');
      else option.removeAttribute('aria-current');
      document.getElementById(option.getAttribute('aria-controls')).hidden = !current;
    }
  });
  for (const input of windowInputs) {
    const range = input.type === 'range';
    if (range) input.addEventListener('input', () => formatRange(input));
    input.addEventListener('change', () => {
      const key = input.dataset.window;
      const value = range ? input.valueAsNumber : input.type === 'checkbox' ? input.checked : input.value;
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

  settingsPane.addEventListener('dblclick', event => {
    const input = event.target.closest('input[type="range"]');
    if (!input || input.disabled) return;
    const key = input.dataset.style;
    const value = key
      ? sharedLayout.has(key) ? defaultStyle[key] : skinDefaults[key] ?? defaultStyle[key]
      : Number(input.defaultValue);
    if (!Number.isFinite(value)) return;
    input.valueAsNumber = value;
    input.dispatchEvent(new Event('input', { bubbles: true }));
    input.dispatchEvent(new Event('change', { bubbles: true }));
  });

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

  function showLanguage(value) {
    const tab = languageTabs.find(tab => tab.value === value);
    if (!tab) return;
    tab.checked = true;
    languageMenu.value = value;
  }

  languages.addEventListener('change', event => {
    const { value } = event.target;
    showLanguage(value);
    void call('setLanguage', value);
  });
  device.addEventListener('change', () => {
    if (device.value) void call('setInput', device.value);
  });
  translation.addEventListener('change', event => {
    const directions = [...translationModules.values()]
      .map(module => module.input).filter(input => input.checked).map(input => input.value);
    void call('selectTranslation', directions);
  });

  document.querySelector('#reset-skin-style').addEventListener('click', () => {
    if (frame) {
      cancelAnimationFrame(frame);
      flush();
    }
    dragging.clear();
    void call('resetSkinStyle');
  });

  document.querySelector('[data-action="copy"]').addEventListener('click', async () => {
    if (await call('copySource') !== undefined) inform('已复制网页源地址');
  });
  document.querySelector('[data-action="docs"]').addEventListener('click', () => void call('openApiDocs'));
  document.querySelector('[data-action="hide"]').addEventListener('click', () => void call('hideWindow'));
  if (typeof host.moveWindow === 'function') {
    document.querySelector('.settings').addEventListener('pointerdown', event => {
      if (event.button !== 0 || event.target.closest('button, a, input, select, textarea, label, summary, .skin-card:not([data-active]), [contenteditable]:not([contenteditable="false"])')) return;
      if (event.target === panel && event.offsetX >= panel.clientWidth) return;
      event.preventDefault();
      void call('moveWindow');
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
          if (input === backgroundMenu && typeof value === 'string') input.value = value;
          if (input.type === 'range' && Number.isFinite(value)) {
            input.valueAsNumber = value;
            formatRange(input);
          }
        }
        break;
      case 'skins': {
        const active = item.items?.find(skin => skin.id === item.active);
        skinDefaults = { ...active?.style };
        for (const field of active?.settings ?? []) {
          if (field.styleKey && typeof field.default === 'number') skinDefaults[field.styleKey] = field.default;
        }
        updateSkins(item);
        break;
      }
      case 'desktop':
        if (typeof item.api === 'string') {
          apiAddress.textContent = item.api;
          apiAddress.hidden = false;
        }
        if (typeof item.version === 'string') version.textContent = `v${item.version}`;
        if (typeof item.source === 'string') sourceAddress.textContent = item.source;
        if (typeof item.thirdParty === 'string') thirdParty.textContent = item.thirdParty;
        inputRow.hidden = Boolean(item.hostInput);
        if (!item.hostInput && !item.demo && !readInputs) {
          readInputs = true;
          void call('getInputs');
        }
        break;
      case 'feedback':
        if (typeof payload === 'string') inform(payload);
        break;
      case 'language':
        showLanguage(item.lang ?? payload);
        break;
      case 'inputs':
        selectDevice(item);
        if (item.error) inform(item.error);
        break;
      case 'translationModules':
        if (Array.isArray(payload)) {
          for (const info of payload) {
            const module = translationModules.get(info.id);
            if (!module) continue;
            const { input, button, status, download, progress, percentage, name } = module;
            const installing = info.operation === 'install';
            input.checked = info.enabled;
            input.disabled = !info.available || !info.installed || Boolean(info.operation);
            button.disabled = !info.available || info.external || Boolean(info.operation);
            button.dataset.method = info.installed ? 'uninstallTranslation' : 'installTranslation';
            const action = info.installed ? '卸载' : '安装';
            if (button.textContent !== action) button.textContent = action;
            button.setAttribute('aria-label', action + name);
            const label = installing ? '安装中' : info.operation === 'uninstall' ? '卸载中' :
              info.external ? '外部模块' : info.installed ? '已安装' : '未安装';
            if (status.textContent !== label) status.textContent = label;
            download.hidden = !installing;
            if (installing) {
              progress.value = info.progress;
              const value = `${info.progress}%`;
              if (percentage.textContent !== value) percentage.textContent = value;
            }
          }
          downloads.hidden = ![...translationModules.values()].some(module => !module.download.hidden);
        }
        break;
      case 'translation':
        if (item.error) inform(item.error);
        break;
    }
  };
}
