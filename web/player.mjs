const canvas = document.querySelector('canvas');
const context = canvas.getContext('2d', { alpha: true });
const token = new URLSearchParams(location.hash.slice(1)).get('token');
const port = new URLSearchParams(location.search).get('port') || '45262';
const valid = /^[a-f\d]{32}$/i.test(token || '') && /^\d{1,5}$/.test(port) && Number(port) >= 1 && Number(port) <= 65535;
const endpoint = `127.0.0.1:${Number(port)}`;
const shadowTravel = 32; // Extra bottom padding reserved in each native caption frame.
let image, socket, retry, permission;
let revision = 0;
let starting = false;
let closed = false;

function draw() {
  const scale = window.devicePixelRatio || 1;
  const width = Math.round(canvas.clientWidth * scale);
  const height = Math.round(canvas.clientHeight * scale);
  if (canvas.width !== width) canvas.width = width;
  if (canvas.height !== height) canvas.height = height;
  context.clearRect(0, 0, width, height);
  if (!image || !width || !height) return;

  const fit = Math.min(scale, width * .92 / image.width, height * .93 / image.height);
  const imageWidth = Math.round(image.width * fit);
  const imageHeight = Math.round(image.height * fit);
  const x = Math.round((width - imageWidth) / 2);
  const y = Math.round(height * .93) - imageHeight + Math.round(shadowTravel * fit);
  context.drawImage(image, x, y, imageWidth, imageHeight);
}

function show(next) {
  image?.close();
  image = next;
  draw();
}

async function receive(event) {
  const version = ++revision;
  if (!event.data.size) { show(null); return; }
  try {
    const frame = await createImageBitmap(new Blob([event.data], { type: 'image/png' }));
    if (version === revision) show(frame);
    else frame.close();
  } catch {
    if (version === revision) show(null);
  }
}

async function start(gesture = false) {
  if (!valid || closed || socket || starting) return;
  starting = true;
  clearTimeout(retry);
  try {
    if (permission === undefined) {
      try {
        permission = await navigator.permissions.query({ name: 'loopback-network' });
        permission.addEventListener('change', () => { if (permission.state === 'granted') start(); });
      } catch { permission = null; }
    }
    if (permission && permission.state !== 'granted') {
      if (!gesture || permission.state === 'denied') return;
      const response = await fetch(`http://${endpoint}/ready`, { mode: 'cors', targetAddressSpace: 'loopback' });
      if (!response.ok) return;
    }
    if (closed) return;
    socket = new WebSocket(`ws://${endpoint}/frames?token=${token}`);
    socket.binaryType = 'blob';
    socket.addEventListener('message', receive);
    socket.addEventListener('close', () => {
      socket = null;
      ++revision;
      show(null);
      if (!closed) retry = setTimeout(start, 1500);
    });
  } catch {
    if (!closed && (!permission || permission.state === 'granted')) retry = setTimeout(start, 1500);
  } finally { starting = false; }
}

window.addEventListener('resize', draw);
window.addEventListener('pointerdown', () => start(true));
window.addEventListener('keydown', () => start(true));
window.addEventListener('pagehide', () => {
  closed = true;
  clearTimeout(retry);
  ++revision;
  socket?.close();
  show(null);
});
draw();
start();
