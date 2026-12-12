// Looks for versions the catalog (app/catalog/*.json) should offer. Run weekly by
// .github/workflows/catalog.yml, which turns the changes into pull requests.
//
//   node update.mjs --mode security   replace versions that have known vulnerabilities fixed in a
//                                     newer one of the same major, and keep one version per major
//   node update.mjs --mode major      add the new majors
//   node update.mjs --mode prune      only keep one version per major (works offline)
//
//   --dry-run            change no file
//   --no-download        don't download and check the new files
//   --report <file>      write the report there too
//   --platforms a,b      only these (windows-x64, windows-arm64, macos-arm64)
//   --services a,b       only these (php, mysql...)
//
// macOS versions from Nix need `nix`. Exit code: 0, or 2 when something couldn't be checked
// (the report says what; what could be checked is still written).

import { readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { parseArgs } from 'node:util';
import { PLATFORMS, add, cmp, fixedBy, format, isOfficial, isVersion, items, lineOf, newLines, officialSources, prune, replace } from './lib.mjs';
import { PECL, PRODUCTS, supported } from './products.mjs';
import { checkArchive, inNixCache, nixPackages, nixpkgsRevision, vulnerabilities } from './sources.mjs';

const { values: opt } = parseArgs({
  options: {
    mode: { type: 'string' },
    'dry-run': { type: 'boolean' },
    'no-download': { type: 'boolean' },
    report: { type: 'string' },
    platforms: { type: 'string' },
    services: { type: 'string' },
  },
});
if (!['security', 'major', 'prune'].includes(opt.mode)) {
  console.error('usage: node update.mjs --mode security|major|prune [--dry-run] [--no-download] [--report file]');
  process.exit(1);
}

const app = new URL('../../', import.meta.url);
const sources = officialSources(readFileSync(new URL('src/catalog.rs', app), 'utf8'));
const platforms = opt.platforms?.split(',') ?? PLATFORMS;
const files = readdirSync(new URL('catalog/', app))
  .filter((f) => f.endsWith('.json') && (!opt.services || opt.services.split(',').includes(f.slice(0, -5))))
  .map((f) => {
    const url = new URL(`catalog/${f}`, app);
    return { url, data: JSON.parse(readFileSync(url, 'utf8')) };
  });

const report = { updates: [], added: [], removed: [], unfixed: [], notes: [], unchecked: [] };
const say = (name, platform, version) => `${name} ${version} (${platform})`;
async function attempt(what, fn) {
  try {
    return await fn();
  } catch (e) {
    const why = String(e.stderr?.trim().split('\n').at(-1) || e.message).slice(0, 300);
    console.error(`not checked: ${what}: ${why}`);
    report.unchecked.push(`${what}: ${why}`);
    return undefined;
  }
}

// ---------------------------------------------------------------- macOS packages from Nix

let nixState;
function nix() {
  nixState ??= (async () => {
    const attrs = new Set();
    for (const { data } of files) for (const i of items(data)) if (i.download.nix) attrs.add(i.download.nix);
    for (const [name, p] of Object.entries(PRODUCTS)) {
      if (!p.nix || !files.some((f) => f.data.service === p.service)) continue;
      for (const r of await supported(name)) if (!r.eol) attrs.add(p.nix(r.line));
    }
    for (const a of [...attrs]) if (/^php\d+$/.test(a)) for (const e of ['xdebug', ...PECL]) attrs.add(`${a}Extensions.${e}`);
    const rev = await nixpkgsRevision();
    return { rev, packages: await nixPackages(rev, [...attrs]) };
  })();
  return nixState;
}

async function fromNix(name, attr) {
  const { rev, packages } = await nix();
  const p = packages[attr];
  if (!p || !isVersion(p.version)) return null;
  if (!(await inNixCache(p))) {
    report.notes.push(`${say(name, 'macos-arm64', p.version)} isn't in cache.nixos.org yet.`);
    return null;
  }
  const download = { url: `https://github.com/NixOS/nixpkgs/archive/${rev}.tar.gz`, nix: attr, folder: `${name.toLowerCase()}-${p.version}` };
  if (name === 'PHP') {
    const ok = [];
    for (const e of ['xdebug', ...PECL]) {
      if (await inNixCache(packages[`${attr}Extensions.${e}`])) ok.push(e);
      else report.notes.push(`${say(name, 'macos-arm64', p.version)} has no ${e} in cache.nixos.org, so it is listed without it.`);
    }
    if (ok.includes('xdebug')) download.xdebug = `${attr}Extensions.xdebug`;
    const pecl = ok.filter((e) => e !== 'xdebug');
    if (pecl.length) download.pecl = Object.fromEntries(pecl.map((e) => [e, `${attr}Extensions.${e}`]));
  }
  return { version: p.version, download };
}

// ---------------------------------------------------------------- finding versions

const usesNix = (name, platform) => platform === 'macos-arm64' && PRODUCTS[name].nix;

async function offered(name, platform, line) {
  const p = PRODUCTS[name];
  const own = p.versions?.[platform] ?? p.versions?.['*'];
  const list = own ? await own() : (await supported(name)).map((r) => r.version);
  return list.filter((v) => lineOf(name, v) === line).sort(cmp).reverse();
}

async function newest(name, platform, line, current) {
  if (usesNix(name, platform)) {
    const found = await fromNix(name, PRODUCTS[name].nix(line));
    return found && lineOf(name, found.version) === line && (!current || cmp(found.version, current) > 0) ? found : null;
  }
  const build = PRODUCTS[name].build[platform];
  if (!build) return null;
  const tried = new Set();
  for (const top of (await offered(name, platform, line)).slice(0, 10)) {
    const nums = top.split('.').map(Number);
    for (let back = 0; back <= 5 && nums.at(-1) - back >= 0; back++) {
      const version = [...nums.slice(0, -1), nums.at(-1) - back].join('.');
      if (tried.has(version) || (current && cmp(version, current) <= 0)) continue;
      tried.add(version);
      const made = await build(version);
      if (!made) continue;
      const { sha256, ...download } = made;
      return { version, download, sha256 };
    }
  }
  return null;
}

async function verify(name, platform, found) {
  const { download, sha256 } = found;
  const urls = [download.url, ...(download.nix ? [] : [download.xdebug, ...Object.values(download.pecl ?? {})])].filter(Boolean);
  for (const u of urls) if (!isOfficial(u, sources)) throw new Error(`${u} isn't in OFFICIAL_SOURCES`);
  if (download.nix || opt['no-download']) return;
  const exe = PRODUCTS[name].exe + (platform.startsWith('windows') ? '.exe' : '');
  await checkArchive(download.url, exe, sha256);
}

// ---------------------------------------------------------------- modes

function pruneAll() {
  for (const { data } of files) for (const g of prune(data)) report.removed.push(say(g.name, g.platform, g.version));
}

async function security(data) {
  const changes = [];
  for (const item of items(data).filter((i) => platforms.includes(i.platform))) {
    const { name, version, platform } = item;
    const what = say(name, platform, version);
    await attempt(what, async () => {
      const source = PRODUCTS[name].vuln;
      const now = await vulnerabilities(source, version);
      console.error(`${what}: ${now.size} known vulnerabilities`);
      if (!now.size) return;
      const line = lineOf(name, version);
      const found = await newest(name, platform, line, version);
      const fixed = found ? fixedBy(now, await vulnerabilities(source, found.version)) : [];
      if (!fixed.length) {
        report.unfixed.push(`${what}: ${now.size} known, ${found ? `none fixed in ${found.version}` : 'no newer version of this major to download'}.`);
        return;
      }
      const build = (d) => d.folder.replace(/^php-[\d.]+/, '');
      if (name === 'PHP' && !found.download.nix && build(found.download) === build(item.download)) {
        const { xdebug, pecl } = item.download;
        found.download = { url: found.download.url, folder: found.download.folder, ...(xdebug && { xdebug }), ...(pecl && { pecl }) };
      }
      await verify(name, platform, found);
      changes.push({ item, ...found });
      report.updates.push({ name, platform, from: version, to: found.version, fixed });
    });
  }
  replace(data, changes);
}

async function major(data) {
  const news = [];
  for (const [name, p] of Object.entries(PRODUCTS).filter(([, x]) => x.service === data.service)) {
    for (const platform of platforms.filter((x) => p.build[x] || usesNix(name, x))) {
      await attempt(`new majors of ${name} (${platform})`, async () => {
        const listed = items(data).filter((i) => i.name === name && i.platform === platform).map((i) => i.version);
        const known = await supported(name);
        const lines = known ? known.filter((r) => !r.eol).map((r) => r.line) : (await p.versions['*']()).map((v) => lineOf(name, v));
        for (const line of newLines(name, listed, [...new Set(lines)])) {
          if (p.majors === 'report') {
            report.notes.push(`${name} ${line} is out (${platform}) but isn't proposed: ${p.why}.`);
            continue;
          }
          const found = await newest(name, platform, line);
          if (!found) {
            report.notes.push(`${name} ${line} is out but has no download for ${platform} yet.`);
            continue;
          }
          await verify(name, platform, found);
          news.push({ name, platform, ...found });
          report.added.push({ name, platform, version: found.version, note: p.note });
        }
      });
    }
  }
  if (news.length) add(data, news);
}

async function endOfLife() {
  for (const { data } of files) {
    const seen = new Set();
    for (const { name, version } of items(data)) {
      const line = lineOf(name, version);
      if (seen.has(`${name} ${line}`)) continue;
      seen.add(`${name} ${line}`);
      await attempt(`support of ${name} ${line}`, async () => {
        const of = (await supported(name))?.filter((r) => r.line === line) ?? [];
        if (of.length && of.every((r) => r.eol)) report.notes.push(`${name} ${line} no longer gets updates from its project. It stays listed; remove it by hand if it should go.`);
      });
    }
  }
}

if (opt.mode !== 'major') pruneAll();
if (opt.mode === 'security') {
  for (const { data } of files) await security(data);
  await endOfLife();
}
if (opt.mode === 'major') for (const { data } of files) await major(data);

// ---------------------------------------------------------------- results

const LEVELS = ['critical', 'high', 'medium', 'low'];
function fixes(fixed) {
  const rank = (s) => (LEVELS.indexOf(s) + 1 || 9);
  const sorted = [...fixed].sort((a, b) => rank(a.severity) - rank(b.severity) || (a.id < b.id ? 1 : -1));
  const link = ({ id, severity }) => `[${id}](${id.startsWith('CVE') ? `https://nvd.nist.gov/vuln/detail/${id}` : id.startsWith('GHSA') ? `https://github.com/advisories/${id}` : `https://osv.dev/vulnerability/${id}`}) ${severity}`;
  const counts = LEVELS.map((l) => [l, fixed.filter((f) => f.severity === l).length]).filter(([, n]) => n).map(([l, n]) => `${n} ${l}`);
  return `${fixed.length}${counts.length ? ` (${counts.join(', ')})` : ''}: ${sorted.slice(0, 5).map(link).join(', ')}${fixed.length > 5 ? '...' : ''}`;
}
const unique = (list) => [...new Set(list)];
const section = (title, lines) => (lines.length ? `### ${title}\n\n${unique(lines).map((l) => `- ${l}`).join('\n')}\n` : '');

const markdown =
  [
    report.updates.length &&
      `### Security updates\n\n| Service | Platform | Listed | New | Vulnerabilities fixed |\n|---|---|---|---|---|\n${report.updates
        .map((u) => `| ${u.name} | ${u.platform} | ${u.from} | **${u.to}** | ${fixes(u.fixed)} |`)
        .join('\n')}\n`,
    section('New majors', report.added.map((a) => `${say(a.name, a.platform, a.version)}${a.note ? `. ${a.note}` : ''}`)),
    section('Removed: a higher version of the same major is listed', report.removed),
    section('Vulnerable, with no fix to offer', report.unfixed),
    section('For your information', report.notes),
    section('Not checked (the lookup failed)', report.unchecked),
  ]
    .filter(Boolean)
    .join('\n') || 'Nothing to change.\n';

if (!opt['dry-run']) for (const { url, data } of files) if (readFileSync(url, 'utf8').replaceAll('\r\n', '\n') !== format(data)) writeFileSync(url, format(data));
if (opt.report) writeFileSync(opt.report, markdown);
console.log(markdown);
process.exitCode = report.unchecked.length ? 2 : 0;
