export function drawCaptionControls(canvas, visible, locked) {
  canvas.hidden = !visible;
  if (!visible) return;

  const { width, height } = canvas.getBoundingClientRect();
  const inset = 8;
  const innerWidth = width - 2 * inset;
  const innerHeight = height - 2 * inset;
  if (innerWidth <= 0 || innerHeight <= 0) return;
  const radius = Math.min(34, innerWidth / 2, innerHeight / 2);

  const scale = window.devicePixelRatio || 1;
  const pixelsWide = Math.round(width * scale);
  const pixelsHigh = Math.round(height * scale);
  if (canvas.width !== pixelsWide) canvas.width = pixelsWide;
  if (canvas.height !== pixelsHigh) canvas.height = pixelsHigh;
  const context = canvas.getContext('2d', { alpha: true });
  context.setTransform(1, 0, 0, 1, 0, 0);
  context.clearRect(0, 0, pixelsWide, pixelsHigh);
  context.setTransform(scale, 0, 0, scale, 0, 0);
  context.lineCap = 'round';
  context.lineJoin = 'round';
  context.beginPath();
  context.roundRect(inset, inset, innerWidth, innerHeight, radius);
  context.setLineDash([11, 9]);
  context.lineDashOffset = 2;
  context.strokeStyle = '#191721';
  context.lineWidth = 5;
  context.stroke();
  context.strokeStyle = '#fff7df';
  context.lineWidth = 2;
  context.stroke();

  if (locked) return;
  // 圆点落在右下圆角圆弧的中点，圆心与边框路径重合。
  const corner = inset + radius * (1 - Math.SQRT1_2);
  context.setLineDash([]);
  context.beginPath();
  context.arc(width - corner, height - corner, 11, 0, Math.PI * 2);
  context.fillStyle = '#3687ff';
  context.fill();
  context.strokeStyle = '#191721';
  context.lineWidth = 2.5;
  context.stroke();
}
