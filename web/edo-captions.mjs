const subscribe = 'edo.captions.subscribe.v1';
const fallbackDelay = 400;

export function connectCaptionFeed(bridge, required, receive, connectLocal) {
  if (typeof bridge?.postMessage !== 'function' || typeof bridge.addEventListener !== 'function') {
    if (!required) connectLocal(receive);
    return;
  }

  let usingEdo = false;
  let stopLocal;
  const startLocal = () => {
    if (!usingEdo && !required) {
      stopLocal = connectLocal(message => {
        if (!usingEdo) receive(message);
      });
    }
  };
  const fallback = required ? undefined : setTimeout(startLocal, fallbackDelay);

  function onMessage({ data }) {
    if (data?.type !== 'edo.captions' || data.version !== 1 || !Array.isArray(data.messages)) return;
    if (!usingEdo) {
      usingEdo = true;
      clearTimeout(fallback);
      if (stopLocal) {
        stopLocal();
        receive({ type: 'caption', data: { text: '' } });
        receive({ type: 'style' }, true);
      }
    }
    for (const message of data.messages) {
      if (message?.type === 'caption' || message?.type === 'style') receive(message, true);
    }
  }

  bridge.addEventListener('message', onMessage);
  try {
    bridge.postMessage(subscribe);
  } catch {
    clearTimeout(fallback);
    bridge.removeEventListener('message', onMessage);
    startLocal();
  }
}
