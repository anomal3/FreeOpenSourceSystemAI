// SPDX-License-Identifier: GPL-2.0-only
// FossAi DDK: fetch a directory (or files) of the Linux tree at a tag, as they
// are, for `ddk new --from`.
//
//   node /opt/ddk/share/ddk/fetch-linux.js <dir> <where> [--tag v6.12]
//   node /opt/ddk/share/ddk/fetch-linux.js --file <path> [--file <path>...] <where>
//
// <dir> is a path in the tree: drivers/net/ethernet/intel/e1000. The files land
// in <where>/<dir>/... The listing comes from the GitHub API (torvalds/linux,
// 60 requests an hour without a token: one per directory), the files from
// raw.githubusercontent.com, and from git.kernel.org when GitHub does not
// answer. Every file is printed with its SHA-256 (keep them in NOTES.md).
'use strict';
const fs = require('fs');
const path = require('path');
const crypto = require('crypto');

const args = process.argv.slice(2);
let tag = 'v6.12';
const files = [];
const rest = [];
for (let i = 0; i < args.length; i++) {
  if (args[i] === '--tag') tag = args[++i];
  else if (args[i] === '--file') files.push(args[++i]);
  else rest.push(args[i]);
}
if ((files.length === 0 && rest.length !== 2) || (files.length > 0 && rest.length !== 1)) {
  console.error('usage: fetch-linux.js <dir> <where> [--tag v6.12] | --file <path> ... <where>');
  process.exit(2);
}
const where = rest[rest.length - 1];

async function get(url, json) {
  for (let attempt = 1; attempt <= 3; attempt++) {
    try {
      const r = await fetch(url, { headers: { 'User-Agent': 'fossai-ddk', Accept: json ? 'application/vnd.github+json' : '*/*' } });
      if (r.ok) return json ? r.json() : Buffer.from(await r.arrayBuffer());
      if (r.status === 404) throw new Error(`${url}: 404`);
      console.error(`fetch-linux: ${url}: ${r.status}, again`);
    } catch (e) {
      if (attempt === 3 || String(e.message).endsWith('404')) throw e;
      console.error(`fetch-linux: ${url}: ${e.message}, again`);
    }
    await new Promise((ok) => setTimeout(ok, 1000 * attempt));
  }
}

async function file(p) {
  let data;
  try {
    data = await get(`https://raw.githubusercontent.com/torvalds/linux/${tag}/${p}`, false);
  } catch (e) {
    data = await get(`https://git.kernel.org/pub/scm/linux/kernel/git/torvalds/linux.git/plain/${p}?h=${tag}`, false);
  }
  const target = path.join(where, p);
  fs.mkdirSync(path.dirname(target), { recursive: true });
  fs.writeFileSync(target, data);
  console.log(`${crypto.createHash('sha256').update(data).digest('hex')}  ${p}  (${data.length} bytes)`);
}

async function dir(p) {
  const list = await get(`https://api.github.com/repos/torvalds/linux/contents/${p}?ref=${tag}`, true);
  if (!Array.isArray(list)) throw new Error(`${p}: not a directory at ${tag}`);
  for (const entry of list) {
    if (entry.type === 'file') await file(entry.path);
    else if (entry.type === 'dir') await dir(entry.path);
  }
}

(async () => {
  if (files.length) for (const f of files) await file(f.replace(/^\/+/, ''));
  else await dir(rest[0].replace(/^\/+|\/+$/g, ''));
  console.log(`fetch-linux: done, Linux ${tag} -> ${where}`);
})().catch((e) => {
  console.error(`fetch-linux: ${e.message}`);
  process.exit(1);
});
