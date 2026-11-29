// Windows endpoint names often end with the adapter name in parentheses.
function splitDeviceName(name) {
  const pairs = { ')': '(', '）': '（' };
  const closings = [];
  for (let index = name.length - 1; index >= 0; index--) {
    const char = name[index];
    if (pairs[char]) closings.push(pairs[char]);
    else if (char === closings.at(-1)) {
      closings.pop();
      if (closings.length) continue;
      const title = name.slice(0, index).trimEnd();
      const detail = name.slice(index + 1, -1).trim();
      if (title && detail) return [title, detail];
    }
    if (!closings.length) break;
  }
  return [name, ''];
}

export function mountInputDevices(row, t, call) {
  const trigger = row.querySelector('#input-device');
  const currentName = row.querySelector('#input-device-name');
  const currentDetail = row.querySelector('#input-device-detail');
  const menu = row.querySelector('#input-device-menu');
  const options = menu.querySelector('.input-device-options');
  const apply = menu.querySelector('button');
  const status = menu.querySelector('output');
  const isOpen = () => menu.matches(':popover-open');
  let devices = [];
  let active;
  let pending;
  let timer;
  let placeholder = 'readingDevices';

  function labels(entry) {
    if (entry?.name == null) return [t('systemDefault', '系统默认'), ''];
    const [name, detail] = splitDeviceName(entry.name.trimEnd());
    if (!entry.id.startsWith('loopback:')) return [name, detail];
    const loopback = t('outputLoopback', '输出回环');
    return [name, detail ? `${loopback} · ${detail}` : loopback];
  }

  function setText(name, detail, [title, subtitle]) {
    name.textContent = title;
    detail.textContent = subtitle;
    detail.hidden = !subtitle;
  }

  function renderOptions(selected = active?.id ?? devices[0]?.id) {
    const focused = options.contains(document.activeElement);
    options.replaceChildren(...devices.map(entry => {
      const label = document.createElement('label');
      const input = document.createElement('input');
      const text = document.createElement('span');
      const name = document.createElement('span');
      const detail = document.createElement('small');
      input.type = 'radio';
      input.name = 'input-device-choice';
      input.value = entry.id;
      input.checked = entry.id === selected;
      text.className = 'input-device-text';
      text.append(name, detail);
      setText(name, detail, labels(entry));
      label.title = [name.textContent, detail.textContent].filter(Boolean).join(' · ');
      label.append(input, text);
      return label;
    }));
    if (focused) options.querySelector('input:checked')?.focus({ preventScroll: true });
  }

  function renderTrigger() {
    const entry = active ?? devices[0];
    if (entry) {
      currentName.removeAttribute('data-i18n');
      setText(currentName, currentDetail, labels(entry));
    } else {
      currentName.dataset.i18n = placeholder;
      const fallbacks = { readingDevices: '读取设备中…', deviceError: '无法读取设备', upstreamAudio: '由上游提供音频' };
      setText(currentName, currentDetail, [t(placeholder, fallbacks[placeholder]), '']);
    }
    trigger.title = [currentName.textContent, currentDetail.textContent].filter(Boolean).join(' · ');
  }

  function close() {
    if (isOpen()) menu.hidePopover();
  }

  function finish(success) {
    pending = undefined;
    clearTimeout(timer);
    apply.removeAttribute('aria-disabled');
    if (success) {
      if (isOpen()) {
        close();
        trigger.focus();
      }
    } else {
      status.value = t('cannotSelectInput', '无法选择此输入。');
      status.title = status.value;
    }
  }

  trigger.addEventListener('click', () => {
    if (isOpen()) {
      close();
      return;
    }
    status.value = status.title = '';
    renderOptions(pending ?? active?.id);
    const anchor = trigger.getBoundingClientRect();
    const below = innerHeight - anchor.bottom - 9;
    const above = anchor.top - 9;
    const openBelow = below >= Math.min(300, above);
    menu.style.width = `${anchor.width}px`;
    menu.style.left = `${anchor.left}px`;
    menu.style.maxHeight = `${Math.min(320, openBelow ? below : above)}px`;
    menu.style.top = openBelow ? `${anchor.bottom + 5}px` : 'auto';
    menu.style.bottom = openBelow ? 'auto' : `${innerHeight - anchor.top + 5}px`;
    menu.showPopover({ source: trigger });
    const choice = options.querySelector('input:checked') ?? options.querySelector('input');
    choice?.focus({ preventScroll: true });
    choice?.parentElement.scrollIntoView({ block: 'nearest' });
  });
  menu.addEventListener('toggle', () => trigger.setAttribute('aria-expanded', String(isOpen())));
  row.closest('.settings-content').addEventListener('scroll', close, { passive: true });
  window.addEventListener('resize', close);
  options.addEventListener('change', () => { status.value = status.title = ''; });

  menu.addEventListener('submit', async event => {
    event.preventDefault();
    const selected = options.querySelector('input:checked')?.value;
    if (!selected || pending) return;
    if (selected === active?.id) {
      finish(true);
      return;
    }
    pending = selected;
    apply.setAttribute('aria-disabled', 'true');
    timer = setTimeout(() => finish(false), 5000);
    if (await call('setInput', selected) === undefined && pending === selected) finish(false);
  });

  return {
    update(item) {
      const next = Array.isArray(item.devices) ? item.devices.filter(entry => typeof entry?.id === 'string') : [];
      if (item.error && !next.length && devices.length) {
        if (pending) finish(false);
        return;
      }
      devices = item.selectable === false ? [] : next;
      active = devices.find(entry => entry.id === item.active)
        ?? devices.find(entry => entry.name != null && !entry.id.startsWith('loopback:') && entry.name === item.active);
      trigger.disabled = !devices.length;
      placeholder = item.error ? 'deviceError' : 'upstreamAudio';
      renderTrigger();
      if (pending && item.error) finish(false);
      else if (pending && active?.id === pending) finish(true);
      if (trigger.disabled) close();
      else if (isOpen()) renderOptions(options.querySelector('input:checked')?.value ?? active?.id);
    },
    updateNames() {
      renderTrigger();
      if (isOpen()) renderOptions(options.querySelector('input:checked')?.value);
    }
  };
}
