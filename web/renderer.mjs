import { balancedLines } from './balanced-lines.mjs';

const maxLines = 3;
const words = segmenter('word');
const graphemes = segmenter('grapheme');

function segmenter(granularity) {
  return typeof Intl.Segmenter === 'function' ? new Intl.Segmenter(undefined, { granularity }) : null;
}

function segments(text, engine) {
  return engine ? Array.from(engine.segment(text), item => item.segment) : Array.from(text);
}

function measureSpaced(context, text, spacing) {
  if ('letterSpacing' in context || !spacing) return context.measureText(text).width;
  const glyphs = segments(text, graphemes);
  return glyphs.reduce((sum, glyph) => sum + context.measureText(glyph).width, 0)
    + Math.max(0, glyphs.length - 1) * spacing;
}

function paintLine(context, text, x, y, limit, stroke, spacing) {
  if ('letterSpacing' in context || !spacing) {
    if (stroke) context.strokeText(text, x, y, limit);
    context.fillText(text, x, y, limit);
    return;
  }
  // 旧版 OBS 浏览器的 Canvas 没有 letterSpacing，用字素簇处理额外间距。
  const glyphs = segments(text, graphemes);
  const width = measureSpaced(context, text, spacing);
  const scale = width > limit ? limit / width : 1;
  let offset = x - width * scale / 2;
  for (const glyph of glyphs) {
    const glyphWidth = context.measureText(glyph).width;
    const center = offset + glyphWidth * scale / 2;
    if (stroke) context.strokeText(glyph, center, y, glyphWidth * scale);
    context.fillText(glyph, center, y, glyphWidth * scale);
    offset += (glyphWidth + spacing) * scale;
  }
}

export function wrapCaption(text, limit, measure) {
  const lines = [];
  for (const paragraph of text.split(/\r?\n/u)) {
    const balanced = balancedLines(paragraph, limit, maxLines - lines.length, measure);
    if (balanced) {
      lines.push(...balanced);
      continue;
    }
    let line = '';
    const pieces = segments(paragraph, words).flatMap(word =>
      /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}]/u.test(word)
        ? segments(word, graphemes) : [word]);
    for (const word of pieces) {
      if (line && measure(line + word) > limit) {
        lines.push(line.trimEnd());
        line = '';
      }
      const next = line ? word : word.trimStart();
      if (measure(next) <= limit) {
        line += next;
        continue;
      }
      for (const glyph of segments(next, graphemes)) {
        if (line && measure(line + glyph) > limit) {
          lines.push(line.trimEnd());
          line = '';
        }
        line += glyph;
      }
    }
    lines.push(line.trimEnd());
  }
  if (lines.length > maxLines) {
    const last = segments(lines[maxLines - 1], graphemes);
    while (last.length && measure(last.join('') + '…') > limit) last.pop();
    lines.length = maxLines;
    lines[maxLines - 1] = last.join('').trimEnd() + '…';
  }
  return lines;
}

function initializeGl(canvas) {
  const gl = canvas.getContext('webgl2', {
    alpha: true, premultipliedAlpha: true, antialias: false, depth: false, stencil: false,
    powerPreference: 'low-power',
  });
  if (!gl || gl.isContextLost()) return null;
  const program = gl.createProgram();
  const texture = gl.createTexture();
  const shaders = [];
  try {
    for (const [type, source] of [
      [gl.VERTEX_SHADER, `#version 300 es
        out vec2 uv;
        void main() {
          const vec2 vertices[3] = vec2[3](vec2(-1., -1.), vec2(3., -1.), vec2(-1., 3.));
          vec2 position = vertices[gl_VertexID];
          uv = (position + 1.) * .5;
          gl_Position = vec4(position, 0., 1.);
        }`],
      [gl.FRAGMENT_SHADER, `#version 300 es
        precision mediump float;
        in vec2 uv;
        uniform sampler2D layer;
        out vec4 color;
        void main() { color = texture(layer, uv); }`],
    ]) {
      const shader = gl.createShader(type);
      if (!shader) throw new Error('WebGL shader allocation failed');
      shaders.push(shader);
      gl.shaderSource(shader, source);
      gl.compileShader(shader);
      if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(shader));
      gl.attachShader(program, shader);
    }
    gl.linkProgram(program);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(program));
    gl.bindTexture(gl.TEXTURE_2D, texture);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    // Canvas 像素上传一次时预乘，直接写入以预乘格式合成的默认帧缓冲。
    gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, true);
    gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, true);
    return { gl, program, texture, limit: gl.getParameter(gl.MAX_TEXTURE_SIZE) };
  } catch {
    gl.deleteProgram(program);
    gl.deleteTexture(texture);
    return null;
  } finally {
    for (const shader of shaders) gl.deleteShader(shader);
  }
}

function resize(canvas, width, height) {
  if (canvas.width !== width) canvas.width = width;
  if (canvas.height !== height) canvas.height = height;
}

export function createRenderer(container, raster = container.querySelector('#raster'), composite = container.querySelector('#composite')) {
  const context = raster.getContext('2d', { alpha: true });
  const shadowMask = document.createElement('canvas');
  const shadowContext = shadowMask.getContext('2d', { alpha: true });
  let backend;
  let previous;
  let initialized = false;
  let imageSource;
  let background;
  let fontSource;
  let fontFace;
  let fontSerial = 0;

  function updateAssets(style) {
    if (imageSource !== style.backgroundImage) {
      imageSource = style.backgroundImage;
      background = null;
      if (imageSource) {
        const image = new Image();
        const source = imageSource;
        image.onload = () => {
          if (source !== imageSource) return;
          background = image;
          draw(...previous);
        };
        image.src = source;
      }
    }
    if (fontSource === style.fontFile) return;
    fontSource = style.fontFile;
    const serial = ++fontSerial;
    if (fontFace) document.fonts.delete(fontFace);
    fontFace = null;
    if (!fontSource || typeof FontFace !== 'function' || !document.fonts) return;
    const face = new FontFace(`NowSubSkin${serial}`, `url(${JSON.stringify(fontSource)})`, { weight: '700' });
    void face.load().then(loaded => {
      if (serial !== fontSerial) return;
      document.fonts.add(loaded);
      fontFace = loaded;
      draw(...previous);
    }).catch(() => { /* The local font will continue to render live captions. */ });
  }

  function present(filled) {
    if (!backend || backend.gl.isContextLost() || raster.width > backend.limit || raster.height > backend.limit) {
      raster.hidden = false;
      composite.hidden = true;
      return;
    }
    const { gl, program, texture } = backend;
    try {
      resize(composite, raster.width, raster.height);
      gl.viewport(0, 0, raster.width, raster.height);
      if (filled) {
        gl.useProgram(program);
        gl.bindTexture(gl.TEXTURE_2D, texture);
        gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, raster);
        gl.drawArrays(gl.TRIANGLES, 0, 3);
      } else {
        gl.clearColor(0, 0, 0, 0);
        gl.clear(gl.COLOR_BUFFER_BIT);
      }
      if (gl.getError() !== gl.NO_ERROR) throw new Error('WebGL caption presentation failed');
      raster.hidden = true;
      composite.hidden = false;
    } catch {
      raster.hidden = false;
      composite.hidden = true;
    }
  }

  function draw(captions, style) {
    previous = [captions, style];
    updateAssets(style);
    const texts = captions.filter(Boolean);
    const { width, height } = container.getBoundingClientRect();
    const dpr = window.devicePixelRatio || 1;
    const pixelsWide = Math.max(1, Math.round(width * dpr));
    const pixelsHigh = Math.max(1, Math.round(height * dpr));
    resize(raster, pixelsWide, pixelsHigh);
    context.setTransform(1, 0, 0, 1, 0, 0);
    context.clearRect(0, 0, pixelsWide, pixelsHigh);
    if (!texts.length || !width || !height) {
      present(false);
      return;
    }

    if (!initialized) {
      initialized = true;
      try { backend = initializeGl(composite); } catch { backend = null; }
    }

    const padding = style.outline / 2 + style.blur * 2 + 6;
    const panelWidth = Math.min(1080, width * .94);
    const limit = Math.max(1, (background ? panelWidth * .65 : Math.min(860, width * .92)) - padding * 2);
    const family = [fontFace?.family, style.font && JSON.stringify(style.font), 'system-ui', 'sans-serif']
      .filter(Boolean).join(', ');
    const layout = scale => texts.map((text, index) => {
      const size = style.size * scale * (index === 0 ? 1 : .72);
      const font = `700 ${size}px ${family}`;
      const spacing = Math.round((style.letterSpacing - 1) * size * 1000) / 1000;
      context.font = font;
      if ('letterSpacing' in context) context.letterSpacing = `${spacing}px`;
      return { font, lines: wrapCaption(text, limit, value => measureSpaced(context, value, spacing)), size, spacing };
    });
    let scale = 1;
    let groups = layout(scale);
    const gap = style.size * .18 * (texts.length - 1);
    const textHeight = () => groups.reduce(
      (total, group) => total + group.size * 1.18 * group.lines.length, gap * scale);
    const totalHeight = textHeight();
    const availableHeight = Math.max(1, background
      ? height * .62 - padding * 2
      : height * .90 - padding * 2 - 32);
    if (totalHeight > availableHeight) {
      scale = availableHeight / totalHeight;
      groups = layout(scale);
    }
    let left = width * .5;
    let baseline = height * .93 - padding;
    if (background) {
      const panelHeight = Math.min(height * .92, Math.max(
        panelWidth * background.naturalHeight / background.naturalWidth,
        (textHeight() + padding * 2) / .70,
      ));
      const panelLeft = (width - panelWidth) / 2;
      const panelTop = height * .96 - panelHeight;
      context.setTransform(dpr, 0, 0, dpr, 0, 0);
      context.drawImage(background, panelLeft, panelTop, panelWidth, panelHeight);
      left = panelLeft + panelWidth * .525;
      baseline = panelTop + panelHeight * .53 + (textHeight() - gap * scale) / 2
        - groups[0].size * .12;
    }
    const paint = (ctx, fill, outline) => {
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      ctx.textAlign = 'center';
      ctx.textBaseline = 'bottom';
      ctx.lineJoin = 'round';
      ctx.strokeStyle = outline;
      ctx.fillStyle = fill;
      let y = baseline;
      for (let groupIndex = groups.length - 1; groupIndex >= 0; groupIndex--) {
        const { font, lines, size, spacing } = groups[groupIndex];
        ctx.font = font;
        if ('letterSpacing' in ctx) ctx.letterSpacing = `${spacing}px`;
        ctx.lineWidth = style.outline * size / style.size;
        for (let i = lines.length - 1; i >= 0; i--) {
          paintLine(ctx, lines[i], left, y, limit, style.outline > 0, spacing);
          y -= size * 1.18;
        }
        y -= gap * scale;
      }
    };

    if (style.shadow > 0) {
      resize(shadowMask, pixelsWide, pixelsHigh);
      shadowContext.setTransform(1, 0, 0, 1, 0, 0);
      shadowContext.clearRect(0, 0, pixelsWide, pixelsHigh);
      paint(shadowContext, '#000', '#000');
      context.save();
      context.globalAlpha = style.shadow / 100;
      if (style.blur > 0) context.filter = `blur(${style.blur * dpr}px)`;
      context.drawImage(shadowMask, 0, style.distance * dpr);
      context.restore();
    }
    paint(context, style.textColor, style.outlineColor);
    present(true);
  }

  composite.addEventListener('webglcontextlost', event => {
    event.preventDefault();
    backend = null;
    raster.hidden = false;
    composite.hidden = true;
  });
  composite.addEventListener('webglcontextrestored', () => {
    try { backend = initializeGl(composite); } catch { backend = null; }
    if (previous) draw(...previous);
  });

  return draw;
}
