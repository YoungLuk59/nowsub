export function mountSkins(host, call, t, named) {
  const list = document.querySelector('#skin-list');
  const fields = document.querySelector('#skin-fields');
  const importButton = document.querySelector('#import-skin');
  const menu = document.querySelector('#skin-menu');
  const source = menu.querySelector('[data-skin-command="openSkinLink"]');
  const reset = menu.querySelector('[data-skin-command="resetSkinStyle"]');
  const uninstall = menu.querySelector('[data-skin-command="uninstallSkin"]');
  let targetId;
  let selected;
  let cards = new Map();
  let layout;

  for (const action of [source, reset, uninstall]) {
    action.addEventListener('click', () => {
      menu.hidePopover();
      void call(action.dataset.skinCommand, targetId);
    });
  }

  function openMenu(event, card, skin, isActive) {
    event.preventDefault();
    event.stopPropagation();
    targetId = skin.id;
    updateMenuName();
    source.disabled = !skin.link || typeof host.openSkinLink !== 'function';
    reset.disabled = typeof host.resetSkinStyle !== 'function';
    uninstall.disabled = isActive || skin.id === 'default' || typeof host.uninstallSkin !== 'function';
    if (!menu.matches(':popover-open')) menu.showPopover();
    const anchor = card.getBoundingClientRect();
    const x = event.clientX || anchor.left + 12;
    const y = event.clientY || anchor.top + 12;
    menu.style.left = `${Math.max(4, Math.min(x, innerWidth - menu.offsetWidth - 4))}px`;
    menu.style.top = `${Math.max(4, Math.min(y, innerHeight - menu.offsetHeight - 4))}px`;
    menu.querySelector('button:not(:disabled)')?.focus();
  }

  const builtin = { id: 'default', name: '默认字幕', author: { name: 'NowSub' }, version: '1.0.0', settings: [] };
  importButton.disabled = typeof host.importSkin !== 'function';
  importButton.addEventListener('click', () => void call('importSkin'));

  function updateMenuName() {
    const name = cards.get(targetId)?.name.textContent;
    menu.setAttribute('aria-label', name
      ? named('namedSkinActions', '{name}的操作', name) : t('skinActions', '皮肤操作'));
  }

  function updateNames() {
    for (const { cover } of cards.values()) {
      if (cover.tagName !== 'IMG') cover.textContent = t('captions', '实时字幕');
    }
    if (menu.matches(':popover-open')) updateMenuName();
  }

  function buildControl(field, saved) {
    const label = document.createElement('label');
    const name = document.createElement('span');
    name.textContent = field.label;
    label.append(name);
    const input = document.createElement(field.type === 'select' ? 'select' : 'input');
    if (field.type === 'select') {
      for (const option of field.options) input.append(new Option(option.label, option.value));
    } else {
      input.type = field.type === 'toggle' ? 'checkbox' : field.type;
    }
    if (field.type === 'range') {
      input.min = field.min;
      input.max = field.max;
      input.step = field.step;
      input.defaultValue = field.default;
    }
    if (input.type === 'checkbox') {
      label.className = 'setting-switch';
      const track = document.createElement('span');
      track.className = 'switch-track';
      track.setAttribute('aria-hidden', 'true');
      input.checked = Boolean(saved);
      label.append(input, track);
    } else {
      if (field.type === 'text') {
        input.placeholder = field.placeholder || field.label;
        input.maxLength = 100;
      }
      input.value = saved ?? '';
      label.append(input);
      if (field.type === 'range') {
        label.className = 'range-row';
        const output = document.createElement('output');
        const update = () => { output.value = input.value; };
        const width = Math.max(3, String(field.min).length, String(field.max).length, input.value.length);
        output.style.setProperty('--range-value-width', `${width}ch`);
        input.addEventListener('input', update);
        label.append(output);
        update();
      }
    }
    input.dataset.skinKey = field.key;
    input.addEventListener('change', () => {
      const value = input.type === 'checkbox' ? input.checked : input.type === 'range' ? Number(input.value) : input.value;
      void call('setSkinValues', { [field.key]: value });
    });
    return label;
  }

  function render(state = {}) {
    const skins = Array.isArray(state.items) && state.items.length ? state.items : [builtin];
    const active = skins.find(skin => skin.id === state.active) || skins[0];
    const currentLayout = JSON.stringify(skins.map(({ id, version }) => [id, version]));
    if (layout !== currentLayout || selected !== active.id) {
      if (menu.matches(':popover-open')) menu.hidePopover();
      list.replaceChildren();
      cards = new Map();
      for (const skin of skins) {
        const card = document.createElement('button');
        card.type = 'button';
        card.className = 'skin-card';
        card.toggleAttribute('data-active', skin.id === active.id);
        const cover = document.createElement(skin.cover ? 'img' : 'span');
        cover.className = 'skin-cover';
        if (skin.cover) {
          cover.src = skin.cover;
          cover.alt = '';
          cover.draggable = false;
        }
        const meta = document.createElement('span');
        meta.className = 'skin-meta';
        const isActive = skin.id === active.id;
        const name = document.createElement('strong');
        cards.set(skin.id, { name, cover });
        card.setAttribute('aria-pressed', String(isActive));
        card.setAttribute('aria-haspopup', 'true');
        card.addEventListener('click', () => {
          if (!isActive) void call('selectSkin', skin.id);
        });
        const detail = document.createElement('small');
        detail.textContent = `${skin.author?.name || 'NowSub'} · v${skin.version}`;
        meta.append(name, detail);
        card.addEventListener('contextmenu', event => openMenu(event, card, skin, isActive));
        card.addEventListener('keydown', event => {
          if (event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10')) {
            openMenu(event, card, skin, isActive);
          }
        });
        card.append(cover, meta);
        list.append(card);
      }
      fields.replaceChildren(...(active.settings || []).map(field =>
        buildControl(field, state.values?.[field.key] ?? field.default)));
      fields.hidden = !fields.childElementCount;
      selected = active.id;
      layout = currentLayout;
    } else {
      for (const input of fields.querySelectorAll('[data-skin-key]')) {
        if (input === document.activeElement) continue;
        const value = state.values?.[input.dataset.skinKey];
        if (input.type === 'checkbox' && typeof value === 'boolean') input.checked = value;
        else if (value !== undefined) {
          input.value = value;
          const output = input.parentElement.querySelector('output');
          if (output) output.value = input.value;
        }
      }
    }
    for (const skin of skins) {
      cards.get(skin.id).name.textContent = skin.displayName ?? skin.name;
    }
    updateNames();
  }
  render();
  return { render, updateNames };
}
