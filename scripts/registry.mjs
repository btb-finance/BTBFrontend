#!/usr/bin/env node
// Protocol registry tooling.
//   node scripts/registry.mjs check   validate every registry/protocols/*.json against registry/SCHEMA.md rules
//   node scripts/registry.mjs index   regenerate api-rs/data/registry.json, compiled into the API
// `index` runs `check` first and refuses to write if a file is invalid.
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { getAddress } from 'viem';

const DIR = 'registry/protocols';
const OUT = 'api-rs/data/registry.json';
const VMS = new Set(['evm', 'solana', 'ton', 'hyperliquid-l1', 'mixed']);
const ACCESS = new Set(['onchain', 'api', 'both']);

function check() {
  const files = readdirSync(DIR).filter((f) => f.endsWith('.json')).sort();
  const errors = [];
  const entries = [];
  for (const f of files) {
    const err = (m) => errors.push(`${f}: ${m}`);
    let p;
    try { p = JSON.parse(readFileSync(join(DIR, f), 'utf8')); } catch (e) { err(`invalid JSON (${e.message})`); continue; }
    if (`${p.slug}.json` !== f) err(`slug "${p.slug}" does not match the file name`);
    for (const k of ['name', 'category', 'description']) if (typeof p[k] !== 'string' || !p[k]) err(`missing ${k}`);
    if (!VMS.has(p.vm)) err(`vm must be one of ${[...VMS].join(', ')}`);
    if (!ACCESS.has(p.agentAccess)) err(`agentAccess must be one of ${[...ACCESS].join(', ')}`);
    if (!Array.isArray(p.contracts)) err('contracts must be an array');
    for (const [i, c] of (p.contracts ?? []).entries()) {
      const at = `contracts[${i}] ${c.name ?? ''}@${c.chain ?? '?'}`;
      if (!c.chain || !c.address || !c.name) err(`${at}: chain, address and name are required`);
      if (!/^https?:\/\//.test(c.source ?? '')) err(`${at}: source URL required`);
      if (typeof c.chainId === 'number') {
        try { if (getAddress(c.address) !== c.address) c.address = getAddress(c.address); }
        catch { err(`${at}: "${c.address}" is not a valid EVM address`); }
      }
      for (const fn of c.keyFunctions ?? []) if (!fn.signature || !['read', 'write'].includes(fn.kind)) err(`${at}: keyFunction needs signature and kind read|write`);
    }
    for (const [i, a] of (p.actions ?? []).entries()) {
      if (typeof a !== 'object' || a === null || typeof a.name !== 'string') err(`actions[${i}]: must be { name, description?, how? }`);
      else for (const k of Object.keys(a)) if (!['name', 'description', 'how'].includes(k)) err(`actions[${i}]: unknown key "${k}"`);
    }
    for (const [i, o] of (p.offchainApis ?? []).entries()) {
      if (typeof o !== 'object' || o === null || typeof o.name !== 'string' || typeof o.url !== 'string') err(`offchainApis[${i}]: needs name and url`);
      else for (const k of Object.keys(o)) if (!['name', 'url', 'auth', 'use', 'source'].includes(k)) err(`offchainApis[${i}]: unknown key "${k}"`);
    }
    entries.push(p);
  }
  return { files, errors, entries };
}

const cmd = process.argv[2] ?? 'check';
const { files, errors, entries } = check();
if (errors.length) { console.error(errors.join('\n')); process.exit(1); }
console.log(`${files.length} protocol files OK, ${entries.reduce((n, p) => n + p.contracts.length, 0)} contracts`);
if (cmd === 'index') {
  mkdirSync('api-rs/data', { recursive: true });
  writeFileSync(OUT, JSON.stringify(entries));
  console.log(`wrote ${OUT}`);
}
