import { defaultStyle, mergeStyle } from './protocol.mjs';
import { mountSkins } from './skins.mjs';

export function mountSettings(host) {
  document.body.append(document.querySelector('#settings').content.cloneNode(true));
  const feedback = document.querySelector('#feedback');
  const device = document.querySelector('#input-device');
  const inputRow = document.querySelector('#input-row');
  const languages = document.querySelector('#languages');
  const languageMenu = languages.querySelector('select');
  const languageTabs = [...languages.querySelectorAll('input[name="language"]')];
  languageMenu.replaceChildren(...languageTabs.map(tab =>
    new Option(tab.labels[0].textContent.trim(), tab.value, tab.defaultChecked)));
  const translation = document.querySelector('#translation');
  const translationChoices = [...translation.querySelectorAll('input')];
  const translationOff = translationChoices.shift();
  const controls = [...document.querySelectorAll('[data-style]')];
  const navigation = document.querySelector('.settings-nav');
  const title = document.querySelector('#settings-title');
  const panel = document.querySelector('.settings-content');
  const apiAddress = document.querySelector('#settings-api-address');
  const sourceAddress = document.querySelector('#settings-source-address');
  const thirdParty = document.querySelector('#third-party-notices');
  const version = document.querySelector('#settings-version');
  const windowInputs = document.querySelectorAll('[data-window]');
  const updateSkins = mountSkins(host, (method, argument) => {
    if (method === 'selectSkin' && frame) {
      cancelAnimationFrame(frame);
      flush();
    }
    return call(method, argument);
  });
  let style = { ...defaultStyle };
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
    if (event.target === translationOff) {
      for (const choice of translationChoices) choice.checked = false;
    }
    const directions = translationChoices.filter(choice => choice.checked).map(choice => choice.value);
    translationOff.checked = directions.length === 0;
    void call('selectTranslation', directions);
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
          if (input.type === 'range' && Number.isFinite(value)) {
            input.valueAsNumber = value;
            formatRange(input);
          }
        }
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
        if (typeof item.source === 'string') sourceAddress.textContent = item.source;
        if (typeof item.thirdParty === 'string') thirdParty.textContent = item.thirdParty;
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
      case 'language':
        showLanguage(item.lang ?? payload);
        break;
      case 'inputs':
        selectDevice(item);
        if (item.error) inform(item.error);
        break;
      case 'translation': {
        if (typeof item.enabled === 'boolean') {
          const selected = item.enabled ? item.directions ?? (item.direction
            ? [item.direction] : translationChoices.map(choice => choice.value)) : [];
          translationOff.checked = selected.length === 0;
          for (const choice of translationChoices) choice.checked = selected.includes(choice.value);
        }
        if (item.error) inform(item.error);
        break;
      }
    }
  };
}
