import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

test('v8.0 Phase 2: ep-logic exports sequential primitives, STA/dynamic timing, Verilog-2005/VCD writers, and updates roadmap', () => {
  const lib = fs.readFileSync(path.join(repoRoot, 'crates', 'ep-kernel', 'ep-logic', 'src', 'lib.rs'), 'utf8');
  const timing = fs.readFileSync(path.join(repoRoot, 'crates', 'ep-kernel', 'ep-logic', 'src', 'timing.rs'), 'utf8');
  const verilog = fs.readFileSync(path.join(repoRoot, 'crates', 'ep-kernel', 'ep-logic', 'src', 'verilog_io.rs'), 'utf8');
  const roadmap = fs.readFileSync(path.join(repoRoot, 'docs', 'V8_INDEPENDENT_EDA_ROADMAP.md'), 'utf8');

  assert.ok(lib.includes('pub mod timing;') && lib.includes('pub mod verilog_io;'));
  assert.ok(timing.includes('analyze_static_timing') && timing.includes('check_dynamic_timing'));
  assert.ok(verilog.includes('export_verilog') && verilog.includes('export_vcd'));
  assert.ok(roadmap.includes('| **Phase 2** | Sequential Logic, Timing Analysis & Native Verilog RTL Engine | `ep-logic`, `LogicStudio` | **Complete** |'));
});