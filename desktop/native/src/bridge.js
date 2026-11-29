(() => {
  if (window !== window.top || location.origin !== "https://app.nowsub.invalid") return;
  const pending = new Map();
  const listeners = new Set();
  let count = 0;
  chrome.webview.addEventListener("message", ({data: msg}) => {
    if (msg?.kind === "event") {
      for (const listener of listeners) listener(msg.data);
    } else if (msg?.kind === "reply") {
      const call = pending.get(msg.id);
      if (!call) return;
      pending.delete(msg.id);
      if (msg.error) call.reject(new Error(msg.error));
      else call.resolve(msg.data);
    }
  });
  const call = (method, arg = null) => new Promise((resolve, reject) => {
    const id = ++count;
    pending.set(id, {resolve, reject});
    chrome.webview.postMessage({id, method, arg});
  });
  const subscribe = (fn) => {
    if (typeof fn !== "function") throw new TypeError("listener");
    listeners.add(fn);
    return () => listeners.delete(fn);
  };
  Object.defineProperty(window, "nowsub", {value: Object.freeze({
    subscribe, getState: () => call("getState"), getFonts: () => call("getFonts"),
    setStyle: value => call("setStyle", value), setLanguage: value => call("setLanguage", value),
    getInputs: () => call("getInputs"), setInput: value => call("setInput", value),
    setTranslation: value => call("setTranslation", value), copySource: () => call("copySource"),
    setWindow: value => call("setWindow", value),
    importSkin: () => call("importSkin"),
    selectSkin: id => call("selectSkin", id),
    openSkinLink: id => call("openSkinLink", id),
    setSkinValues: values => call("setSkinValues", values),
    skin: Object.freeze({
      get: () => call("getSkinState"),
      set: values => call("setSkinValues", values),
      subscribe: fn => subscribe(event => { if (event.type === "skins") fn(event.data); }),
    }),
    openApiDocs: () => call("openApiDocs"), hideWindow: () => call("hideWindow"),
    showSettings: () => call("showSettings"), moveWindow: () => call("moveWindow")
  })});
})();
