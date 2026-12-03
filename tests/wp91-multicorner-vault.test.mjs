// WP-9.1 Hard Acceptance Gate — Multi-corner (TT/SS/FF, -40..125 C) and
// passive-tolerance vault integrity, source citations, fail-closed ASAP7 marker,
// and offline Rust/WASM kernel readiness.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const LIB_DIR = path.join(ROOT, 'data', 'reference-library');

test('WP-9.1: 02_semiconductor_pdk_silicon.json matches MANIFEST.json SHA-256 and seals multi-corner + passive tolerances', () => {
  const manifest = JSON.parse(fs.readFileSync(path.join(LIB_DIR, 'MANIFEST.json'), 'utf8'));
  const entry = manifest.files.find((f) => f.file === '02_semiconductor_pdk_silicon.json');
  assert.ok(entry, 'MANIFEST.json contains 02_semiconductor_pdk_silicon.json');

  const raw = fs.readFileSync(path.join(LIB_DIR, '02_semiconductor_pdk_silicon.json'));
  const sha = createHash('sha256').update(raw).digest('hex');
  assert.equal(sha, entry.sha256, '02 vault SHA-256 matches MANIFEST.json');
  assert.equal(raw.length, entry.size_bytes, '02 vault size matches MANIFEST.json');

  const j02 = JSON.parse(raw.toString('utf8'));
  const mc = j02.parameters.multicorner_models;
  assert.ok(mc, 'multicorner_models section present');
  assert.ok(mc.source_citation && mc.source_citation.includes('SKY130A'), 'cites SKY130A');

  for (const pdk of ['sky130a', 'freepdk45']) {
    const spec = mc[pdk];
    assert.ok(spec, `${pdk} multi-corner spec present`);
    assert.equal(spec.valid_temp_c.min, -40, `${pdk} temp min = -40 C`);
    assert.equal(spec.valid_temp_c.max, 125, `${pdk} temp max = 125 C`);
    assert.ok(spec.valid_voltage_v.max > 0, `${pdk} valid voltage max > 0`);
    assert.ok(spec.corners.ff.nmos_mobility_scale > spec.corners.tt.nmos_mobility_scale);
    assert.ok(spec.corners.tt.nmos_mobility_scale > spec.corners.ss.nmos_mobility_scale);
    assert.ok(spec.corners.ff.nmos_delta_vth_v < 0 && spec.corners.ss.nmos_delta_vth_v > 0);
    assert.ok(spec.temperature_drift.nmos_kt1_v < 0 && spec.temperature_drift.nmos_ute < 0);
  }

  assert.equal(mc.asap7.characterized, false, 'ASAP7 stays fail-closed uncharacterized');
  assert.equal(mc.asap7.refusal_code, 'INSUFFICIENT_MODEL_DATA');

  const pt = j02.parameters.passive_tolerances;
  assert.ok(pt, 'passive_tolerances section present');
  assert.deepEqual(pt.resistor_rel_3sigma, { pct_1: 0.01, pct_5: 0.05, pct_10: 0.10 });
  assert.deepEqual(pt.capacitor_rel_3sigma, { pct_1: 0.01, pct_5: 0.05, pct_10: 0.10 });
  assert.deepEqual(pt.supply_ripple_rel_3sigma, { pct_5: 0.05, pct_10: 0.10 });
});

test('WP-9.1: Silicon CAD corner selector and Rust/WASM bridge files exist with zero external simulator calls', () => {
  const uiSrc = fs.readFileSync(
    path.join(ROOT, 'apps', 'electrophysics-3d', 'src', 'ui', 'silicon', 'CornerVaultControl.tsx'),
    'utf8',
  );
  assert.match(uiSrc, /circuitCornerEval/);
  assert.match(uiSrc, /wp91-provenance-badge/);
  assert.equal(/ngspice|child_process|spawn/i.test(uiSrc), false, 'zero external binary calls in UI');

  const liveSrc = fs.readFileSync(path.join(ROOT, 'crates', 'ep-kernel', 'src', 'live.rs'), 'utf8');
  assert.match(liveSrc, /CircuitCornerEval/);
  assert.match(liveSrc, /dispatch_circuit_corner_eval/);
});
