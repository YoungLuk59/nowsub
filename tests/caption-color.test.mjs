import assert from 'node:assert/strict';
import { test } from 'node:test';
import { parseCaptionColor } from '../web/protocol.mjs';

test('normalizes caption color inputs for the style protocol', () => {
  for (const [input, expected] of [
    ['#ABC', '#aabbcc'], ['ff00aA', '#ff00aa'], ['rgb(12, 34, 255)', '#0c22ff'],
    ['0,128,255', '#0080ff'], [' #000000 ', '#000000'],
  ]) {
    assert.equal(parseCaptionColor(input), expected);
  }
});

test('rejects malformed channels, alpha colors and unsupported names', () => {
  for (const input of ['rgb(256,0,0)', 'rgb(-1,0,0)', 'rgb(1,2,3', '1,2,3)',
    'rgba(1,2,3,.5)', '#abcd', '#12345678', 'red', '']) {
    assert.equal(parseCaptionColor(input), null, input);
  }
});
