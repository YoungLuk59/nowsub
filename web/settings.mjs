import { defaultStyle, mergeStyle } from './protocol.mjs';
import { mountSkins } from './skins.mjs';

export function mountSettings(host) {
  document.body.append(document.querySelector('#settings').content.cloneNode(true));
  const settingsPane = document.querySelector('.settings');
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
  const appearance = document.querySelector('#page-skins .appearance');
  const appearanceRows = [...appearance.querySelectorAll('[data-style], #font')].map(input => [
    input.dataset.style ?? 'font', input.closest('label, .setting-pair'),
  ]);
  const font = document.querySelector('#font');
  const fontValue = document.querySelector('#font-value');
  const setSkinAccent = hue => document.body.style.setProperty('--skin-hue', String(hue * 360 / 256));
  const fontPicker = document.querySelector('#font-picker');
  const fontSearch = document.querySelector('#font-search');
  const fontOptions = document.querySelector('#font-options');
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
    if ((method === 'selectSkin' || method === 'resetSkinStyle') && frame) {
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

  async function call(method, ...args) {
    try {
      return await host[method](...args);
    } catch {
      // 桌面宿主负责显示命令错误。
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

  function showSkinControls(skin) {
    const base = skin?.style ?? {};
    const plain = !skin?.background;
    const outline = base.outline == null ? plain : base.outline > 0;
    const shadow = base.shadow == null ? plain : base.shadow > 0;
    const allowed = Array.isArray(skin?.styleControls) ? new Set(skin.styleControls) : new Set([
      'font', 'hue', 'hold', 'textColor',
      ...(outline ? ['outline', 'outlineColor'] : []),
      ...(shadow ? ['shadow', 'blur', 'distance'] : []),
    ]);
    for (const field of skin?.settings ?? []) allowed.delete(field.styleKey);
    for (const [key, row] of appearanceRows) row.hidden = !allowed.has(key);
    for (const group of appearance.querySelectorAll('.sliders, .colors')) {
      group.hidden = [...group.children].every(row => row.hidden);
    }
  }

  function renderStyle() {
    setSkinAccent(style.hue);
    const family = style.font || '系统默认';
    if (fontValue.textContent !== family) {
      fontValue.textContent = family;
      if (fontPicker.matches(':popover-open')) renderFontOptions();
    }
    for (const control of controls) {
      const key = control.dataset.style;
      if (dragging.has(key) || Object.hasOwn(patch, key)) continue;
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

  function changeStyle(key, value) {
    style = mergeStyle(style, { [key]: value });
    if (key === 'hue') setSkinAccent(style.hue);
    patch[key] = style[key];
    if (!frame) frame = requestAnimationFrame(flush);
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
    control.addEventListener('input', () => {
      changeStyle(key, isRange ? control.valueAsNumber : control.value);
      formatRange(control);
    });
  }

  let fontFamilies = [];
  let fontRequest;
  function placeFontPicker() {
    const rect = font.getBoundingClientRect();
    const roomBelow = innerHeight - rect.bottom - 12;
    const roomAbove = rect.top - 12;
    const opensAbove = roomBelow < 180 && roomAbove > roomBelow;
    const height = Math.min(320, Math.max(86, opensAbove ? roomAbove : roomBelow));
    fontPicker.style.width = `${Math.min(innerWidth - 8, Math.max(200, rect.width))}px`;
    fontOptions.style.maxHeight = `${height - 48}px`;
    fontPicker.style.left = `${Math.max(4, Math.min(rect.left, innerWidth - fontPicker.offsetWidth - 4))}px`;
    fontPicker.style.top = `${Math.max(4, Math.min(
      opensAbove ? rect.top - fontPicker.offsetHeight - 4 : rect.bottom + 4,
      innerHeight - fontPicker.offsetHeight - 4,
    ))}px`;
  }

  function chooseFont(family) {
    fontPicker.hidePopover();
    changeStyle('font', family);
    renderStyle();
  }

  function renderFontOptions() {
    const query = fontSearch.value.trim();
    const folded = query.toLocaleLowerCase();
    const all = [...new Set([style.font, ...fontFamilies].filter(Boolean))];
    const families = all.filter(family => family.toLocaleLowerCase().includes(folded));
    const options = document.createDocumentFragment();
    function add(family, text) {
      const option = document.createElement('button');
      option.type = 'button';
      option.textContent = text;
      option.setAttribute('aria-pressed', String(style.font === family));
      option.addEventListener('click', () => chooseFont(family));
      options.append(option);
    }
    if (!query) add(null, '系统默认');
    for (const family of families) add(family, family);
    if (query && !families.length) add(query, `使用「${query}」`);
    fontOptions.replaceChildren(options);
    placeFontPicker();
  }

  font.addEventListener('click', () => {
    if (fontRequest) return;
    fontRequest = (async () => {
      let names = [];
      if (typeof window.queryLocalFonts === 'function') {
        try {
          names = (await window.queryLocalFonts()).map(record => record.family);
        } catch { /* Recover with the desktop's font list. */ }
      }
      if (!names.length && typeof host.getFonts === 'function') {
        names = await call('getFonts') || [];
      }
      fontFamilies = [...new Set(names.filter(name => typeof name === 'string' && name.trim()))]
        .sort((a, b) => a.localeCompare(b));
      if (fontPicker.matches(':popover-open')) renderFontOptions();
    })();
  });
  fontPicker.addEventListener('toggle', event => {
    if (event.newState !== 'open') return;
    fontSearch.value = '';
    renderFontOptions();
    fontSearch.focus();
  });
  fontSearch.addEventListener('input', renderFontOptions);
  fontPicker.addEventListener('keydown', event => {
    if (!['ArrowDown', 'ArrowUp', 'Enter'].includes(event.key)) return;
    const options = [...fontOptions.querySelectorAll('button')];
    if (!options.length) return;
    if (event.key === 'Enter') {
      if (event.target === fontSearch) {
        event.preventDefault();
        options[0].click();
      }
      return;
    }
    event.preventDefault();
    const index = options.indexOf(document.activeElement);
    if (event.key === 'ArrowUp' && index === 0) fontSearch.focus();
    else options[index < 0
      ? (event.key === 'ArrowDown' ? 0 : options.length - 1)
      : Math.min(options.length - 1, index + (event.key === 'ArrowDown' ? 1 : -1))]?.focus();
  });
  window.addEventListener('resize', () => {
    if (fontPicker.matches(':popover-open')) placeFontPicker();
  });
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

  document.querySelector('[data-action="copy"]').addEventListener('click', () => void call('copySource'));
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
        showSkinControls(active);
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
      case 'language':
        showLanguage(item.lang ?? payload);
        break;
      case 'inputs':
        selectDevice(item);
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
    }
  };
}
