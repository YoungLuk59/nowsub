import assert from 'node:assert/strict';
import { setTimeout } from 'node:timers/promises';
import { test } from 'node:test';
import { connectCaptionFeed } from '../web/edo-captions.mjs';

class Bridge extends EventTarget {
  requests = [];

  postMessage(request) {
    this.requests.push(request);
  }

  deliver(messages, version = 1) {
    this.dispatchEvent(new MessageEvent('message', {
      data: { type: 'edo.captions', version, messages },
    }));
  }
}

const empty = { type: 'caption', data: { text: '' } };
const caption = { type: 'caption', data: { text: '对端字幕' } };
const style = { type: 'style', data: { hold: 3 } };

test('a managed Edo widget waits for its role even without an active input', async () => {
  const bridge = new Bridge();
  const received = [];
  const local = () => assert.fail('Managed Edo widgets must not read local NowSub');
  connectCaptionFeed(bridge, true, (...args) => received.push(args), local);
  assert.deepEqual(bridge.requests, ['edo.captions.subscribe.v1']);
  await setTimeout(450);
  bridge.deliver([]);
  bridge.deliver([style, caption]);
  bridge.deliver([empty]);
  assert.deepEqual(received, [[style, true], [caption, true], [empty, true]]);
  connectCaptionFeed(undefined, true, () => {}, local);
});

test('an empty Edo acknowledgement wins over direct NowSub before any caption arrives', async () => {
  const bridge = new Bridge();
  connectCaptionFeed(bridge, false, () => {}, () => assert.fail('Edo already accepted the subscription'));
  bridge.deliver([]);
  await setTimeout(450);
});

test('a late Edo acknowledgement clears local state and blocks in-flight local frames', async () => {
  const bridge = new Bridge();
  const received = [];
  let stopped = false;
  let sendLocal;
  connectCaptionFeed(bridge, false, (...args) => received.push(args), receive => {
    sendLocal = receive;
    return () => { stopped = true; };
  });
  bridge.deliver([], 2);
  await setTimeout(450);
  const localStyle = { type: 'style', data: { size: 65 } };
  sendLocal(localStyle);
  bridge.deliver([]);
  assert.equal(stopped, true);
  bridge.deliver([caption, { type: 'unrelated' }]);
  sendLocal({ type: 'caption', data: { text: '本机字幕' } });
  assert.deepEqual(received, [[localStyle], [empty], [{ type: 'style' }, true], [caption, true]]);
});

test('OBS and ordinary browsers connect directly without an Edo bridge', () => {
  const receive = () => {};
  let connection;
  connectCaptionFeed(undefined, false, receive, callback => { connection = callback; });
  assert.equal(connection, receive);
});
