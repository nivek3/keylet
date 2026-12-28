import assert from 'node:assert/strict';
import { createPublicKey, verify } from 'node:crypto';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import { test, type TestContext } from 'node:test';
import { runInNewContext } from 'node:vm';
import { signWithSigner } from 'keylet';
import { Signature, Transaction, computeAddress, encodeBase58, hashMessage, keccak256, recoverAddress, toUtf8Bytes, verifyMessage } from 'ethers-v6';
import { helperFixture, macOnly } from './fixture.js';
import type { SignerPublicKey, SignerSignature } from '../src/index.js';

type NativeRequest = { name: string; payload: string; authTTL?: number };
type TestBridge = {
  signWithSignerForTest(request: NativeRequest, executable: string): Promise<SignerSignature>;
  getSignerPublicKeyForTest(request: { name: string }, executable: string): Promise<SignerPublicKey>;
};
const bridge = createRequire(import.meta.url)('./keylet-test.node') as TestBridge;
const sign = (request: NativeRequest) => bridge.signWithSignerForTest(request, helper);

function mockSigner(t: TestContext) {
  const native = createRequire(import.meta.url)('../dist/keylet.node');
  return t.mock.method(native, 'signWithSigner', sign);
}

// Public test keys only. Never fund these accounts.
const hardhatAddress = '0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266';
const packageJson = fileURLToPath(new URL('../package.json', import.meta.url));
// A stand-in for keylet signer using public test keys.
const { helper, log } = helperFixture(`
import { appendFileSync } from 'node:fs';
import { createPrivateKey, createPublicKey, sign } from 'node:crypto';
import { createRequire } from 'node:module';
import { createInterface } from 'node:readline';
const { SigningKey, encodeBase58 } = createRequire(${JSON.stringify(packageJson)})('ethers-v6');
const [command, operation, name, ...rest] = process.argv.slice(2);
appendFileSync(process.argv[1] + '.starts', [operation, name, ...rest].join(' ') + '\\n');
const fail = (code) => { process.stderr.write(code + '\\n'); process.exit(1); };
if (command !== 'signer' || name.startsWith('missing')) fail('NOT_FOUND');
const ed = !name.startsWith('evm');
const edKey = createPrivateKey({ key: Buffer.from('302e020100300506032b6570042204209d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60', 'hex'), format: 'der', type: 'pkcs8' });
const edPublic = createPublicKey(edKey).export({ format: 'der', type: 'spki' }).subarray(-32);
const secp = new SigningKey('0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80');
const publicInfo = ed
  ? { name, curve: 'ed25519', publicKey: '0x' + edPublic.toString('hex'), address: encodeBase58(edPublic) }
  : { name, curve: 'secp256k1', publicKey: secp.compressedPublicKey };
if (operation === 'public-key') { console.log(JSON.stringify(publicInfo)); process.exit(0); }
for await (const line of createInterface({ input: process.stdin })) {
  if (name.startsWith('cancel')) fail('CANCELLED');
  const payload = Buffer.from(JSON.parse(line).payload.slice(2), 'hex');
  if (name.includes('tamper')) payload[0] ^= 1;
  if (ed) {
    console.log(JSON.stringify({ ...publicInfo, signature: '0x' + sign(null, payload, edKey).toString('hex') }));
  } else {
    if (payload.length !== 32) fail('INVALID_INPUT');
    const signature = secp.sign(payload);
    console.log(JSON.stringify({ ...publicInfo, signature: signature.r + signature.s.slice(2), recoveryId: signature.yParity }));
  }
}
`);
const starts = (name: string) => log('starts').filter((line) => line.split(' ')[1] === name);
const hex = (bytes: Uint8Array) => `0x${Buffer.from(bytes).toString('hex')}`;

test('Ed25519 signer signs raw bytes that verify against the reported Solana address', macOnly, async () => {
  const message = Buffer.from('serialized Solana transaction message (public test)');
  const result = await sign({ name: 'sol-sign', payload: hex(message) });
  assert.equal(result.curve, 'ed25519');
  assert.equal(result.recoveryId ?? undefined, undefined);
  assert.equal(result.publicKey, '0xd75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a');
  assert.equal(result.address, encodeBase58(result.publicKey));
  const key = createPublicKey({ key: Buffer.concat([Buffer.from('302a300506032b6570032100', 'hex'), Buffer.from(result.publicKey.slice(2), 'hex')]), format: 'der', type: 'spki' });
  assert.equal(verify(null, message, key, Buffer.from(result.signature.slice(2), 'hex')), true);
});

test('secp256k1 signer output assembles an Ethereum transaction and a personal_sign signature', macOnly, async () => {
  const tx = Transaction.from({ type: 2, chainId: 11155111, nonce: 0, to: hardhatAddress, value: 1n, gasLimit: 21000n, maxFeePerGas: 2n, maxPriorityFeePerGas: 1n });
  const signed = await sign({ name: 'evm-tx', payload: tx.unsignedHash });
  assert.equal(signed.curve, 'secp256k1');
  assert.equal(signed.address ?? undefined, undefined);
  assert.equal(computeAddress(signed.publicKey), hardhatAddress);
  tx.signature = Signature.from({ r: signed.signature.slice(0, 66), s: `0x${signed.signature.slice(66)}`, v: 27 + signed.recoveryId! });
  assert.equal(tx.from, hardhatAddress);
  assert.equal(Transaction.from(tx.serialized).from, hardhatAddress);

  const message = 'public test only';
  const personal = await sign({ name: 'evm-tx', payload: hashMessage(message) });
  const signature = Signature.from({ r: personal.signature.slice(0, 66), s: `0x${personal.signature.slice(66)}`, v: 27 + personal.recoveryId! });
  assert.equal(verifyMessage(message, signature), hardhatAddress);
  assert.equal(recoverAddress(keccak256(toUtf8Bytes('other')), signature) === hardhatAddress, false);
});

test('calls share one session per signer and authTTL', macOnly, async () => {
  const digest = keccak256(toUtf8Bytes('session'));
  for (let i = 0; i < 3; i++) await sign({ name: 'evm-session', payload: digest, authTTL: 60 });
  assert.deepEqual(starts('evm-session'), ['session evm-session --ttl 60']);
  await sign({ name: 'evm-session', payload: digest });
  await sign({ name: 'evm-session', payload: digest, authTTL: 0 });
  assert.deepEqual(starts('evm-session'), ['session evm-session --ttl 60', 'session evm-session', 'session evm-session --ttl 0']);
  const concurrent = await Promise.all([1, 2, 3].map(() => sign({ name: 'evm-session', payload: digest, authTTL: 60 })));
  for (const result of concurrent) assert.deepEqual(result, concurrent[0]);
  assert.equal(starts('evm-session').length, 3);
});

test('app errors and unverifiable signatures end the session; the next call starts a new one', macOnly, async () => {
  const digest = keccak256(toUtf8Bytes('errors'));
  for (const [name, code] of [
    ['cancel-sign', 'CANCELLED'],
    ['missing-sign', 'NOT_FOUND'],
    ['tamper-sign', 'INVALID_HELPER_RESPONSE'],
    ['evm-tamper-sign', 'INVALID_HELPER_RESPONSE'],
  ]) {
    for (const attempt of [1, 2]) {
      await assert.rejects(sign({ name, payload: digest }), { message: code });
      assert.equal(starts(name).length, attempt, name);
    }
  }
  await assert.rejects(sign({ name: 'evm-short', payload: '0x00' }), { message: 'INVALID_INPUT' });
});

test('public key requests return verified public information', macOnly, async () => {
  const ed = await bridge.getSignerPublicKeyForTest({ name: 'sol-key' }, helper);
  assert.deepEqual(ed, { name: 'sol-key', curve: 'ed25519', publicKey: '0xd75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a', address: encodeBase58('0xd75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a'), });
  const secp = await bridge.getSignerPublicKeyForTest({ name: 'evm-key' }, helper);
  assert.equal(computeAddress(secp.publicKey), hardhatAddress);
  assert.deepEqual(starts('evm-key'), ['public-key evm-key']);
  await assert.rejects(bridge.getSignerPublicKeyForTest({ name: 'missing-key' }, helper), { message: 'NOT_FOUND' });
});

test('the native bridge rejects invalid requests before launching a helper', macOnly, async () => {
  const before = log('starts');
  const base = { name: 'invalid', payload: '0x00' };
  for (const change of [
    ...['0x', '00', '0x0', '0Xff', '0xzz', `0x${'00'.repeat(1233)}`, 1].map((payload) => ({ payload })),
    { name: 'invalid\n' },
    { name: '' },
    { authTTL: -1 },
    { authTTL: 0.5 },
    { helperPath: '/tmp/helper' },
  ]) {
    await assert.rejects(sign({ ...base, ...change } as never), { message: 'Invalid signer request' });
  }
  await assert.rejects(bridge.getSignerPublicKeyForTest({ name: 'bad\n' }, helper), { message: 'Invalid signer request' });
  assert.deepEqual(log('starts'), before);
});

test('signWithSigner accepts a Uint8Array view from another JS context', macOnly, async (t) => {
  mockSigner(t);
  const payload = runInNewContext('Uint8Array.of(9, 42, 43, 8).subarray(1, 3)');
  const name = 'sol-realm';
  const expected = await sign({ name, payload: '0x2a2b' });
  assert.deepEqual(await signWithSigner({ name, payload }), expected);
  assert.deepEqual(await signWithSigner({ name, payload: Buffer.from([42, 43]) }), expected);
});

test('signWithSigner signs the first and only payload read, including class and hidden properties', macOnly, async (t) => {
  mockSigner(t);
  const name = 'sol-snapshot';
  const expected = await sign({ name, payload: '0x2a', authTTL: 60 });
  let reads = 0;
  const request = {
    name,
    authTTL: 60,
    get payload() { return Uint8Array.of(++reads === 1 ? 42 : 43); },
  };
  const actual = await signWithSigner(request);
  assert.equal(reads, 1);
  assert.deepEqual(actual, expected);
  assert.deepEqual(starts(name), ['session sol-snapshot --ttl 60']);

  let nameReads = 0;
  class Request {
    get name() { nameReads++; return name; }
    get payload() { return '0x2A'; }
  }
  assert.deepEqual(await signWithSigner(new Request()), expected);
  assert.equal(nameReads, 1);
  const hidden = Object.defineProperties({ name, payload: Buffer.of(42) }, {
    name: { enumerable: false },
    payload: { enumerable: false },
  });
  assert.deepEqual(await signWithSigner(hidden), expected);
  const inherited = Object.assign(Object.create({ extra: true }), { name, payload: '0x2a' });
  assert.deepEqual(await signWithSigner(inherited), expected);

  class MutableRequest {
    name = name;
    payload = Uint8Array.of(42);
    get authTTL() { this.payload[0] = 43; return 60; }
  }
  assert.deepEqual(await signWithSigner(new MutableRequest()), expected);
});

test('signWithSigner distinguishes omitted authTTL from zero and reads each getter once', macOnly, async (t) => {
  mockSigner(t);
  const name = 'sol-ttl';
  const payload = '0x2a';
  let inheritedReads = 0;
  let ownReads = 0;
  class Request {
    name = name;
    payload = payload;
    get authTTL() { inheritedReads++; return 0; }
  }
  await signWithSigner({ name, payload });
  await signWithSigner(new Request());
  await signWithSigner(Object.defineProperty({ name, payload }, 'authTTL', { value: 60 }));
  await signWithSigner({ name, payload, get authTTL() { ownReads++; return 30; } });
  assert.deepEqual(starts(name), [
    'session sol-ttl', 'session sol-ttl --ttl 0', 'session sol-ttl --ttl 60', 'session sol-ttl --ttl 30',
  ]);
  assert.equal(inheritedReads, 1);
  assert.equal(ownReads, 1);
});

test('signWithSigner preserves caller exceptions and forwards unknown fields for validation', macOnly, async (t) => {
  mockSigner(t);
  const request = { name: 'sol-extra', payload: '0xff' };
  const before = log('starts');
  const error = Object.assign(new TypeError('caller'), { code: 'InvalidArg' });
  for (const field of ['name', 'payload', 'authTTL', 'unknown']) {
    const throwing = Object.defineProperty({ ...request }, field, { enumerable: true, get() { throw error; } });
    await assert.rejects(signWithSigner(throwing), (e) => e === error);
  }
  const throwingTTL = Object.defineProperty({ ...request }, 'authTTL', { get() { throw error; } });
  await assert.rejects(signWithSigner(throwingTTL), (e) => e === error);
  const invalidTTL = Object.defineProperty({ ...request }, 'authTTL', { value: -1 });
  await assert.rejects(signWithSigner(invalidTTL), { message: 'Invalid signer request' });
  const extra = { ...request, helperPath: 'extra' };
  await assert.rejects(signWithSigner(extra), { message: 'Invalid signer request' });
  assert.deepEqual(log('starts'), before);
});

test('signWithSigner rejects invalid request shapes and payloads before calling the bridge', macOnly, async (t) => {
  const forward = mockSigner(t);
  const name = 'sol-shape';
  const bytes = Buffer.alloc(4096);
  const detached = new Uint8Array(1);
  structuredClone(detached.buffer, { transfer: [detached.buffer] });
  const payloads = [
    [42], new DataView(new ArrayBuffer(1)), runInNewContext('Uint16Array.of(42)'),
    detached, new Uint8Array(0), new Uint8Array(1233),
    bytes.subarray(0, 0), bytes.subarray(0, 1233),
    '0x', 'deadbeef', '0Xff', '0xfff', '0xgg', hex(bytes.subarray(0, 1233)),
  ];
  for (const request of [
    null,
    Object.assign([], { name, payload: '0xff' }),
    ...payloads.map((payload) => ({ name, payload })),
  ]) {
    await assert.rejects(signWithSigner(request as never), { message: 'Invalid signer request' });
  }
  assert.equal(forward.mock.callCount(), 0);
});

test('signWithSigner accepts sliced views and mixed-case hex at both size limits', macOnly, async (t) => {
  mockSigner(t);
  const name = 'sol-size';
  const bytes = Buffer.alloc(4096).fill(0xab, 10, 10 + 1232);
  for (const size of [1, 1232]) {
    const payload = bytes.subarray(10, 10 + size);
    const mixed = '0x' + 'aB'.repeat(size);
    const expected = await sign({ name, payload: mixed });
    assert.deepEqual(await signWithSigner({ name, payload }), expected);
    assert.deepEqual(await signWithSigner({ name, payload: mixed }), expected);
  }
});

test('signWithSigner respects fixed and length-tracking views after shared buffer growth', macOnly, async (t) => {
  const forward = mockSigner(t);
  const name = 'sol-shared';
  const { fixed, tracking } = runInNewContext(`
    const buffer = new SharedArrayBuffer(2, { maxByteLength: 1234 });
    const fixed = new Uint8Array(buffer, 1, 1);
    const tracking = new Uint8Array(buffer, 1);
    fixed[0] = 0xab;
    buffer.grow(1234);
    ({ fixed, tracking });
  `);
  await assert.rejects(signWithSigner({ name, payload: tracking }), { message: 'Invalid signer request' });
  assert.equal(forward.mock.callCount(), 0);
  assert.deepEqual(await signWithSigner({ name, payload: fixed }), await sign({ name, payload: '0xab' }));
});

test('signWithSigner uses the actual view even when its metadata is shadowed', macOnly, async (t) => {
  const forward = mockSigner(t);
  const name = 'sol-view';
  const oversized = Object.defineProperty(new Uint8Array(1233), 'byteLength', { value: 1 });
  await assert.rejects(signWithSigner({ name, payload: oversized }), { message: 'Invalid signer request' });
  assert.equal(forward.mock.callCount(), 0);

  const expected = await sign({ name, payload: '0x0304' });
  const view = Uint8Array.of(2, 3, 4).subarray(1);
  Object.defineProperty(view, 'byteOffset', { value: 0 });
  Object.defineProperty(view.buffer, 'byteLength', { value: 0 });
  assert.deepEqual(await signWithSigner({ name, payload: view }), expected);

  const bytes = Buffer.of(3, 4);
  Object.defineProperty(bytes, 'buffer', { value: new Uint8Array(1233) });
  assert.deepEqual(await signWithSigner({ name, payload: bytes }), expected);

  class CustomBytes extends Uint8Array {
    get byteLength(): never { throw new Error('unexpected byteLength read'); }
    get buffer(): never { throw new Error('unexpected buffer read'); }
    get byteOffset(): never { throw new Error('unexpected byteOffset read'); }
  }
  assert.deepEqual(await signWithSigner({ name, payload: new CustomBytes([3, 4]) }), expected);
});
