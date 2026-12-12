import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const wasmPath = path.join(repoRoot, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');
const hasWasm = existsSync(wasmPath);

const encoder = new TextEncoder();
const decoder = new TextDecoder();

let cachedExports = null;

async function getWasmExports() {
  if (cachedExports) return cachedExports;
  const bytes = readFileSync(wasmPath);
  const mod = await WebAssembly.compile(bytes);
  let instanceMem = null;
  const imports = {};
  for (const imp of WebAssembly.Module.imports(mod)) {
    if (!imports[imp.module]) imports[imp.module] = {};
    if (imp.kind !== 'function') continue;
    if (imp.name.includes('wbindgen_throw')) {
      imports[imp.module][imp.name] = (ptr, len) => {
        const msg = instanceMem ? decoder.decode(new Uint8Array(instanceMem.buffer, ptr, len)) : 'wasm panic';
        throw new Error(msg);
      };
    } else {
      imports[imp.module][imp.name] = () => 0;
    }
  }
  const instance = await WebAssembly.instantiate(mod, imports);
  instanceMem = instance.exports.memory;
  cachedExports = instance.exports;
  return cachedExports;
}

async function dispatchWasm(payload, workspaceId = 'board') {
  const exp = await getWasmExports();
  const reqJson = JSON.stringify({
    version: 'ep-kernel/live/1',
    requestId: `v6-wasm-${payload.kind}`,
    workspaceId,
    payload,
  });
  const reqBytes = encoder.encode(reqJson);
  const ptr = exp.ep_wasm_alloc(reqBytes.length);
  try {
    new Uint8Array(exp.memory.buffer, ptr, reqBytes.length).set(reqBytes);
    const outLen = exp.ep_wasm_dispatch(ptr, reqBytes.length);
    const outPtr = exp.ep_wasm_out_ptr();
    const actualLen = exp.ep_wasm_out_len();
    const len = Math.min(outLen, actualLen);
    return JSON.parse(decoder.decode(new Uint8Array(exp.memory.buffer, outPtr, len)));
  } finally {
    exp.ep_wasm_free(ptr, reqBytes.length);
  }
}

test('v6.0 WASM: mixedSignalRun, avrRun, pcbAnalyze, and packagerCompile execute end-to-end', { skip: !hasWasm }, async () => {
  const mixed = await dispatchWasm({
    kind: 'mixedSignalRun',
    preset: 'bus_contention',
    endPs: 20_000,
    vddV: 5.0,
  });
  assert.equal(mixed.admitted, true);
  assert.equal(mixed.backend, 'wasm');
  assert.equal(mixed.data.waveformSha256.length, 64);
  assert.ok(mixed.data.soaViolations.some((v) => v.code === 'SOA_PIN_OVERCURRENT_FAIL'));

  const avr = await dispatchWasm({
    kind: 'avrRun',
    preset: 'usart_hello',
    maxCycles: 2_000,
  });
  assert.equal(avr.admitted, true);
  assert.equal(avr.data.usartTx, 'EP-V6');
  assert.equal(avr.data.halted, true);

  const pcb = await dispatchWasm({
    kind: 'pcbAnalyze',
    board: {
      name: 'wasm-pcb',
      width_mm: 60.0,
      height_mm: 40.0,
      stackup: {
        name: 'FR4-4L-1oz-1.6mm',
        layer_count: 4,
        board_thickness_mm: 1.6,
        outer_dielectric_h_mm: 0.2,
        outer_copper_um: 35.0,
        inner_copper_um: 17.5,
        er: 4.4,
        tan_delta: 0.02,
        via_plating_um: 25.0,
        tg_c: 130.0,
      },
      segments: [
        {
          id: 'T_clk',
          net: 'SPI_CLK',
          layer: 'FCu',
          x1_mm: 5.0,
          y1_mm: 10.0,
          x2_mm: 55.0,
          y2_mm: 10.0,
          width_mm: 0.38,
          is_power_net: false,
          max_voltage_v: 3.3,
        },
      ],
      vias: [],
    },
    tempC: 25.0,
    signalRiseTimeNs: 0.5,
    breadboardMode: true,
  });
  assert.equal(pcb.admitted, true);
  assert.ok(Math.abs(pcb.data.traceParasitics[0].z0_ohm - 50.0) < 2.5);
  assert.equal(pcb.data.fabricationBundleSha256.length, 64);

  const pkg = await dispatchWasm({
    kind: 'packagerCompile',
    name: 'q4-slice-qfn',
    radix: 'q4',
    footprint: 'qfn32',
    vDdV: 1.8,
    rOnTt25cOhm: 200.0,
    cIntF: 20e-15,
    ssoSwitchingOutputs: 4,
  });
  assert.equal(pkg.admitted, true);
  assert.equal(pkg.data.epicSha256.length, 64);
  assert.ok(pkg.data.maxSpiceRelErrorPct < 5.0);
  assert.equal(pkg.data.aluCampaign.verified_alus, 0);
});

test('v6.0 WASM: mechSimulate, quantumCryoStack, and hilCalibrate execute end-to-end', { skip: !hasWasm }, async () => {
  const mech = await dispatchWasm({
    kind: 'mechSimulate',
    vSupplyV: 12.0,
    tauExtNm: 0.005,
    dtS: 1e-4,
    steps: 1_000,
    enclosurePowerW: 15.0,
    airflowMPerS: 4.0,
  });
  assert.equal(mech.admitted, true);
  assert.ok(mech.data.motor.energy_relative_error < 1e-9);
  assert.equal(mech.data.enclosure.vault_flags.length, 0);

  const cryo = await dispatchWasm({
    kind: 'quantumCryoStack',
    iqImbalance: { gain_mismatch: 0.05, phase_skew_rad: 0.05, dc_offset_i: 0.0, dc_offset_q: 0.0 },
    readoutParams: {
      kappa_hz: 1e6,
      chi_hz: 0.5e6,
      coupling_g_hz: 80e6,
      detuning_delta_hz: 1.6e9,
      t1_intrinsic_us: 100.0,
      t2_intrinsic_us: 150.0,
    },
  }, 'quantum');
  assert.equal(cryo.admitted, true);
  assert.equal(cryo.data.driveLine.quench_triggered, false);
  assert.ok(cryo.data.driveLine.n_photons_mxc < 0.01);

  let csv = 'time_s,voltage_v\n';
  const sim = [];
  for (let i = 0; i < 20; i++) {
    const t = i * 1e-4;
    const vs = 2.5 + 0.2 * Math.sin(t * 1000.0);
    csv += `${t.toFixed(6)},${(vs + 0.01).toFixed(6)}\n`;
    sim.push(vs);
  }
  const hil = await dispatchWasm({
    kind: 'hilCalibrate',
    csvText: csv,
    simulatedValues: sim,
    targetTolerance: 0.05,
    provenance: {
      instrument_model: 'Rigol-DS1054Z',
      serial_number: 'SN-001',
      calibration_cert_id: 'CERT-2026',
      sample_rate_hz: 10000.0,
      sensor_sigma: 0.005,
      device_id: 'unit_3',
      train_device_ids: ['unit_1', 'unit_2'],
      reviewer_id: 'rev-1',
      is_synthetic: false,
    },
  });
  assert.equal(hil.admitted, true);
  assert.equal(hil.data.passport.upgraded_to_tier4, false);
  assert.equal(hil.data.passport.tier, 'MeasurementComparisonPassedProvenanceUnverified');
});

test('v6.0 WASM Phase 3: ep_wasm_dispatch_binary emits valid zero-JSON EPWF buffer', { skip: !hasWasm }, async () => {
  const exp = await getWasmExports();
  assert.equal(typeof exp.ep_wasm_dispatch_binary, 'function');
  const reqBytes = encoder.encode(JSON.stringify({ preset: 'bus_contention', endPs: 20_000, vddV: 5.0 }));
  const ptr = exp.ep_wasm_alloc(reqBytes.length);
  let buf;
  try {
    new Uint8Array(exp.memory.buffer, ptr, reqBytes.length).set(reqBytes);
    const outLen = exp.ep_wasm_dispatch_binary(ptr, reqBytes.length);
    const outPtr = exp.ep_wasm_bin_ptr();
    const len = Math.min(outLen, exp.ep_wasm_bin_len());
    assert.ok(len > 16, `expected non-empty EPWF frame, got ${len} bytes`);
    const copy = new Uint8Array(len);
    copy.set(new Uint8Array(exp.memory.buffer, outPtr, len));
    buf = copy.buffer;
  } finally {
    exp.ep_wasm_free(ptr, reqBytes.length);
  }
  const view = new DataView(buf);
  assert.equal(view.getUint32(0, true), 0x45505746);
  assert.equal(view.getUint32(4, true), 1);
  const nCh = view.getUint32(8, true);
  const nSamples = view.getUint32(12, true);
  assert.equal(nCh, 5);
  assert.ok(nSamples >= 10);
  const chBus = new Float32Array(buf, 16 + nSamples * 8 + 2 * nSamples * 4, nSamples);
  const chIhi = new Float32Array(buf, 16 + nSamples * 8 + 3 * nSamples * 4, nSamples);
  assert.ok(Math.abs(chBus[nSamples - 1] - 2.5) < 0.01, `bus voltage ${chBus[nSamples - 1]}`);
  assert.ok(Math.abs(chIhi[nSamples - 1] - 0.1) < 0.002, `pin current ${chIhi[nSamples - 1]}`);
});

test('v6.0 WASM Phase 4: customDeviceSweep computes exact Forward-Mode AD (I, dI/dV)', { skip: !hasWasm }, async () => {
  const res = await dispatchWasm({
    kind: 'customDeviceSweep',
    name: 'memristor',
    equation: '(g_on * state + g_off * (1.0 - state)) * v',
    vMin: 0.0,
    vMax: 1.2,
    points: 13,
    state: 0.4,
    params: { g_on: 1e-2, g_off: 1e-5 },
  }, 'silicon');
  assert.equal(res.admitted, true);
  assert.equal(res.data.deviceProvenance, 'USER_DEFINED_UNVALIDATED_MODEL');
  assert.equal(res.data.voltagesV.length, 13);
  const expectedG = 1e-2 * 0.4 + 1e-5 * 0.6;
  const lastG = res.data.conductancesS[12];
  const lastI = res.data.currentsA[12];
  assert.ok(Math.abs(lastG - expectedG) < 1e-12, `got g=${lastG}`);
  assert.ok(Math.abs(lastI - expectedG * 1.2) < 1e-12, `got i=${lastI}`);
});
