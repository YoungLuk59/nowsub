const steps = {
  'caption-row-gap': 1,
  'caption-outline-width': 1,
  'letter-spacing': .1,
  'line-height': .01,
  hold: .1,
  'caption-previous-size': 1,
  'caption-current-size': 1,
};

export function wheelValue(value, direction, step, min, max) {
  return Math.max(min, Math.min(max, Number((value + direction * step).toFixed(6))));
}

export function mountRangeWheel(root) {
  for (const range of root.querySelectorAll('input[type="range"]')) {
    const id = range.id.replace(/^smart-/, '');
    const position = id.match(/^caption-(history|current)-position$/);
    const step = position ? 1 : steps[id];
    if (!step) continue;
    const prefix = range.id.startsWith('smart-') ? 'smart-' : '';
    const target = position ? root.querySelector(`#${prefix}caption-${position[1]}-offset-px`) : range;
    if (!target) continue;
    range.addEventListener('wheel', event => {
      // Leave browser zoom and horizontal scrolling available.
      if (range.disabled || target.disabled || event.ctrlKey || event.metaKey || !event.deltaY) return;
      event.preventDefault();
      const value = wheelValue(target.valueAsNumber || 0, event.deltaY < 0 ? 1 : -1,
        step, Number(target.min), Number(target.max));
      if (value === target.valueAsNumber) return;
      target.valueAsNumber = value;
      target.dispatchEvent(new Event('input', {bubbles: true}));
      target.dispatchEvent(new Event('change', {bubbles: true}));
    }, {passive: false});
  }
}
