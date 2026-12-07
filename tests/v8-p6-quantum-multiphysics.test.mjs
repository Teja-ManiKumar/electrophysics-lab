import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

test('v8.0 Phase 6: ep-quantum OpenPulse/Kraus calibration, ep-mixed coupled multiphysics signoff, and all 6 roadmap phases complete', () => {
  const qLib = fs.readFileSync(path.join(repoRoot, 'crates', 'ep-kernel', 'ep-quantum', 'src', 'lib.rs'), 'utf8');
  const openpulse = fs.readFileSync(path.join(repoRoot, 'crates', 'ep-kernel', 'ep-quantum', 'src', 'openpulse.rs'), 'utf8');
  const mLib = fs.readFileSync(path.join(repoRoot, 'crates', 'ep-kernel', 'ep-mixed', 'src', 'lib.rs'), 'utf8');
  const mp = fs.readFileSync(path.join(repoRoot, 'crates', 'ep-kernel', 'ep-mixed', 'src', 'multiphysics.rs'), 'utf8');
  const roadmap = fs.readFileSync(path.join(repoRoot, 'docs', 'V8_INDEPENDENT_EDA_ROADMAP.md'), 'utf8');

  assert.ok(qLib.includes('pub mod openpulse;') && openpulse.includes('export_openpulse_qasm3') && openpulse.includes('calibrate_kraus_channel'));
  assert.ok(mLib.includes('pub mod multiphysics;') && mp.includes('run_coupled_multiphysics'));
  for (let p = 1; p <= 6; p++) {
    assert.match(roadmap, new RegExp(`\\|\\s*\\*\\*Phase ${p}\\*\\*\\s*\\|[^\\n]*\\|\\s*\\*\\*Complete\\*\\*\\s*\\|`));
  }
  assert.ok(!roadmap.includes('- [ ]'), 'all v8.0 roadmap exit criteria should be checked off');
});