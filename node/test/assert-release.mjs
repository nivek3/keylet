import assert from 'node:assert/strict';

/**
 * @param {object} bridge
 * @param {typeof import('keylet').getKeyPair} getKeyPair
 */
export async function assertRelease(bridge, getKeyPair) {
  for (const method of ['getKeyPairForTest', 'signWithSignerForTest', 'getSignerPublicKeyForTest']) {
    assert.equal(method in bridge, false, `Release addon exposes ${method}`);
  }
  await assert.rejects(
    getKeyPair({ name: '', curve: 'secp256k1' }),
    { message: 'Invalid wallet selection' },
  );
}
