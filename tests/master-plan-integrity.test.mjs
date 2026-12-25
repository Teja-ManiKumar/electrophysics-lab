import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, readdirSync, existsSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import path from 'node:path';
import { createHash } from 'node:crypto';

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.join(here, '..');

const DATA_TREES = [
  'data/reference-library',
  'data/cad-specs',
  'data/curriculum',
];

const PROVENANCE_TAG = /"provenance_status"\s*:\s*"verified_offline_standard"/;
const UNITS_TAG = /"units"\s*:|"(length|mass|time|temperature|current)"\s*:\s*"/;

/** Every data JSON matches its SHA-256 manifest, has provenance + SI units, zero NaN. */
for (const tree of DATA_TREES) {
  test(`integrity: ${tree} matches its SHA-256 MANIFEST`, () => {
    const manifest = JSON.parse(readFileSync(path.join(root, tree, 'MANIFEST.json'), 'utf8'));
    assert.equal(manifest.format, 'invention-lab/reference-library-manifest/1');
    const diskFiles = readdirSync(path.join(root, tree)).filter((f) => f.endsWith('.json') && f !== 'MANIFEST.json').sort();
    const manifestFiles = manifest.files.map((f) => f.file).sort();
    assert.deepEqual(manifestFiles, diskFiles, 'manifest lists exactly the on-disk JSON files');
    for (const entry of manifest.files) {
      const raw = readFileSync(path.join(root, tree, entry.file));
      const actual = createHash('sha256').update(raw).digest('hex');
      assert.equal(actual, entry.sha256, `${tree}/${entry.file} bytes match manifest SHA-256`);
      assert.equal(raw.length, entry.size_bytes, `${tree}/${entry.file} size matches manifest`);
    }
  });

  test(`integrity: ${tree} JSONs parse, carry provenance, no NaN/placeholder values`, () => {
    const files = readdirSync(path.join(root, tree)).filter((f) => f.endsWith('.json') && f !== 'MANIFEST.json');
    assert.ok(files.length > 0, `${tree} is not empty`);
    for (const f of files) {
      const raw = readFileSync(path.join(root, tree, f), 'utf8');
      const json = JSON.parse(raw); // throws on invalid JSON
      assert.equal(JSON.stringify(json).includes('NaN'), false, `${tree}/${f} contains NaN literal`);
      assert.equal(JSON.stringify(json).toLowerCase().includes('"todo": true'), false, `${tree}/${f} is a placeholder`);
      if (f !== 'MANIFEST.json') {
        assert.match(raw, PROVENANCE_TAG, `${tree}/${f} carries provenance_status verified_offline_standard`);
        assert.match(raw, UNITS_TAG, `${tree}/${f} declares units`);
        assert.match(raw, /"source_citation"/, `${tree}/${f} cites its authoritative source`);
      }
    }
  });
}

/** Every JSON Schema in docs/master-plan/schemas/ is valid JSON with $schema. */
test('integrity: all master-plan JSON Schemas are valid JSON with $schema + required keys', () => {
  const schemaDir = path.join(root, 'docs', 'master-plan', 'schemas');
  assert.ok(existsSync(schemaDir), 'schemas directory exists');
  const files = readdirSync(schemaDir).filter((f) => f.endsWith('.json'));
  assert.ok(files.length >= 4, 'at least the 4 core schemas exist');
  for (const f of files) {
    const json = JSON.parse(readFileSync(path.join(schemaDir, f), 'utf8'));
    assert.equal(json.$schema, 'https://json-schema.org/draft/2020-12/schema', `${f} pins draft 2020-12`);
    assert.ok(json.type === 'object', `${f} root type is object`);
    assert.ok(Array.isArray(json.required), `${f} declares required keys`);
  }
});

const plan = path.join(root, 'docs', 'master-plan');
const phases = path.join(plan, 'phases');
const phase07 = 'PHASE_07_PHOTOREALISTIC_STUDIO_RENDERING.md';
const phase08 = 'PHASE_08_NATIVE_RUST_KERNEL_AND_LIVE_STUDIOS.md';
const phase09 = 'PHASE_09_STATISTICAL_BUILD_SUCCESS.md';
const phase10 = 'PHASE_10_EMBEDDED_BOARD_MCU_SENSORS.md';

function headingAnchor(heading) {
  return heading.trim().toLowerCase().replace(/[^\p{L}\p{N}_ -]/gu, '').replace(/ /g, '-');
}

test('integrity: the ledger has one row per work package and the v4 baseline stays verified', () => {
  const ledger = readFileSync(path.join(plan, '05_ACCEPTANCE_LEDGER.md'), 'utf8');
  const rows = [...ledger.matchAll(/^\| (WP-(?:0A|\d+)\.\d+) \|[^|]*\| (\w+) \| ([^|]*)\|([^|]*)\|(.*)\|[ \t]*$/gm)];
  const byId = new Map(rows.map(([, id, status, dependencies, verification, evidence]) =>
    [id, { status, dependencies: dependencies.trim(), verification, evidence }]));
  assert.equal(rows.length, 57, 'the v5.1 standalone lock defines 57 work packages');
  assert.equal(rows.length, byId.size, 'duplicate work package rows');
  const isV5Plus = (id) => /^WP-(?:7|8|9|10)\./.test(id);
  assert.equal([...byId.keys()].filter((id) => !isV5Plus(id)).length, 39);

  for (const [id, row] of byId) {
    assert.ok(['VERIFIED', 'IN_PROGRESS', 'NOT_STARTED'].includes(row.status), `${id} has a valid status`);
    if (!isV5Plus(id)) assert.equal(row.status, 'VERIFIED', `${id} is a verified v4 baseline`);
  }

  for (const file of readdirSync(phases).filter((file) => /^PHASE_.*\.md$/.test(file))) {
    const playbook = readFileSync(path.join(phases, file), 'utf8');
    for (const id of new Set(playbook.match(/WP-(?:0A|\d+)\.\d+/g))) {
      assert.ok(byId.has(id), `${id} from ${file} has a ledger row`);
    }
  }

  const phase7Ids = ['WP-7.1', 'WP-7.2', 'WP-7.3', 'WP-7.4', 'WP-7.5'];
  const dependencies = {
    'WP-7.1': 'WP-6.5',
    'WP-7.2': 'WP-6.5',
    'WP-7.3': 'WP-7.1, WP-7.2',
    'WP-7.4': 'WP-7.1, WP-7.2',
    'WP-7.5': 'WP-7.1, WP-7.2',
    'WP-8.1': phase7Ids.join(', '),
    'WP-8.2': 'WP-8.1',
    'WP-8.3': 'WP-8.1, WP-8.2',
    'WP-8.4': 'WP-8.1',
    'WP-8.5': 'WP-8.2, WP-8.3, WP-8.4',
    'WP-9.1': 'WP-8.1',
    'WP-9.2': 'WP-9.1',
    'WP-9.3': 'WP-9.2',
    'WP-9.4': 'WP-8.5, WP-9.3',
    'WP-10.1': 'WP-8.2, WP-8.5',
    'WP-10.2': 'WP-8.1, WP-10.1',
    'WP-10.3': 'WP-10.2',
    'WP-10.4': 'WP-9.4, WP-10.3',
  };
  for (const [phase, file] of [[7, phase07], [8, phase08], [9, phase09], [10, phase10]]) {
    const playbook = readFileSync(path.join(phases, file), 'utf8');
    const sections = playbook.split(/^## (?=WP-)/m).slice(1);
    const ids = Object.keys(dependencies).filter((id) => id.startsWith(`WP-${phase}.`));
    assert.deepEqual(sections.map((section) => section.split(' ', 1)[0]), ids, file);
    for (const [index, section] of sections.entries()) {
      const id = ids[index];
      const row = byId.get(id);
      assert.equal(row.dependencies, dependencies[id], `${id} follows the locked DAG`);
      assert.match(row.verification, /Playwright.+WebView2|Playwright.+native installer smoke/, `${id} requires desktop verification`);
      if (row.status === 'NOT_STARTED') {
        const anchor = headingAnchor(section.split('\n', 1)[0]);
        assert.ok(row.evidence.includes(`[${id}](phases/${file}#${anchor})`), `${id} links to its exact checklist`);
      }
      for (const label of ['Objective', 'Exact files', 'Interface contracts', 'Failure modes', 'Hard acceptance gates']) {
        assert.ok(section.includes(`**${label}**`), `${id} specifies ${label}`);
      }
      assert.match(section, /^- \[[ x]\] /m, `${id} has a checklist`);
      assert.match(section.split('**Hard acceptance gates**')[1], /Playwright/, `${id} has a UI gate`);
    }
  }
});

test('integrity: Phases 07-10 are indexed and governed by Laws 7 and 8', () => {
  const rules = readFileSync(path.join(plan, '01_BUILDER_RULES.md'), 'utf8');
  assert.match(rules, /^## Law 7 — End-to-End Desktop Visibility\s*$/m);
  assert.match(rules, /^## Law 8 — Standalone Runtime and Open Invention Freedom\s*$/m);
  assert.ok(existsSync(path.join(root, 'CONTRIBUTING.md')), 'CONTRIBUTING.md exists');
  for (const name of ['00_INDEX.md', '02_SYSTEM_ARCHITECTURE.md', '04_ROADMAP_MASTER.md']) {
    const document = readFileSync(path.join(plan, name), 'utf8');
    for (const file of [phase07, phase08, phase09, phase10]) {
      assert.ok(document.includes(`](${'phases/' + file})`), `${name} links to ${file}`);
    }
  }
  for (const file of [phase07, phase08, phase09, phase10]) {
    assert.match(readFileSync(path.join(phases, file), 'utf8'), /\[Law 7\]/, `${file} makes Law 7 explicit`);
  }
  for (const file of [phase09, phase10]) {
    assert.match(readFileSync(path.join(phases, file), 'utf8'), /\[Law 8\]/, `${file} makes Law 8 explicit`);
  }
});

test('integrity: zero broken relative markdown links or heading anchors in docs/master-plan', () => {
  const markdownFiles = (dir) => readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const file = path.join(dir, entry.name);
    if (entry.isDirectory()) return markdownFiles(file);
    return entry.name.endsWith('.md') ? [file] : [];
  });
  const files = markdownFiles(plan);
  assert.ok(files.length >= 17, 'master-plan markdown inventory complete');
  const linkRe = /\]\((?![a-z]+:)([^)#]*)(?:#([^)]*))?\)/gi;
  for (const file of files) {
    const md = readFileSync(file, 'utf8');
    for (const [, relative, anchor] of md.matchAll(linkRe)) {
      const target = relative ? path.resolve(path.dirname(file), relative.trim()) : file;
      const source = path.relative(root, file);
      assert.ok(existsSync(target), `${source} → broken relative link: ${relative}`);
      if (anchor && target.endsWith('.md')) {
        const headings = readFileSync(target, 'utf8').matchAll(/^#{1,6}[ \t]+(.+)$/gm);
        const anchors = Array.from(headings, ([, heading]) => headingAnchor(heading));
        assert.ok(anchors.includes(anchor), `${source} → missing heading: ${relative}#${anchor}`);
      }
    }
  }
});
test('integrity: Sovereign Master Plan V3 and all 13 Track specs cover 100/100 TODOs with zero third-party branding and zero broken links', () => {
  const mpV3Path = path.join(root, 'docs', 'MASTER_PLAN_V3.md');
  const specsDir = path.join(root, 'docs', 'v3-specs');
  assert.ok(existsSync(mpV3Path), 'docs/MASTER_PLAN_V3.md exists');
  assert.ok(existsSync(specsDir), 'docs/v3-specs directory exists');

  const mpV3 = readFileSync(mpV3Path, 'utf8');
  const trackFiles = readdirSync(specsDir)
    .filter((f) => /^TRACK_\d{2}_.*\.md$/.test(f))
    .sort();
  assert.equal(trackFiles.length, 13, 'all 13 V3 track spec files exist (TRACK_00..TRACK_12)');

  const allSpecDocs = [mpV3Path, path.join(specsDir, 'README.md'), ...trackFiles.map((f) => path.join(specsDir, f))];
  const trackText = trackFiles.map((f) => readFileSync(path.join(specsDir, f), 'utf8')).join('\n');

  for (let i = 1; i <= 100; i++) {
    const id = `TODO V3-${String(i).padStart(3, '0')}`;
    assert.ok(mpV3.includes(id), `docs/MASTER_PLAN_V3.md lists ${id}`);
    assert.ok(trackText.includes(`## ${id}`), `docs/v3-specs defines detailed contract for ${id}`);
  }

  const forbiddenCI = [
    'Xyce', 'ngspice', 'Yosys', 'OpenLane', 'OpenROAD', 'OpenSTA', 'KLayout', 'Verilator',
    'Icarus', 'CoSpike', 'Ibex', 'LiteX', 'Chipyard', 'Vortex', 'QuTiP', 'Qiskit', 'Cirq',
    'PyMatching', 'qsim', 'Qualtran', 'OpenFermion', 'PennyLane', 'QICK', 'ARTIQ', 'qBraid',
    'OpenVAF', 'ElmerFEM', 'sigrok', 'KiCad', 'Synopsys', 'Cadence', 'Ansys', 'Keysight',
    'Siemens', 'Palace', 'Netgen', 'Stim',
  ];
  const forbiddenCS = ['Magic'];

  const linkRe = /\]\((?![a-z]+:)([^)#]*)(?:#([^)]*))?\)/gi;
  for (const file of allSpecDocs) {
    const content = readFileSync(file, 'utf8');
    const relSrc = path.relative(root, file);
    for (const brand of forbiddenCI) {
      assert.equal(
        new RegExp(`\\b${brand}\\b`, 'i').test(content),
        false,
        `${relSrc} must not contain third-party software brand '${brand}'`
      );
    }
    for (const brand of forbiddenCS) {
      assert.equal(
        new RegExp(`\\b${brand}\\b`).test(content),
        false,
        `${relSrc} must not contain capitalized third-party brand '${brand}'`
      );
    }
    for (const [, relative] of content.matchAll(linkRe)) {
      if (!relative) continue;
      const target = path.resolve(path.dirname(file), relative.trim());
      assert.ok(existsSync(target), `${relSrc} -> broken relative link: ${relative}`);
    }
  }
});
test('integrity: sovereign naming hygiene across UI sources and public kernel IPC dispatchers (TODO V3-006)', () => {
  const walk = (dir, exts) => readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) return walk(full, exts);
    return exts.some((e) => entry.name.endsWith(e)) ? [full] : [];
  });

  const uiFiles = walk(path.join(root, 'apps', 'electrophysics-3d', 'src'), ['.ts', '.tsx', '.js', '.mjs']);
  const liveFiles = readdirSync(path.join(root, 'crates', 'ep-kernel', 'src'))
    .filter((f) => /^live.*\.rs$/.test(f))
    .map((f) => path.join(root, 'crates', 'ep-kernel', 'src', f));

  const forbiddenCI = [
    'Xyce', 'ngspice', 'Yosys', 'OpenLane', 'OpenROAD', 'OpenSTA', 'KLayout', 'Verilator',
    'Icarus', 'CoSpike', 'Ibex', 'LiteX', 'Chipyard', 'Vortex', 'QuTiP', 'Qiskit', 'Cirq',
    'PyMatching', 'qsim', 'Qualtran', 'OpenFermion', 'PennyLane', 'QICK', 'ARTIQ', 'qBraid',
    'OpenVAF', 'ElmerFEM', 'sigrok', 'Synopsys', 'Ansys', 'Keysight', 'Siemens', 'Palace',
    'Netgen', 'Stim',
  ];
  const forbiddenCS = ['Cadence'];

  for (const file of [...uiFiles, ...liveFiles]) {
    const content = readFileSync(file, 'utf8');
    const rel = path.relative(root, file);
    for (const brand of forbiddenCI) {
      assert.equal(
        new RegExp(`\\b${brand}\\b`, 'i').test(content),
        false,
        `${rel} must not contain third-party software brand '${brand}'`
      );
    }
    for (const brand of forbiddenCS) {
      assert.equal(
        new RegExp(`\\b${brand}\\b`).test(content),
        false,
        `${rel} must not contain capitalized third-party brand '${brand}'`
      );
    }
  }
});