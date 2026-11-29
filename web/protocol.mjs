export const defaultStyle = Object.freeze({
  font: null, size: 50, hold: 4, outline: 8, shadow: 55, blur: 5, distance: 3,
  textColor: '#ffffff', outlineColor: '#000000',
});

const limits = {
  size: [12, 150], hold: [.5, 30], outline: [0, 24], shadow: [0, 100],
  blur: [0, 16], distance: [0, 32],
};

export function mergeStyle(current, update) {
  const result = { ...current };
  if (!update || typeof update !== 'object') return result;
  for (const [key, [min, max]] of Object.entries(limits)) {
    if (Number.isFinite(update[key])) result[key] = Math.max(min, Math.min(max, update[key]));
  }
  if (update.font === null || (typeof update.font === 'string' && update.font.length <= 100)) {
    result.font = update.font?.trim() || null;
  }
  for (const key of ['textColor', 'outlineColor']) {
    if (typeof update[key] === 'string' && /^#[a-f\d]{6}$/i.test(update[key])) {
      result[key] = update[key].toLowerCase();
    }
  }
  return result;
}

const portPattern = /^\d{1,5}$/;
function validPort(port) {
  return portPattern.test(port) && Number(port) > 0 && Number(port) <= 65535;
}

export function captionEndpoint(search) {
  const params = new URLSearchParams(search);
  const requestedPort = params.get('port') || '';
  let port = validPort(requestedPort) ? Number(requestedPort) : 45261;
  try {
    const requested = new URL(params.get('api'));
    if (requested.protocol === 'ws:' && ['127.0.0.1', 'localhost', '[::1]'].includes(requested.hostname)
        && requested.pathname === '/v1/captions' && !requested.username && !requested.password
        && !requested.search && !requested.hash) {
      port = Number(requested.port || '80');
      if (!validPort(String(port))) port = 45261;
    }
  } catch { /* 端口参数可独立使用。 */ }
  return `ws://127.0.0.1:${port}/v1/captions`;
}

export function captionText(data) {
  const translation = data?.translation?.text;
  const text = typeof translation === 'string' && translation.trim() ? translation : data?.text;
  return typeof text === 'string' ? text.trim().slice(0, 4096) : '';
}
