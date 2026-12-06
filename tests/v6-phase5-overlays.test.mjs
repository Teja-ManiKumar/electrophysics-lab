import test from 'node:test';
import assert from 'node:assert/strict';
import {
  thermalColorHex,
  buildPcbOverlayFromResponse,
  buildMechOverlayFromResponse,
} from '../apps/electrophysics-3d/src/bays/board/physicsOverlay.mjs';

test('Phase 5: thermalColorHex shifts from cool blue at 25C to hot red at 150C', () => {
  const cool = thermalColorHex(25);
  const hot = thermalColorHex(150);
  const coolB = cool & 0xff;
  const hotR = (hot >> 16) & 0xff;
  assert.ok(coolB > 180, `expected cool blue channel > 180, got ${coolB}`);
  assert.equal(hotR, 255);
});

test('Phase 5: buildPcbOverlayFromResponse maps thermal traces and DRC halos', () => {
  const overlay = buildPcbOverlayFromResponse({
    thermal: [{ segment_id: 'T_main', steady_temp_c: 118.5, delta_t_c: 93.5 }],
    drcViolations: [{ rule: 'IPC-2221-CLEARANCE', severity: 'error', message: 'Clearance < 0.15mm' }],
  });
  assert.equal(overlay.kind, 'pcb');
  assert.equal(overlay.heatTraces.length, 1);
  assert.equal(overlay.heatTraces[0].overTemp, true);
  assert.equal(overlay.drcHalos.length, 1);
  assert.equal(overlay.drcHalos[0].colorHex, 0xff3b30);
});

test('Phase 5: buildMechOverlayFromResponse flags locked rotor stall halo', () => {
  const stalled = buildMechOverlayFromResponse({
    motor: { final_omega_rad_s: 0.0 },
    enclosure: { junction_temp_c: 92.0 },
  });
  assert.equal(stalled.kind, 'mech');
  assert.equal(stalled.rotor.stalled, true);
  assert.equal(stalled.drcHalos.length, 1);
  assert.equal(stalled.drcHalos[0].rule, 'ROTOR_STALL');
});

test('Phase 5/v6.1: buildPcbOverlayFromResponse accepts live_v6 thermalReports key', () => {
  const overlay = buildPcbOverlayFromResponse({
    thermalReports: [{ segment_id: 'T_live', steady_temp_c: 112.0, delta_t_c: 87.0 }],
    drcViolations: [],
  });
  assert.equal(overlay.heatTraces.length, 1);
  assert.equal(overlay.heatTraces[0].id, 'T_live');
  assert.equal(overlay.heatTraces[0].overTemp, true);
});
