import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after } from 'node:test';

export const macOnly = { skip: process.platform !== 'darwin' };

export function helperFixture(source: string) {
  const folder = mkdtempSync(join(tmpdir(), 'keylet-public-test-'));
  after(() => rmSync(folder, { recursive: true, force: true }));
  const helper = join(folder, 'helper.mjs');
  writeFileSync(helper, `#!${process.execPath}\n${source}`, { mode: 0o700 });
  function log(kind: 'starts' | 'calls' | 'auth') {
    const file = `${helper}.${kind}`;
    return existsSync(file) ? readFileSync(file, 'utf8').split('\n').filter(Boolean) : [];
  }
  return { helper, log };
}
