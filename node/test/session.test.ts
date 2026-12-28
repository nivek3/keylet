import assert from 'node:assert/strict';
import { createPrivateKey, createPublicKey, sign, verify } from 'node:crypto';
import { spawn } from 'node:child_process';
import { stat } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';
import { getKeyPair as publicGetKeyPair } from 'keylet';
import { privateKeyToAccount } from 'viem/accounts';
import { Wallet as Wallet5, utils } from 'ethers-v5';
import { Wallet as Wallet6, HDNodeWallet, verifyMessage } from 'ethers-v6';
import { helperFixture, macOnly } from './fixture.js';
import type { KeyPair, WalletSelection } from '../src/index.js';

const require = createRequire(import.meta.url);
type TestBridge = { getKeyPairForTest(selection: WalletSelection, executable: string): Promise<KeyPair> };
function getKeyPair(selection: WalletSelection): Promise<KeyPair> {
  const bridge = require('./keylet-test.node') as TestBridge;
  return bridge.getKeyPairForTest(selection, helper);
}

// Public Hardhat development wallet ONLY. Never fund these accounts.
const address = '0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266';
const secondAddress = '0x70997970c51812dc3a010c7d01b50e0d17dc79c8';
const thirdKey = HDNodeWallet.fromPhrase('test test test test test test test test test test test junk', '', "m/44'/60'/0'/0/2").privateKey;
const thirdAddress = '0x3c44cdddb6a900fa2b585dd299e03d12fa4293bc';
const secondKey = HDNodeWallet.fromPhrase('test test test test test test test test test test test junk', '', "m/44'/60'/0'/0/1").privateKey;
const { helper, log } = helperFixture(`
import { appendFileSync, writeSync } from 'node:fs';
import { createECDH, createPrivateKey, createPublicKey } from 'node:crypto';
import { createInterface } from 'node:readline';
appendFileSync(process.argv[1] + '.starts', JSON.stringify({ pid: process.pid, argv: process.argv.slice(2) }) + '\\n');
for await (const input of createInterface({ input: process.stdin })) {
const request = JSON.parse(input);
appendFileSync(process.argv[1] + '.calls', process.pid + ' ' + request.name + '\\n');
if (Object.keys(request).sort().join(',') !== 'curve,name,path' || typeof request.path !== 'string') {
  process.stderr.write('INVALID_INPUT\\n'); process.exit(1);
}
if (request.name.startsWith('slow')) await new Promise(resolve => setTimeout(resolve, 300));
if (request.name.startsWith('overflow-out')) { process.stdout.write('x'.repeat(2049)); process.exit(0); }
if (request.name.startsWith('overflow-err')) { process.stderr.write('x'.repeat(1025)); process.exit(0); }
if (request.name.startsWith('cancel')) { process.stderr.write('CANCELLED\\n'); process.exit(1); }
if (request.name.startsWith('missing')) { process.stderr.write('NOT_FOUND\\n'); process.exit(1); }
if (request.name.startsWith('authfail')) { process.stderr.write('AUTHENTICATION_FAILED\\n'); process.exit(1); }
if (request.name.startsWith('unknown')) { process.stderr.write('untrusted text containing a pretend secret'); process.exit(1); }
const second = request.path === "m/44'/60'/0'/0/1";
const third = request.path === "m/44'/60'/0'/0/2";
const hex = third ? '${thirdKey.slice(2)}' : second ? '${secondKey.slice(2)}' : 'ac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80';
const ed = request.curve === 'ed25519';
const key = ed
  ? Buffer.from(request.name.startsWith('zero') ? '00'.repeat(32) : request.path.endsWith("/1'") ? '01'.repeat(32) : '9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60', 'hex')
  : Buffer.from(hex, 'hex');
let publicKey;
if (ed) {
  const privateKey = createPrivateKey({ key: Buffer.concat([Buffer.from('302e020100300506032b657004220420', 'hex'), key]), format: 'der', type: 'pkcs8' });
  publicKey = createPublicKey(privateKey).export({ format: 'der', type: 'spki' }).subarray(-32);
} else {
  const ec = createECDH('secp256k1'); ec.setPrivateKey(key); publicKey = ec.getPublicKey(undefined, request.name.startsWith('uncompressed-public') ? 'uncompressed' : 'compressed');
}
if (request.name.startsWith('invalid-key')) key.fill(255);
writeSync(3, request.name.startsWith('short') ? key.subarray(1) : request.name.startsWith('overflow-key') ? Buffer.alloc(33) : key);
process.stdout.write(JSON.stringify({name:request.name,path:request.path,
  curve:request.name.startsWith('cross-curve') ? (ed ? 'secp256k1' : 'ed25519') : request.curve,
  publicKey:request.name.startsWith('wrong') ? 'invalid' : request.name.startsWith('mismatch') ? '0x' + '00'.repeat(ed ? 32 : 33) : '0x' + publicKey.toString('hex')}) + '\\n');
if (request.name.startsWith('short')) process.exit(0);
}
`);
const options = (name: string) => ({ name, curve: 'secp256k1' as const, path: "m/44'/60'/0'/0/0" });
const edOptions = (name: string) => ({ name, curve: 'ed25519' as const, path: "m/44'/501'/0'/0'" });
function assertCalls(name: string, count: number, processes?: number) {
  const calls = log('calls').filter((line) => line.endsWith(' ' + name));
  assert.equal(calls.length, count, name);
  if (processes !== undefined) assert.equal(new Set(calls).size, processes, name);
}

test('key reads share one helper; consumers use their own viem / ethers objects', macOnly, async () => {
  const explicit = options('concurrent');
  const { path: _path, ...defaultPath } = explicit;
  const [one, two, three] = await Promise.all([getKeyPair(explicit), getKeyPair(defaultPath), getKeyPair({ ...defaultPath, index: 0 })]);
  assertCalls('concurrent', 3, 1);
  assert.deepEqual(Object.keys(one).sort(), ['privateKey', 'publicKey']);
  assert.match(one.privateKey, /^0x[0-9a-f]{64}$/);
  assert.match(one.publicKey, /^0x0[23][0-9a-f]{64}$/);
  assert.deepEqual(one, two);
  assert.deepEqual(one, three);
  const viem = privateKeyToAccount(one.privateKey);
  const v5 = new Wallet5(two.privateKey);
  const v6 = new Wallet6(three.privateKey);
  assert.equal(v6.signingKey.compressedPublicKey, one.publicKey);
  assert.equal(v5._signingKey().compressedPublicKey, one.publicKey);
  for (const account of [viem, v5, v6]) assert.equal(account.address.toLowerCase(), address);
  const message = 'public test only';
  assert.equal(utils.verifyMessage(message, await v5.signMessage(message)).toLowerCase(), address);
  assert.equal(verifyMessage(message, await v6.signMessage(message)).toLowerCase(), address);
  assert.equal(verifyMessage(message, await viem.signMessage({ message })).toLowerCase(), address);
});

test('index selects a different key pair from the same wallet', macOnly, async () => {
  const { path: _path, ...selection } = options('index-pairs');
  const first = await getKeyPair(selection);
  const second = await getKeyPair({ ...selection, index: 1 });
  assert.notEqual(first.publicKey, second.publicKey);
  assert.equal(new Wallet6(second.privateKey).address.toLowerCase(), secondAddress);
  assert.equal(new Wallet6(second.privateKey).signingKey.compressedPublicKey, second.publicKey);
  const third = await getKeyPair({ ...selection, index: 2 });
  const explicit = await getKeyPair({ ...selection, path: "m/44'/60'/0'/0/2" });
  assert.equal(new Wallet6(third.privateKey).address.toLowerCase(), thirdAddress);
  assert.deepEqual(third, explicit);
  assert.notEqual(third.publicKey, second.publicKey);
  assertCalls('index-pairs', 4);
});

test('getKeyPair forwards a class-selected account and zero authTTL', macOnly, async (t) => {
  t.mock.method(require('../dist/keylet.node'), 'getKeyPair', getKeyPair);
  let reads = 0;
  class Selection {
    name = 'class-account';
    curve = 'secp256k1' as const;
    get index() { reads++; return 2; }
    get authTTL() { return 0; }
  }
  const pair = await publicGetKeyPair(new Selection());
  assert.equal(new Wallet6(pair.privateKey).address.toLowerCase(), thirdAddress);
  assert.equal(reads, 1);
  assert.deepEqual(JSON.parse(log('starts').at(-1)!).argv, ['--bridge', '0']);
});

test('getKeyPair reads a non-enumerable explicit path and follows the app when authTTL is omitted', macOnly, async (t) => {
  t.mock.method(require('../dist/keylet.node'), 'getKeyPair', getKeyPair);
  const selection = Object.defineProperties(options('hidden-account'), {
    name: { enumerable: false },
    curve: { get() { return 'secp256k1'; }, enumerable: false },
    path: { value: "m/44'/60'/0'/0/1", enumerable: false },
  });
  const pair = await publicGetKeyPair(selection);
  assert.equal(new Wallet6(pair.privateKey).address.toLowerCase(), secondAddress);
  assert.deepEqual(JSON.parse(log('starts').at(-1)!).argv, ['--bridge', '18446744073709551615']);
});

test('getKeyPair rejects hidden conflicts and inherited extras before contacting a helper', macOnly, async (t) => {
  t.mock.method(require('../dist/keylet.node'), 'getKeyPair', getKeyPair);
  const before = log('starts');
  const selection = options('invalid-fields');
  for (const invalid of [
    Object.defineProperty({ ...selection }, 'index', { value: 0 }),
    Object.defineProperty({ ...selection }, 'authTTL', { value: -1 }),
    Object.assign(Object.create({ extra: true }), selection),
    Object.assign([], selection),
  ]) {
    await assert.rejects(publicGetKeyPair(invalid), { message: 'Invalid wallet selection' });
  }
  const error = Object.assign(new TypeError('caller'), { code: 'InvalidArg' });
  const inherited = Object.assign(Object.create({ get extra() { throw error; } }), selection);
  const hidden = Object.defineProperty(selection, 'path', { enumerable: false, get() { throw error; } });
  for (const throwing of [hidden, inherited]) {
    await assert.rejects(publicGetKeyPair(throwing), (e) => e === error);
  }
  assert.deepEqual(log('starts'), before);
  assertCalls('invalid-fields', 0);
});

test('failures end the session; only explicit subsequent calls retry', macOnly, async () => {
  async function checkRetry(selection: WalletSelection, message = 'INVALID_HELPER_RESPONSE') {
    for (const attempt of [1, 2]) {
      await assert.rejects(getKeyPair(selection), { message });
      assertCalls(selection.name, attempt, attempt);
    }
  }
  await checkRetry(options('cancel'), 'CANCELLED');
  await checkRetry(options('missing'), 'NOT_FOUND');
  await checkRetry(options('authfail'), 'AUTHENTICATION_FAILED');
  await checkRetry(options('unknown'), 'HELPER_FAILED');
  for (const name of ['short', 'wrong', 'cross-curve', 'mismatch']) {
    await checkRetry(options(name));
    await checkRetry(edOptions(name + '-ed'));
  }
  for (const name of ['uncompressed-public', 'invalid-key', 'overflow-out', 'overflow-err', 'overflow-key']) {
    await checkRetry(options(name));
  }
});

test('invalid selection fails before launching or contacting a helper', macOnly, async () => {
  const before = log('starts');
  await assert.rejects(getKeyPair({ ...options('invalid'), path: 'm/0' }), { message: 'Invalid wallet selection' });
  assert.deepEqual(log('starts'), before);
  assertCalls('invalid', 0);
});

test('fresh business processes independently unlock', macOnly, async () => {
  const modulePath = fileURLToPath(new URL('./keylet-test.node', import.meta.url));
  const source = `import { createRequire } from 'node:module';
    const { getKeyPairForTest } = createRequire(import.meta.url)(${JSON.stringify(modulePath)});
    await getKeyPairForTest(${JSON.stringify(options('separate-process'))}, ${JSON.stringify(helper)});`;
  for (let i = 0; i < 2; i++) {
    await new Promise<void>((resolve, reject) => {
      const child = spawn(process.execPath, ['--input-type=module', '-e', source], { stdio: 'ignore' });
      child.on('error', reject);
      child.on('close', (code) => (code === 0 ? resolve() : reject(new Error('test child failed'))));
    });
  }
  assertCalls('separate-process', 2, 2);
});

test('Ed25519 returns a 32-byte seed and public key usable for offline signatures', macOnly, async () => {
  const one = await getKeyPair(edOptions('ed-pair'));
  assert.deepEqual(Object.keys(one).sort(), ['privateKey', 'publicKey']);
  assert.match(one.privateKey, /^0x[0-9a-f]{64}$/);
  assert.equal(one.publicKey, '0xd75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a');
  const privateKey = createPrivateKey({ key: Buffer.concat([Buffer.from('302e020100300506032b657004220420', 'hex'), Buffer.from(one.privateKey.slice(2), 'hex')]), format: 'der', type: 'pkcs8' });
  const signature = sign(null, Buffer.alloc(0), privateKey);
  // RFC 8032 test vector 1, empty message; public test key only.
  assert.equal(signature.toString('hex'), 'e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b');
  assert.equal(verify(null, Buffer.alloc(0), createPublicKey(privateKey), signature), true);
});

test('curves and explicit Ed25519 paths return independently verified keys', macOnly, async () => {
  const name = 'both-curves';
  const [secp, ed, duplicate] = await Promise.all([getKeyPair(options(name)), getKeyPair(edOptions(name)), getKeyPair(edOptions(name))]);
  assert.notEqual(secp.publicKey, ed.publicKey);
  assert.deepEqual(ed, duplicate);
  assertCalls(name, 3);
  const second = await getKeyPair({ ...edOptions(name), path: "m/44'/501'/0'/1'" });
  assert.notEqual(second.publicKey, ed.publicKey);
  assertCalls(name, 4);
});

test('zero Ed25519 seeds are valid', macOnly, async () => {
  const zero = await getKeyPair(edOptions('zero-ed'));
  assert.equal(zero.privateKey, '0x' + '00'.repeat(32));
  assert.match(zero.publicKey, /^0x[0-9a-f]{64}$/);
});

test('Rust authentication waits leave Node timers and filesystem workers responsive', macOnly, async () => {
  const pending = Promise.all(Array.from({ length: 4 }, () => getKeyPair(options('slow-concurrent'))));
  const first = await Promise.race([pending.then(() => 'keys'), stat(helper).then(() => 'filesystem')]);
  assert.equal(first, 'filesystem');
  const keys = await pending;
  assertCalls('slow-concurrent', 4);
  for (const key of keys) assert.deepEqual(key, keys[0]);
});

test('authTTL is forwarded exactly and every read uses the same helper until it changes', macOnly, async () => {
  const selection = options('ttl-session');
  // Start with an explicit TTL because earlier tests may have left a default helper running.
  for (const [overrides, seconds] of [
    [{ authTTL: 1 }, '1'],
    [{ authTTL: 0 }, '0'],
    [{}, '18446744073709551615'], // Follow the app (u64::MAX).
    [{ authTTL: 5400 }, '5400'],
    [{ authTTL: 86400 }, '86400'],
    [{ authTTL: Number.MAX_SAFE_INTEGER }, '9007199254740991'],
    [{ authTTL: 1 }, '1'],
  ] as const) {
    const request = { ...selection, ...overrides };
    const startCount = log('starts').length;
    const callCount = log('calls').length;
    const first = await getKeyPair(request);
    const starts = log('starts');
    assert.equal(starts.length, startCount + 1, `expected a new helper for --bridge ${seconds}`);
    const { pid, argv } = JSON.parse(starts[startCount]);
    assert.deepEqual(argv, ['--bridge', seconds]);
    const call = `${pid} ${selection.name}`;
    assert.deepEqual(log('calls').slice(callCount), [call]);
    const wallet = new Wallet6(first.privateKey);
    assert.equal(wallet.address.toLowerCase(), address);
    assert.equal(first.publicKey, wallet.signingKey.compressedPublicKey);

    assert.deepEqual(await getKeyPair(request), first);
    assert.deepEqual(log('starts'), starts);
    assert.deepEqual(log('calls').slice(callCount), [call, call]);
  }
});
