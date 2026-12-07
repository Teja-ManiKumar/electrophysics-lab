import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { f64ToIbmReal8, generateSiliconTapeout } from '../packages/chip-engine/src/siliconTapeout.mjs';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

test('v8.0 Phase 3: SKY130A GDSII v6.0 + post-layout SPICE tape-out, ep-chip exports, and roadmap signoff', async () => {
  // 1. IBM System/370 Real*8 encoding exact match for 1.0
  assert.deepEqual(Array.from(f64ToIbmReal8(1.0)), [0x41, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);

  // 2. Hierarchical sky130_buf2 binary stream magic + SPICE netlist + SHA-256
  const buf2 = await generateSiliconTapeout('sky130_buf2');
  assert.equal(buf2.signoffPass, true);
  assert.equal(buf2.deviceCount, 4);
  assert.deepEqual(Array.from(buf2.gdsiiBytes.slice(0, 6)), [0x00, 0x06, 0x00, 0x02, 0x02, 0x58]);
  assert.deepEqual(Array.from(buf2.gdsiiBytes.slice(-4)), [0x00, 0x04, 0x04, 0x00]);
  assert.ok(buf2.spiceNetlist.includes('.subckt sky130_buf2 VDD VSS A Y'));
  assert.ok(buf2.spiceNetlist.includes('C_par_mid mid VSS'));
  assert.equal(buf2.gdsiiSha256.length, 64);
  assert.equal(buf2.spiceSha256.length, 64);

  // 3. Verify Rust ep-chip exports, Silicon CAD UI hook, and roadmap update
  const chipLib = fs.readFileSync(path.join(repoRoot, 'crates', 'ep-kernel', 'ep-chip', 'src', 'lib.rs'), 'utf8');
  const be = fs.readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'ui', 'cad', 'BundleExporter.tsx'), 'utf8');
  const roadmap = fs.readFileSync(path.join(repoRoot, 'docs', 'V8_INDEPENDENT_EDA_ROADMAP.md'), 'utf8');

  assert.ok(chipLib.includes('pub mod layout;') && chipLib.includes('pub mod lvs;') && chipLib.includes('pub mod rcx;') && chipLib.includes('pub mod gdsii;'));
  assert.ok(be.includes('generateSiliconTapeout') && be.includes('Export .gds + .spice'));
  assert.ok(roadmap.includes('| **Phase 3** | Silicon Devices, Parasitics, LVS & Native GDSII Writer | `ep-chip`, `ep-circuit`, `Bay2Foundry` | **Complete** |'));
});