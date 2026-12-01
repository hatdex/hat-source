#!/usr/bin/env node
// Fetches, read-only, the mainnet programs and accounts the hybrid launch mode
// is tested against: Meteora's Dynamic Bonding Curve and DAMM v2 program bytes
// and the few accounts they need. It reads accounts and sends nothing.
//
// Used by: the router tests in programs/tests (LiteSVM loads the .so files), and anyone who needs to compare
// the bytes on mainnet with the ones the contracts were frozen against
// (scripts/mainnet-fixtures.json; packages/contracts/src/meteora.ts, METEORA_FACTS).
//
// Usage, from the repository root:
//   node scripts/fetch-mainnet-fixtures.mjs --out <dir> [--also <address> ...] [--update]
//
//   --out     where the files go. Use a folder outside the repository or a git-ignored one
//             (.fixtures/mainnet is git-ignored; programs/scripts/fetch-fixtures.sh uses it).
//             Program files are named as the manifest says; accounts go to <dir>/accounts/<address>.json
//             in the format of `solana account --output json`, which surfpool and the test validator load.
//   --also    one more account to save beside the manifest's, repeatable.
//   --update  rewrite the manifest's sizes, hashes and deploy slots from the chain. Only after review:
//             a changed hash means Meteora upgraded a program, and the contracts must be checked again first.
//
// The RPC URL comes from the variable HATDEX_FIXTURES_RPC_URL and is never printed.
// Exit codes: 0 everything written and equal to the manifest; 1 a program differs from the manifest
// (the files are still written, so the difference can be studied); 2 usage or a failed read.

import { createHash } from 'node:crypto';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const HERE = dirname(fileURLToPath(import.meta.url));
const MANIFEST_PATH = join(HERE, 'mainnet-fixtures.json');
const MAINNET_GENESIS = '5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d';
const UPGRADEABLE_LOADER = 'BPFLoaderUpgradeab1e11111111111111111111111';
const PROGRAM_DATA_HEADER = 45;
const ALPHABET = '123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz';

function usage(message) {
  if (message) console.error(`fetch-mainnet-fixtures: ${message}`);
  console.error('usage: node scripts/fetch-mainnet-fixtures.mjs --out <dir> [--also <address> ...] [--update]');
  process.exitCode = 2;
}

function base58(bytes) {
  let n = 0n;
  for (const b of bytes) n = (n << 8n) + BigInt(b);
  let out = '';
  while (n > 0n) {
    out = ALPHABET[Number(n % 58n)] + out;
    n /= 58n;
  }
  for (const b of bytes) {
    if (b !== 0) break;
    out = '1' + out;
  }
  return out;
}

function parseArgs(argv) {
  const options = { out: null, also: [], update: false };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === '--out') options.out = argv[++i] ?? null;
    else if (arg === '--also') options.also.push(argv[++i] ?? '');
    else if (arg === '--update') options.update = true;
    else return { error: `unknown argument ${arg}` };
  }
  if (!options.out) return { error: '--out is required' };
  for (const address of options.also) if (!/^[1-9A-HJ-NP-Za-km-z]{32,44}$/.test(address)) return { error: `--also needs an address, got "${address}"` };
  return { options };
}

async function main() {
  const parsed = parseArgs(process.argv.slice(2));
  if (parsed.error) return usage(parsed.error);
  const { options } = parsed;
  const url = process.env.HATDEX_FIXTURES_RPC_URL;
  if (!url) return usage('set HATDEX_FIXTURES_RPC_URL to a mainnet RPC URL (it is never printed)');

  let nextId = 1;
  async function rpc(method, params) {
    let response;
    try {
      response = await fetch(url, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ jsonrpc: '2.0', id: nextId++, method, params }) });
    } catch {
      throw new Error(`${method}: the RPC could not be reached`);
    }
    if (!response.ok) throw new Error(`${method}: the RPC answered HTTP ${response.status}`);
    const json = await response.json();
    if (json.error) throw new Error(`${method}: ${String(json.error.message).replaceAll(url, '<rpc url>')}`);
    return json.result;
  }
  const account = async (address) => (await rpc('getAccountInfo', [address, { encoding: 'base64', commitment: 'finalized' }])).value;

  const manifest = JSON.parse(readFileSync(MANIFEST_PATH, 'utf8'));
  const out = resolve(options.out);
  mkdirSync(join(out, 'accounts'), { recursive: true });

  const genesis = await rpc('getGenesisHash', []);
  if (genesis !== MAINNET_GENESIS) return usage('HATDEX_FIXTURES_RPC_URL is not a mainnet RPC');
  const slot = await rpc('getSlot', [{ commitment: 'finalized' }]);

  const written = [];
  let differs = false;
  for (const program of manifest.programs) {
    const info = await account(program.address);
    if (info === null || info.owner !== UPGRADEABLE_LOADER) throw new Error(`${program.name}: ${program.address} is not an upgradeable program on this cluster`);
    const programData = base58(Buffer.from(info.data[0], 'base64').subarray(4, 36));
    const data = await account(programData);
    if (data === null) throw new Error(`${program.name}: its program data account is missing`);
    const raw = Buffer.from(data.data[0], 'base64');
    const lastDeploySlot = Number(raw.readBigUInt64LE(4));
    const upgradeAuthority = raw[12] === 1 ? base58(raw.subarray(13, 45)) : null;
    const elf = raw.subarray(PROGRAM_DATA_HEADER);
    const sha256 = createHash('sha256').update(elf).digest('hex');
    writeFileSync(join(out, program.file), elf);
    const now = { bytes: elf.length, sha256, lastDeploySlot, upgradeAuthority, programData };
    const same = now.bytes === program.bytes && now.sha256 === program.sha256;
    if (!same) {
      differs = true;
      console.error(`${program.name}: the chain differs from the manifest (manifest sha256 ${program.sha256}, deployed in slot ${program.lastDeploySlot}; chain sha256 ${sha256}, deployed in slot ${lastDeploySlot})`);
    }
    if (options.update) Object.assign(program, now);
    written.push({ name: program.name, address: program.address, file: program.file, ...now, equalsManifest: same });
    console.log(`${program.name}: ${program.file}, ${elf.length} bytes, sha256 ${sha256}, last deployed in slot ${lastDeploySlot}${same ? '' : '  (differs from the manifest)'}`);
  }

  const accounts = [...manifest.accounts.map((a) => ({ ...a })), ...options.also.map((address) => ({ name: 'extra', address }))];
  for (const entry of accounts) {
    const info = await account(entry.address);
    if (info === null) throw new Error(`${entry.name}: ${entry.address} does not exist on this cluster`);
    const file = join('accounts', `${entry.address}.json`);
    const json = { pubkey: entry.address, account: { lamports: info.lamports, data: info.data, owner: info.owner, executable: info.executable, rentEpoch: info.rentEpoch, space: info.space } };
    writeFileSync(join(out, file), `${JSON.stringify(json, null, 2)}\n`);
    written.push({ name: entry.name, address: entry.address, file: file.replaceAll('\\', '/'), owner: info.owner, lamports: info.lamports, space: info.space });
    console.log(`${entry.name}: ${entry.address}, owner ${info.owner}, ${info.space} bytes`);
  }

  writeFileSync(join(out, 'fixtures.lock.json'), `${JSON.stringify({ fetchedAtSlot: slot, genesis, written }, null, 2)}\n`);
  if (options.update) {
    manifest.slot = slot;
    manifest.readAt = new Date().toISOString().slice(0, 10);
    writeFileSync(MANIFEST_PATH, `${JSON.stringify(manifest, null, 2)}\n`);
    console.log('manifest rewritten from the chain');
  }
  console.log(`wrote ${written.length} files under ${out}`);
  process.exitCode = differs && !options.update ? 1 : 0;
}

main().catch((error) => {
  console.error(`fetch-mainnet-fixtures: ${error instanceof Error ? error.message : String(error)}`);
  process.exitCode = 2;
});
