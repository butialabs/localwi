// Versions, the catalog files' format, and the rules that need no network.

export const PLATFORMS = ['windows-x64', 'windows-arm64', 'macos-arm64'];

export const isVersion = (v) => typeof v === 'string' && /^\d+(\.\d+){1,3}$/.test(v);

export function cmp(a, b) {
  const [x, y] = [a, b].map((v) => v.split('.').map(Number));
  for (let i = 0; i < Math.max(x.length, y.length); i++) {
    const d = (x[i] ?? 0) - (y[i] ?? 0);
    if (d) return Math.sign(d);
  }
  return 0;
}

const DEPTH = { PHP: 2, MySQL: 2, MariaDB: 2, MongoDB: 2 };
export const lineOf = (name, version) => version.split('.').slice(0, DEPTH[name] ?? 1).join('.');

// ---------------------------------------------------------------- files

const inline = (v) =>
  v !== null && typeof v === 'object'
    ? `{${Object.entries(v).map(([k, x]) => `${JSON.stringify(k)}: ${inline(x)}`).join(', ')}}`
    : JSON.stringify(v);

export function format(file) {
  const packages = file.packages.map(({ downloads, ...head }) => {
    const first = Object.entries(head).map(([k, v]) => `${JSON.stringify(k)}: ${inline(v)}`).join(', ');
    const list = Object.entries(downloads).map(([k, v]) => `        ${JSON.stringify(k)}: ${inline(v)}`).join(',\n');
    return `    {\n      ${first},\n      "downloads": {\n${list}\n      }\n    }`;
  });
  return `{\n  "service": ${JSON.stringify(file.service)},\n  "packages": [\n${packages.join(',\n')}\n  ]\n}\n`;
}

export const items = (file) =>
  file.packages.flatMap((pkg) => Object.entries(pkg.downloads).map(([platform, download]) => ({ pkg, platform, download, name: pkg.name, version: pkg.version })));

export function prune(file) {
  const all = items(file);
  const gone = all.filter((old) =>
    all.some(
      (n) =>
        n.name === old.name &&
        n.platform === old.platform &&
        lineOf(n.name, n.version) === lineOf(old.name, old.version) &&
        (!n.pkg.min_app || n.pkg.min_app === old.pkg.min_app) &&
        cmp(n.version, old.version) > 0,
    ),
  );
  for (const g of gone) delete g.pkg.downloads[g.platform];
  file.packages = file.packages.filter((p) => Object.keys(p.downloads).length);
  return gone;
}

export function replace(file, changes) {
  file.packages = file.packages.flatMap((pkg) => {
    const groups = new Map();
    for (const [platform, download] of Object.entries(pkg.downloads)) {
      const c = changes.find((x) => x.item.pkg === pkg && x.item.platform === platform);
      const version = c?.version ?? pkg.version;
      if (!groups.has(version)) groups.set(version, {});
      groups.get(version)[platform] = c?.download ?? download;
    }
    return [...groups].map(([version, downloads]) => ({ ...pkg, version, downloads }));
  });
}

export function add(file, news) {
  const made = new Map();
  for (const n of news) {
    const key = `${n.name} ${n.version}`;
    if (!made.has(key)) made.set(key, { name: n.name, version: n.version, downloads: {} });
    made.get(key).downloads[n.platform] = n.download;
  }
  file.packages.unshift(...[...made.values()].sort((a, b) => cmp(b.version, a.version)));
}

export function newLines(name, listed, lines) {
  const top = listed.map((v) => lineOf(name, v)).sort(cmp).at(-1);
  return lines.filter((l) => top === undefined || cmp(l, top) > 0);
}

// ---------------------------------------------------------------- vulnerabilities

export const fixedBy = (now, next) => [...now].filter(([id]) => !next.has(id)).map(([id, severity]) => ({ id, severity }));

export function inRange(version, range) {
  if (/^all( versions)?$/i.test(range.trim())) return true;
  let inside = true;
  for (const part of range.split(',').map((p) => p.trim()).filter(Boolean)) {
    const m = /^(<=|>=|<|>|=)?\s*v?(\d+(?:\.\d+)*)(-\S+)?$/.exec(part);
    if (!m) return null;
    const [, op = '=', base, pre] = m;
    // A stable version comes after the pre-releases of the same number.
    const d = cmp(version, base) || (pre ? 1 : 0);
    inside &&= { '<': d < 0, '<=': d <= 0, '>': d > 0, '>=': d >= 0, '=': d === 0 }[op];
  }
  return inside;
}

export function officialSources(rust) {
  const block = /OFFICIAL_SOURCES: &\[&str\] = &\[([^\]]*)\]/.exec(rust)?.[1] ?? '';
  const list = [...block.replace(/\/\/.*$/gm, '').matchAll(/"([^"]+)"/g)].map((m) => m[1]);
  if (!list.length) throw new Error('OFFICIAL_SOURCES not found in src/catalog.rs');
  return list;
}

export const isOfficial = (url, sources) => sources.some((s) => url.toLowerCase().startsWith(`https://${s}/`));
