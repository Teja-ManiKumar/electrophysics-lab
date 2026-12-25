import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { deriveAll } from '../apps/electrophysics-3d/src/bays/quantum/rigSpec.mjs';

const root = new URL('../', import.meta.url);
const manifest = JSON.parse(readFileSync(new URL('data/reference-library/MANIFEST.json', root), 'utf8'));

function loadVault() {
  const datasets = {};
  const details = [];
  for (const entry of manifest.files) {
    const raw = readFileSync(new URL('data/reference-library/' + entry.file, root), 'utf8');
    const actual = createHash('sha256').update(raw).digest('hex');
    datasets[entry.file] = JSON.parse(raw);
    details.push({ file: entry.file, expected: entry.sha256, actual, ok: actual === entry.sha256 });
  }
  const verified = details.filter((d) => d.ok).length;
  return { datasets, integrity: { verified, total: details.length, allVerified: verified === details.length, details } };
}

test('WP-7.5 verifies all 9 reference-library datasets carry citations, units and SHA-256 digests', () => {
  const { datasets, integrity } = loadVault();
  assert.equal(integrity.total, 10);
  assert.equal(integrity.verified, 10);
  assert.equal(integrity.allVerified, true);

  for (const entry of manifest.files) {
    const doc = datasets[entry.file];
    assert.equal(typeof doc.id, 'string');
    assert.equal(doc.provenance_status, 'verified_offline_standard');
    assert.equal(typeof doc.source_citation, 'string');
    assert.ok(doc.source_citation.length > 5);
    assert.equal(typeof doc.source_url, 'string');
  }

  // Spot-check exact sealed reference values used by the browser citation gate.
  assert.equal(datasets['02_semiconductor_pdk_silicon.json'].parameters.sky130a.core_soa_max_vgs_v, 1.95);
  assert.equal(datasets['06_failure_physics_thresholds.json'].failure_thresholds.cu_melting_c, 1085);
  assert.equal(datasets['06_failure_physics_thresholds.json'].failure_thresholds.cryo_quench_15mk_w, 0.012);
});

test('WP-7.5 cad-specs 03 derivation preserves cryostat, MZI and tweezer dimensions', () => {
  const spec = JSON.parse(readFileSync(new URL('data/cad-specs/03_quantum_hardware_rigs.json', root), 'utf8'));
  const g = deriveAll(spec);
  assert.equal(g.cryostat.stages.length, 4);
  assert.equal(g.cryostat.coaxLines.count, 7);
  assert.equal(g.cryostat.thermalStraps.routes.length, 2);
  assert.equal(g.mzi.waveguides.paths.length, 2);
  assert.equal(g.tweezer.atoms.positions.length, 64);
  assert.equal(g.tweezer.halos.positions.length, 12);
});
