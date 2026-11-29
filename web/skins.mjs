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
    label.append(field.label);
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
        } else cover.textContent = '实时字幕';
        const meta = document.createElement('div');
        const name = document.createElement('strong');
        name.textContent = skin.name;
        const detail = document.createElement('small');
        detail.textContent = `${skin.author?.name || 'NowSub'} · v${skin.version}`;
        meta.append(name, detail);
        if (skin.link && typeof host.openSkinLink === 'function') {
          const link = document.createElement('a');
          link.href = skin.link;
          link.textContent = '链接';
          link.addEventListener('click', event => { event.preventDefault(); void call('openSkinLink', skin.id); });
          meta.append(link);
        }
        const choose = document.createElement('button');
        choose.type = 'button';
        choose.textContent = skin.id === active.id ? '使用中' : '使用';
        choose.disabled = skin.id === active.id;
        choose.addEventListener('click', () => void call('selectSkin', skin.id));
        card.append(cover, meta, choose);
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
        else if (value !== undefined) input.value = value;
      }
    }
  }
  render();
  return render;
}
