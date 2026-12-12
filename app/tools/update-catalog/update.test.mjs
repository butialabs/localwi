import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { test } from 'node:test';
import { add, cmp, fixedBy, format, inRange, isOfficial, isVersion, items, lineOf, newLines, officialSources, prune, replace } from './lib.mjs';
import { PRODUCTS } from './products.mjs';
import { addVulnerability } from './sources.mjs';

const app = new URL('../../', import.meta.url);
const pkg = (name, version, ...platforms) => ({ name, version, downloads: Object.fromEntries(platforms.map((p) => [p, { url: `https://x/${version}`, folder: version }])) });
const versions = (file) => file.packages.map((p) => `${p.version} ${Object.keys(p.downloads).join('+')}`);

test('versions', () => {
  assert.equal(cmp('17.2', '17.12'), -1);
  assert.equal(cmp('8.6.1', '8.6.1.1'), -1);
  assert.equal(cmp('1.30.0', '1.30'), 0);
  assert.ok(isVersion('5.0.14.1'));
  for (const bad of ['1', 'v1.2', '1.2-rc1', '1.2.3;ls', '../1.2', null]) assert.ok(!isVersion(bad), String(bad));
});

test('what a major is', () => {
  assert.equal(lineOf('PHP', '8.4.12'), '8.4');
  assert.equal(lineOf('MariaDB', '10.11.10'), '10.11');
  assert.equal(lineOf('Nginx', '1.28.0'), '1');
  assert.equal(lineOf('PostgreSQL', '17.2'), '17');
  assert.deepEqual(newLines('PHP', ['8.1.31', '8.4.12'], ['8.6', '8.5', '8.4', '8.2']), ['8.6', '8.5']);
  assert.deepEqual(newLines('MariaDB', ['11.8.9', '10.11.10'], ['12.3', '11.8', '11.4']), ['12.3']);
});

test('the files keep their format', () => {
  for (const f of readdirSync(new URL('catalog/', app))) {
    const text = readFileSync(new URL(`catalog/${f}`, app), 'utf8').replaceAll('\r\n', '\n');
    assert.equal(format(JSON.parse(text)), text, f);
  }
});

test('every listed package is a known product', () => {
  for (const f of readdirSync(new URL('catalog/', app))) {
    const data = JSON.parse(readFileSync(new URL(`catalog/${f}`, app), 'utf8'));
    for (const { name } of data.packages) assert.equal(PRODUCTS[name]?.service, data.service, name);
  }
});

test('one version per major and platform', () => {
  const file = {
    service: 'x',
    packages: [pkg('Nginx', '1.29.4', 'windows-x64'), pkg('Nginx', '1.28.0', 'windows-x64'), pkg('Nginx', '1.28.3', 'macos-arm64'), pkg('PHP', '8.4.1', 'windows-x64'), pkg('PHP', '8.3.9', 'windows-x64')],
  };
  assert.equal(prune(file).length, 1);
  assert.deepEqual(versions(file), ['1.29.4 windows-x64', '1.28.3 macos-arm64', '8.4.1 windows-x64', '8.3.9 windows-x64']);
  const gated = { service: 'x', packages: [{ ...pkg('Redis', '8.2.0', 'windows-x64'), min_app: '2.0.0' }, pkg('Redis', '8.0.0', 'windows-x64')] };
  assert.equal(prune(gated).length, 0);
});

test('replacing and adding', () => {
  const file = { service: 'x', packages: [pkg('MongoDB', '8.0.4', 'windows-x64', 'macos-arm64')] };
  const [win] = items(file);
  replace(file, [{ item: win, version: '8.0.9', download: { url: 'u', folder: 'f' } }]);
  assert.deepEqual(versions(file), ['8.0.9 windows-x64', '8.0.4 macos-arm64']);
  const both = { service: 'x', packages: [pkg('MongoDB', '8.0.4', 'windows-x64', 'macos-arm64')] };
  replace(both, items(both).map((item) => ({ item, version: '8.0.9', download: {} })));
  assert.deepEqual(versions(both), ['8.0.9 windows-x64+macos-arm64']);
  add(both, ['windows-x64', 'macos-arm64'].map((platform) => ({ name: 'MongoDB', version: '9.0.1', platform, download: {} })));
  assert.deepEqual(versions(both), ['9.0.1 windows-x64+macos-arm64', '8.0.9 windows-x64+macos-arm64']);
});

test('vulnerabilities', () => {
  assert.deepEqual(fixedBy(new Map([['A', 'high'], ['B', 'low']]), new Map([['B', 'low'], ['C', 'low']])), [{ id: 'A', severity: 'high' }]);
  assert.equal(inRange('1.31.0', '>= 1.30.4, <= 1.31.1'), true);
  assert.equal(inRange('1.31.2', '>= 1.30.4, <= 1.31.1'), false);
  assert.equal(inRange('1.28.1', '<=1.28.1'), true);
  assert.equal(inRange('1.0.1', '= 1.0.1'), true);
  assert.equal(inRange('1.0.1', 'All versions'), true);
  assert.equal(inRange('1.0.0', '<= 1.0.0-beta.8'), false, 'a stable version comes after its betas');
  assert.equal(inRange('1.0.0', '>= 1.0.0-alpha.1, <= 1.0.1'), true);
  assert.equal(inRange('1.0.0', 'alpha.13 - alpha.78'), null);
});

test('one entry per vulnerability', () => {
  const found = new Map();
  addVulnerability(found, { id: 'GO-2026-1', aliases: ['CVE-2026-1', 'GHSA-aaaa-bbbb-cccc'] });
  addVulnerability(found, { id: 'GHSA-aaaa-bbbb-cccc', aliases: ['CVE-2026-1'], database_specific: { severity: 'MODERATE' } });
  addVulnerability(found, { id: 'BIT-php-2026-2', aliases: ['CVE-2026-2'], database_specific: { severity: 'High' } });
  assert.deepEqual([...found], [['CVE-2026-1', 'medium'], ['CVE-2026-2', 'high']]);
});

test('official sites', () => {
  const sources = officialSources(readFileSync(new URL('src/catalog.rs', app), 'utf8'));
  assert.ok(sources.includes('nginx.org') && sources.includes('github.com/nixos/nixpkgs'));
  assert.ok(isOfficial('https://nginx.org/download/nginx-1.30.9.zip', sources));
  for (const bad of ['http://nginx.org/x.zip', 'https://nginx.org.evil.test/x.zip', 'https://github.com/someone/mailpit/x.zip']) assert.ok(!isOfficial(bad, sources));
});
