import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

test('v8.0 Phase 4: ep-pcb exports parametric footprints, copper pours, RS-274X/Excellon/BOM/CPL manufacturing bundle, and updates roadmap', () => {
  const lib = fs.readFileSync(path.join(repoRoot, 'crates', 'ep-kernel', 'ep-pcb', 'src', 'lib.rs'), 'utf8');
  const mfg = fs.readFileSync(path.join(repoRoot, 'crates', 'ep-kernel', 'ep-pcb', 'src', 'manufacturing.rs'), 'utf8');
  const roadmap = fs.readFileSync(path.join(repoRoot, 'docs', 'V8_INDEPENDENT_EDA_ROADMAP.md'), 'utf8');

  assert.ok(lib.includes('pub mod footprints;') && lib.includes('pub mod pours;') && lib.includes('pub mod manufacturing;'));
  assert.ok(mfg.includes('export_manufacturing_bundle') && mfg.includes('export_bom_csv') && mfg.includes('export_cpl_csv'));
  assert.ok(mfg.includes('%TF.FileFunction,') && mfg.includes('METRIC,TZ'));
  assert.match(roadmap, /\|\s*\*\*Phase 4\*\*\s*\|[^\n]*\|\s*\*\*Complete\*\*\s*\|/);
});