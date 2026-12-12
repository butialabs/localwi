import { execFile } from 'node:child_process';
import { createHash } from 'node:crypto';
import { createWriteStream } from 'node:fs';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { Transform } from 'node:stream';
import { pipeline } from 'node:stream/promises';
import { promisify } from 'node:util';
import { cmp, inRange, isVersion, lineOf } from './lib.mjs';

const run = promisify(execFile);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

const once = new Map();
function cached(key, make) {
  if (!once.has(key)) once.set(key, make());
  return once.get(key);
}

async function request(url, { tries = 4, timeout = 60_000, ...init } = {}) {
  const headers = { 'User-Agent': 'Localwi', ...init.headers };
  if (url.startsWith('https://api.github.com/') && process.env.GH_TOKEN) headers.Authorization = `Bearer ${process.env.GH_TOKEN}`;
  let last;
  for (let i = 0; i < tries; i++) {
    if (i) await sleep(5000 * 2 ** (i - 1));
    try {
      const r = await fetch(url, { ...init, headers, signal: AbortSignal.timeout(timeout) });
      if (r.ok || r.status === 404) return r;
      last = new Error(`${url}: HTTP ${r.status}`);
    } catch (e) {
      last = new Error(`${url}: ${e.cause?.message ?? e.message}`);
    }
  }
  throw last;
}

async function body(url, kind) {
  const r = await request(url);
  if (!r.ok) throw new Error(`${url}: HTTP ${r.status}`);
  return r[kind]();
}
const json = (url) => cached(url, () => body(url, 'json'));
const text = (url) => cached(url, () => body(url, 'text'));
export const exists = (url) => cached(`HEAD ${url}`, async () => (await request(url, { method: 'HEAD' })).ok);

// ---------------------------------------------------------------- versions

export async function lifecycle(name) {
  const data = await json(`https://endoflife.date/api/v1/products/${name.toLowerCase()}/`);
  const list = (data.result?.releases ?? [])
    .filter((r) => isVersion(r.latest?.name))
    .map((r) => ({ version: r.latest.name, line: lineOf(name, r.latest.name), eol: r.isEol === true, lts: r.isLts === true }));
  if (!list.length) throw new Error(`endoflife.date has no ${name} versions`);
  return list.sort((a, b) => cmp(b.version, a.version));
}

export async function releases(repo) {
  const data = await json(`https://api.github.com/repos/${repo}/releases?per_page=100`);
  return data
    .filter((r) => !r.draft && !r.prerelease && isVersion(r.tag_name.replace(/^v/, '')))
    .map((r) => ({ version: r.tag_name.replace(/^v/, ''), tag: r.tag_name, assets: r.assets }))
    .sort((a, b) => cmp(b.version, a.version));
}

export function asset(release, name) {
  const a = release.assets.find((x) => x.name === name);
  return a ? { url: a.browser_download_url, sha256: /^sha256:([0-9a-f]{64})$/.exec(a.digest ?? '')?.[1] } : null;
}

export async function phpForWindows() {
  const data = await json('https://windows.php.net/downloads/releases/releases.json');
  return Object.values(data).flatMap((r) =>
    Object.entries(r).flatMap(([key, build]) => {
      const vs = /^nts-(v[cs]\d+)-x64$/.exec(key)?.[1];
      const file = build?.zip?.path;
      if (!vs || !isVersion(r.version) || file !== `php-${r.version}-nts-Win32-${vs}-x64.zip`) return [];
      return [{ version: r.version, line: lineOf('PHP', r.version), vs, url: `https://windows.php.net/downloads/releases/archives/${file}`, sha256: build.zip.sha256 }];
    }),
  );
}

export async function peclForWindows(ext, line, vs) {
  const base = `https://downloads.php.net/~windows/pecl/releases/${ext}/`;
  const versions = [...(await text(base)).matchAll(/href="([\d.]+)\/"/g)].map((m) => m[1]).filter(isVersion).sort((a, b) => cmp(b, a));
  if (!versions.length) throw new Error(`${base}: no versions`);
  for (const v of versions.slice(0, 8)) {
    const file = `php_${ext}-${v}-${line}-nts-${vs}-x64.zip`;
    if ((await text(`${base}${v}/`)).includes(`"${file}"`)) return `${base}${v}/${file}`;
  }
  return null;
}

// ---------------------------------------------------------------- vulnerabilities

let nextNvd = 0;
async function nvd(query) {
  const key = process.env.NVD_API_KEY;
  const at = Math.max(Date.now(), nextNvd);
  nextNvd = at + (key ? 700 : 6500);
  await sleep(at - Date.now());
  const url = `${process.env.NVD_BASE ?? 'https://services.nvd.nist.gov/rest/json/cves/2.0'}?noRejected&${query}`;
  const r = await request(url, { tries: 5, headers: key ? { apiKey: key } : {} });
  if (!r.ok) throw new Error(`NVD: HTTP ${r.status} for ${query}`);
  return r.json();
}

function severity(cve) {
  const m = cve.metrics ?? {};
  const all = [...(m.cvssMetricV40 ?? []), ...(m.cvssMetricV31 ?? []), ...(m.cvssMetricV30 ?? [])];
  return (all.find((x) => x.type === 'Primary') ?? all[0])?.cvssData?.baseSeverity?.toLowerCase() ?? 'unrated';
}

const LEVEL = { moderate: 'medium' };
const level = (s) => (s ? (LEVEL[s.toLowerCase()] ?? s.toLowerCase()) : 'unrated');

async function osvQuery(query) {
  const base = process.env.OSV_BASE ?? 'https://api.osv.dev/v1/query';
  const r = await request(base, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(query) });
  if (!r.ok) throw new Error(`OSV: HTTP ${r.status}`);
  return r.json();
}

async function osv(source, version) {
  const [ecosystem, name] = source.split(/:(.*)/);
  const pkg = { name, ecosystem };
  const known = await cached(`product ${source}`, () => osvQuery({ package: pkg }));
  if (!known.vulns?.length) throw new Error(`OSV knows nothing about ${source}`);
  const found = new Map();
  let page_token;
  do {
    const page = await osvQuery({ version: version.split('.').slice(0, 3).join('.'), package: pkg, ...(page_token && { page_token }) });
    for (const v of page.vulns ?? []) if (!v.withdrawn) addVulnerability(found, v);
    page_token = page.next_page_token;
  } while (page_token);
  return found;
}

export function addVulnerability(found, v) {
  const ids = [v.id, ...(v.aliases ?? [])];
  const id = ids.find((i) => /^CVE-\d+-\d+$/.test(i)) ?? ids.find((i) => /^GHSA(-\w{4}){3}$/.test(i)) ?? v.id;
  if (!/^[\w-]+$/.test(id)) return;
  const severity = level(v.database_specific?.severity);
  if (!found.has(id) || found.get(id) === 'unrated') found.set(id, severity);
}

export const vulnerabilities = (source, version) =>
  cached(`vuln ${source.osv ?? source.cpe ?? source.advisories} ${version}`, async () => {
    if (source.osv) return osv(source.osv, version);
    if (source.advisories) return advisories(source.advisories, version);
    const known = await cached(`product ${source.cpe}`, () => nvd(`resultsPerPage=1&virtualMatchString=cpe:2.3:a:${source.cpe}`));
    if (!known.totalResults) throw new Error(`NVD knows nothing about ${source.cpe}`);
    const found = new Map();
    for (let start = 0, total = 1; start < total; ) {
      const page = await nvd(`resultsPerPage=2000&startIndex=${start}&cpeName=cpe:2.3:a:${source.cpe}:${version}:*:*:*:*:*:*:*`);
      for (const { cve } of page.vulnerabilities) found.set(cve.id, severity(cve));
      total = page.totalResults;
      start += 2000;
    }
    return found;
  });

async function advisories(repo, version) {
  const list = await cached(`advisories ${repo}`, async () => {
    const out = [];
    let url = `https://api.github.com/repos/${repo}/security-advisories?per_page=100`;
    while (url) {
      const r = await request(url);
      if (!r.ok) throw new Error(`${url}: HTTP ${r.status}`);
      out.push(...(await r.json()));
      url = /<(https:\/\/api\.github\.com\/[^>]+)>; rel="next"/.exec(r.headers.get('link') ?? '')?.[1];
    }
    return out;
  });
  const found = new Map();
  for (const a of list.filter((x) => !x.withdrawn_at && /^GHSA(-\w{4}){3}$/.test(x.ghsa_id))) {
    for (const v of a.vulnerabilities ?? []) {
      const range = v.vulnerable_version_range ?? '';
      const hit = inRange(version, range);
      if (hit === null && !/alpha|beta|rc/i.test(range)) throw new Error(`${a.ghsa_id}: range "${range}" not understood`);
      if (hit) found.set(a.ghsa_id, a.severity ?? 'unrated');
    }
  }
  return found;
}

// ---------------------------------------------------------------- Nix

export async function nixpkgsRevision() {
  const rev = (await text('https://channels.nixos.org/nixpkgs-unstable/git-revision')).trim();
  if (!/^[0-9a-f]{40}$/.test(rev)) throw new Error('nixpkgs-unstable: no revision');
  return rev;
}

export async function nixPackages(rev, attrs) {
  for (const a of attrs) if (!/^[A-Za-z][\w-]*(\.[A-Za-z][\w-]*)?$/.test(a)) throw new Error(`bad Nix attribute ${a}`);
  const get = `set: path: builtins.foldl' (a: k: if builtins.isAttrs a && a ? \${k} then a.\${k} else throw "missing") set path`;
  const apply = `set: let
    get = ${get};
    one = path: let r = builtins.tryEval (let d = get set path; v = { version = d.version or ""; out = d.out.outPath; }; in builtins.deepSeq v v);
      in if r.success then { version = r.value.version; out = builtins.unsafeDiscardStringContext r.value.out; } else null;
  in { ${attrs.map((a) => `${JSON.stringify(a)} = one ${`[ ${a.split('.').map((p) => JSON.stringify(p)).join(' ')} ]`};`).join(' ')} }`;
  const args = ['--extra-experimental-features', 'nix-command flakes', 'eval', '--json', `github:NixOS/nixpkgs/${rev}#legacyPackages.aarch64-darwin`, '--apply', apply];
  const { stdout } = await run('nix', args, { maxBuffer: 1 << 24 });
  return Object.fromEntries(
    Object.entries(JSON.parse(stdout)).map(([a, d]) => [a, d && { version: d.version, hash: /^\/nix\/store\/([a-z0-9]{32})-/.exec(d.out)?.[1] }]),
  );
}

export const inNixCache = (p) => (p?.hash ? exists(`https://cache.nixos.org/${p.hash}.narinfo`) : false);

// ---------------------------------------------------------------- downloads

export async function checkArchive(url, file, sha256) {
  const dir = await mkdtemp(join(tmpdir(), 'localwi-catalog-'));
  try {
    const zip = url.endsWith('.zip');
    const path = join(dir, zip ? 'a.zip' : 'a.tgz');
    const r = await request(url, { timeout: 20 * 60_000 });
    if (!r.ok) throw new Error(`${url}: HTTP ${r.status}`);
    const hash = createHash('sha256');
    const tee = new Transform({
      transform(chunk, _, done) {
        hash.update(chunk);
        done(null, chunk);
      },
    });
    await pipeline(r.body, tee, createWriteStream(path));
    const got = hash.digest('hex');
    if (sha256 && got !== sha256) throw new Error(`${url}: its SHA-256 is ${got}, the project publishes ${sha256}`);
    const { stdout } = await run(zip ? 'unzip' : 'tar', [zip ? '-Z1' : '-tzf', path], { maxBuffer: 1 << 28 });
    if (!stdout.split(/\r?\n/).some((l) => l.split('/').at(-1).toLowerCase() === file)) throw new Error(`${url}: no ${file} inside`);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}
