import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import { test } from 'node:test';
import { assertRelease } from './assert-release.mjs';
import { macOnly } from './fixture.js';
import { getKeyPair, getSignerPublicKey, signWithSigner } from 'keylet';

test('release addon rejects invalid requests and has no test path overrides', macOnly, async () => {
  const bridge = createRequire(import.meta.url)('../dist/keylet.node');
  await assertRelease(bridge, getKeyPair);
});

for (const method of ['getKeyPairForTest', 'signWithSignerForTest', 'getSignerPublicKeyForTest']) {
  test(`release check rejects a bridge exposing ${method}`, async () => {
    await assert.rejects(assertRelease({ [method]: () => {} }, getKeyPair), new RegExp(method));
  });
}

test('release check rejects an unexpected error from the supplied public entry point', async () => {
  const getKeyPair = async () => { throw new Error('Unexpected SDK failure'); };
  await assert.rejects(assertRelease({}, getKeyPair), /Unexpected SDK failure/);
});

// Bundle discovery has Rust unit tests; Node checks the public boundary.
test('Rust bridge rejects invalid public selection before helper discovery', macOnly, async () => {
  const base = { name: 'test', curve: 'secp256k1' };
  for (const change of [
    ...[-1, Number.MAX_SAFE_INTEGER + 1, 0.5, NaN, Infinity, '300', null].map((authTTL) => ({ authTTL })),
    { authenticationTtl: 300 },
    { curve: undefined },
    { curve: 'p256' },
    { curve: null },
    { name: 'bad\n' },
    { helperPath: 'relative' },
    { helperPath: '/tmp/helper' },
    { unknown: true },
    { index: -1 },
    { index: 0.5 },
    { index: NaN },
    { index: Infinity },
    { index: 2147483648 },
    { index: '1' },
    { index: null },
    { path: "m/44'/60'/0'/0/0", index: 0 },
    { path: '' },
    { path: "m/44'/60'/0'/0/0\n" },
    { path: "m/44'/60'/2147483648'/0/0" },
    { curve: 'ed25519' },
    { curve: 'ed25519', path: "m/0'/1" },
    { curve: 'ed25519', path: "m/0'", index: 0 },
    { curve: 'ed25519', path: "m/2147483648'" },
    { curve: 'ed25519', path: "m/0'\n" },
    { path: 1 },
  ]) {
    await assert.rejects(getKeyPair({ ...base, ...change } as never), { message: 'Invalid wallet selection' });
  }
});

test('Rust bridge rejects invalid signer requests before helper discovery', macOnly, async () => {
  for (const request of [
    { name: 'test', payload: new Uint8Array(0) },
    { name: 'test', payload: new Uint8Array(1233) },
    { name: 'test', payload: '0x' },
    { name: 'test', payload: 'deadbeef' },
    { name: 'test', payload: [1, 2, 3] },
    { name: 'bad\n', payload: new Uint8Array(32) },
    { name: 'test', payload: new Uint8Array(32), authTTL: -1 },
    { name: 'test', payload: new Uint8Array(32), unknown: true },
    null,
  ]) {
    await assert.rejects(signWithSigner(request as never), { message: 'Invalid signer request' });
  }
  for (const name of ['', 'bad\n', 1]) {
    await assert.rejects(getSignerPublicKey(name as never), { message: 'Invalid signer request' });
  }
});
