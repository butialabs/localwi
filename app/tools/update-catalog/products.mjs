// What the catalog lists, and how each product names its downloads.
//
//   service     the catalog file
//   exe         the program that must be in the download
//   vuln        {osv} package in OSV.dev, else {cpe} in the NVD (OSV has no MySQL) or the
//               {advisories} of a GitHub repository (nor RustFS)
//   supported   which endoflife.date releases may be listed
//   build       platform -> (version) => {url, folder, sha256?, ...}, or null when there is none
//   versions    platform -> versions on offer, when endoflife.date isn't where to ask
//   nix         line -> nixpkgs attribute (macOS)
//   majors      'report': new majors are only mentioned, `why` says the reason
//   note        added to the pull request when a new major is proposed

import { asset, exists, lifecycle, phpForWindows, peclForWindows, releases } from './sources.mjs';

export const PECL = ['apcu', 'imagick', 'mongodb', 'redis'];

const at = (make) => async (version) => {
  const d = make(version);
  return (await exists(d.url)) ? d : null;
};

const gh = (repo, file, folder) => async (version) => {
  const r = (await releases(repo)).find((x) => x.version === version);
  const a = r && asset(r, file(version));
  return a ? { ...a, folder: folder(version) } : null;
};
const tags = (repo) => async () => (await releases(repo)).map((r) => r.version);

async function phpWindows(version) {
  const p = (await phpForWindows()).find((x) => x.version === version);
  if (!p) return null;
  const pecl = {};
  for (const ext of PECL) {
    const url = await peclForWindows(ext, p.line, p.vs);
    if (url) pecl[ext] = url;
  }
  const xdebug = await peclForWindows('xdebug', p.line, p.vs);
  return {
    url: p.url,
    sha256: p.sha256,
    folder: `php-${version}-nts-Win32-${p.vs}-x64`,
    ...(xdebug && { xdebug }),
    ...(Object.keys(pecl).length && { pecl }),
  };
}

const x = (line) => line.replace('.', '');
const MAILPIT = 'axllent/mailpit';
const RUSTFS = 'rustfs/rustfs';
const REDIS = 'redis-windows/redis-windows';

export const PRODUCTS = {
  Nginx: {
    service: 'nginx',
    exe: 'nginx',
    vuln: { osv: 'Bitnami:nginx' },
    supported: (r) => Number(r.version.split('.')[1]) % 2 === 0,
    build: { 'windows-x64': at((v) => ({ url: `https://nginx.org/download/nginx-${v}.zip`, folder: `nginx-${v}` })) },
    nix: () => 'nginx',
  },
  PHP: {
    service: 'php',
    exe: 'php-cgi',
    vuln: { osv: 'Bitnami:php' },
    versions: { 'windows-x64': async () => (await phpForWindows()).map((p) => p.version) },
    build: { 'windows-x64': phpWindows },
    nix: (line) => `php${x(line)}`,
  },
  MySQL: {
    service: 'mysql',
    exe: 'mysqld',
    vuln: { cpe: 'oracle:mysql_server' },
    supported: (r) => r.lts,
    build: {
      'windows-x64': at((v) => ({
        url: `https://cdn.mysql.com/archives/mysql-${v.split('.').slice(0, 2).join('.')}/mysql-${v}-winx64.zip`,
        folder: `mysql-${v}-winx64`,
      })),
    },
    nix: (line) => `mysql${x(line)}`,
  },
  MariaDB: {
    service: 'mysql',
    exe: 'mysqld',
    vuln: { osv: 'Bitnami:mariadb' },
    supported: (r) => r.lts,
    build: {
      'windows-x64': at((v) => ({ url: `https://archive.mariadb.org/mariadb-${v}/winx64-packages/mariadb-${v}-winx64.zip`, folder: `mariadb-${v}-winx64` })),
    },
    nix: (line) => `mariadb_${x(line)}`,
  },
  PostgreSQL: {
    service: 'postgresql',
    exe: 'postgres',
    vuln: { osv: 'Bitnami:postgresql' },
    majors: 'report',
    why: 'every PostgreSQL uses the same data folder (data/postgresql), and a new major cannot open the data of an older one',
    build: { 'windows-x64': at((v) => ({ url: `https://get.enterprisedb.com/postgresql/postgresql-${v}-1-windows-x64-binaries.zip`, folder: `postgresql-${v}` })) },
    nix: (line) => `postgresql_${line}`,
  },
  MongoDB: {
    service: 'mongodb',
    exe: 'mongod',
    vuln: { osv: 'Bitnami:mongodb' },
    // X.0 only: the minors in between live for a few months.
    supported: (r) => r.line.endsWith('.0'),
    note: 'MongoDB versions share one data folder, and a new major opens only the data of the major right before it.',
    build: {
      'windows-x64': at((v) => ({ url: `https://fastdl.mongodb.org/windows/mongodb-windows-x86_64-${v}.zip`, folder: `mongodb-${v}` })),
      'macos-arm64': at((v) => ({ url: `https://fastdl.mongodb.org/osx/mongodb-macos-arm64-${v}.tgz`, folder: `mongodb-${v}` })),
    },
  },
  Redis: {
    service: 'redis',
    exe: 'redis-server',
    vuln: { osv: 'Bitnami:redis' },
    versions: { 'windows-x64': tags(REDIS) },
    build: { 'windows-x64': gh(REDIS, (v) => `Redis-${v}-Windows-x64-msys2.zip`, (v) => `Redis-${v}-Windows-x64-msys2`) },
    nix: () => 'redis',
  },
  Memcached: {
    service: 'memcached',
    exe: 'memcached',
    vuln: { osv: 'Bitnami:memcached' },
    versions: { 'windows-x64': async () => [] },
    build: {},
    nix: () => 'memcached',
  },
  Mailpit: {
    service: 'mailpit',
    exe: 'mailpit',
    vuln: { osv: `Go:github.com/${MAILPIT}` },
    versions: { '*': tags(MAILPIT) },
    build: {
      'windows-x64': gh(MAILPIT, () => 'mailpit-windows-amd64.zip', (v) => v),
      'windows-arm64': gh(MAILPIT, () => 'mailpit-windows-arm64.zip', (v) => v),
      'macos-arm64': gh(MAILPIT, () => 'mailpit-darwin-arm64.tar.gz', (v) => v),
    },
  },
  RustFS: {
    service: 'rustfs',
    exe: 'rustfs',
    vuln: { advisories: RUSTFS },
    versions: { '*': tags(RUSTFS) },
    build: {
      'windows-x64': gh(RUSTFS, (v) => `rustfs-windows-x86_64-v${v}.zip`, (v) => `rustfs-${v}`),
      'macos-arm64': gh(RUSTFS, (v) => `rustfs-macos-aarch64-v${v}.zip`, (v) => `rustfs-${v}`),
    },
  },
};

export async function supported(name) {
  const p = PRODUCTS[name];
  if (p.versions?.['*']) return null;
  return (await lifecycle(name)).filter((r) => p.supported?.(r) ?? true);
}
