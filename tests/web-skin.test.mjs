import assert from 'node:assert/strict';
import test from 'node:test';
import { mountWebSkin } from '../web/web-skin.mjs';

test('web skin receives the latest captions and stops receiving them after a switch', () => {
  const frames = [];
  const container = {
    dataset: {},
    prepend: frame => frames.push(frame),
  };
  const documentBeforeTest = globalThis.document;
  globalThis.document = {
    createElement(name) {
      assert.equal(name, 'iframe');
      return {
        messages: [],
        attributes: {},
        setAttribute(key, value) { this.attributes[key] = value; },
        addEventListener(type, callback) { this[type] = callback; },
        remove() { this.removed = true; },
        get contentWindow() {
          return { postMessage: (...message) => this.messages.push(message) };
        },
      };
    },
  };
  try {
    const update = mountWebSkin(container);
    const first = `https://skins.nowsub.invalid/${'a'.repeat(64)}/web/index.html`;
    const second = `https://skins.nowsub.invalid/${'b'.repeat(64)}/web/index.html`;
    const caption = { lines: ['字幕', 'Captions'], lang: 'zh', final: true, sequence: 2 };
    assert.equal(update('https://example.com/skin.html', caption), false);
    assert.equal(frames.length, 0);
    assert.equal(update(first, { lines: ['字'], sequence: 1 }), false);
    assert.equal(update(first, caption), false);
    assert.equal(frames.length, 1);
    assert.equal(frames[0].attributes.sandbox, 'allow-scripts');
    frames[0].load();
    assert.deepEqual(frames[0].messages, [[{ type: 'nowsub:caption', version: 1, ...caption }, '*']]);
    assert.ok(Object.hasOwn(container.dataset, 'webSkin'));
    assert.equal(update(first, { lines: [] }), true);
    assert.deepEqual(frames[0].messages.at(-1)[0].lines, []);
    assert.equal(update(second, caption), false);
    assert.ok(frames[0].removed);
    frames[0].load();
    assert.equal(frames[0].messages.length, 2);
    assert.equal(update(null, caption), false);
    frames[1].load();
    assert.ok(frames[1].removed);
    assert.deepEqual(frames[1].messages, []);
    assert.equal(Object.hasOwn(container.dataset, 'webSkin'), false);
  } finally {
    globalThis.document = documentBeforeTest;
  }
});
