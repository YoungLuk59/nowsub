export function mountSkins(host, call) {
  const list = document.querySelector('#skin-list');
  const fields = document.querySelector('#skin-fields');
  const importButton = document.querySelector('#import-skin');
  let selected;
  let layout;

  const builtin = { id: 'default', name: '默认字幕', author: { name: 'NowSub' }, version: '1.0.0', settings: [] };
  importButton.disabled = typeof host.importSkin !== 'function';
  importButton.addEventListener('click', () => void call('importSkin'));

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
      list.replaceChildren();
      for (const skin of skins) {
        const card = document.createElement('article');
        card.className = 'skin-card';
        card.toggleAttribute('data-active', skin.id === active.id);
        const cover = document.createElement(skin.cover ? 'img' : 'div');
        cover.className = 'skin-cover';
        if (skin.cover) {
          cover.src = skin.cover;
          cover.alt = '';
          cover.draggable = false;
        } else cover.textContent = '实时字幕';
        const meta = document.createElement('div');
        meta.className = 'skin-meta';
        const isActive = skin.id === active.id;
        const name = document.createElement(isActive ? 'strong' : 'button');
        name.textContent = skin.name;
        if (!isActive) {
          name.type = 'button';
          name.className = 'skin-name';
          name.addEventListener('click', () => void call('selectSkin', skin.id));
          card.addEventListener('click', event => {
            if (!event.target.closest('button, a')) void call('selectSkin', skin.id);
          });
        }
        const detail = document.createElement('small');
        const subtitle = `${skin.author?.name || 'NowSub'} · v${skin.version}`;
        if (skin.link && typeof host.openSkinLink === 'function') {
          const link = document.createElement('a');
          link.href = skin.link;
          link.textContent = subtitle;
          link.addEventListener('click', event => { event.preventDefault(); void call('openSkinLink', skin.id); });
          detail.append(link);
        } else detail.textContent = subtitle;
        meta.append(name, detail);
        const remove = document.createElement('button');
        remove.type = 'button';
        remove.textContent = '卸载';
        remove.disabled = isActive || skin.id === 'default' || typeof host.uninstallSkin !== 'function';
        remove.addEventListener('click', () => void call('uninstallSkin', skin.id));
        card.append(cover, meta, remove);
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
  }
  render();
  return render;
}
