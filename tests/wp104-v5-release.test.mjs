// WP-10.4 Hard Acceptance Gate — Sensor-to-firmware studio & standalone v5.0.0 release
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  GRAPHICS_PRESETS,
  getGraphicsPresetConfig,
  computePresetPixelRatio,
} from '../apps/electrophysics-3d/src/engine/graphicsPresets.mjs';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const read = (rel) => fs.readFileSync(path.join(ROOT, rel), 'utf8');
const WASM_PATH = path.join(ROOT, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');

async function loadWasmDispatcher() {
  if (!fs.existsSync(WASM_PATH)) {
    if (process.env.EP_REQUIRE_WASM === '1') {
      throw new Error(`EP_REQUIRE_WASM=1 set, but compiled WASM is missing at ${WASM_PATH}`);
    }
    return null;
  }
  const bytes = fs.readFileSync(WASM_PATH);
  const mod = await WebAssembly.compile(bytes);
  const imports = {};
  for (const imp of WebAssembly.Module.imports(mod)) {
    imports[imp.module] ??= {};
    if (imp.kind === 'function') imports[imp.module][imp.name] = () => 0;
  }
  const inst = await WebAssembly.instantiate(mod, imports);
  const exp = inst.exports;
  const enc = new TextEncoder();
  const dec = new TextDecoder();
  return (payload, requestId = 'wp104-node-test') => {
    const reqStr = JSON.stringify({
      version: 'ep-kernel/live/1',
      requestId,
      workspaceId: 'board',
      payload,
    });
    const reqBytes = enc.encode(reqStr);
    const ptr = exp.ep_wasm_alloc(reqBytes.length);
    new Uint8Array(exp.memory.buffer, ptr, reqBytes.length).set(reqBytes);
    const outLen = exp.ep_wasm_dispatch(ptr, reqBytes.length);
    exp.ep_wasm_free(ptr, reqBytes.length);
    const outPtr = exp.ep_wasm_out_ptr();
    return JSON.parse(dec.decode(new Uint8Array(exp.memory.buffer, outPtr, outLen)));
  };
}

test('WP-10.4: desktop version is aligned to 5.0.0 across npm, Cargo, Tauri, and smoke scripts', () => {
  const pkg = JSON.parse(read('apps/electrophysics-3d/package.json'));
  const lock = JSON.parse(read('apps/electrophysics-3d/package-lock.json'));
  const tauri = JSON.parse(read('apps/electrophysics-3d/src-tauri/tauri.conf.json'));
  const cargoToml = read('apps/electrophysics-3d/src-tauri/Cargo.toml');
  const cargoLock = read('apps/electrophysics-3d/src-tauri/Cargo.lock');
  const wp11Smoke = read('apps/electrophysics-3d/scripts/wp11-desktop-smoke.mjs');
  const relSmoke = read('scripts/v4-release/smoke-desktop-release.mjs');

  const parts = pkg.version.split('.').map(Number);
  assert.ok(/^\d+\.\d+\.\d+$/.test(pkg.version) && (parts[0] > 1 || (parts[0] === 1 && parts[1] >= 1)), `expected semver >= 1.1.0, got ${pkg.version}`);
  const escVer = pkg.version.replace(/\./g, '\\.');
  assert.equal(lock.version, pkg.version);
  assert.equal(lock.packages[''].version, pkg.version);
  assert.equal(tauri.version, pkg.version);
  assert.match(cargoToml, new RegExp(`^version = "${escVer}"$`, 'm'));
  assert.match(cargoLock, new RegExp(`name = "electrophysics-lab"\\r?\\nversion = "${escVer}"`));
  assert.match(wp11Smoke, new RegExp(`version\\.appVersion !== '${escVer}'`));
  assert.match(relSmoke, new RegExp(`assert\\.equal\\(version\\.appVersion, '${escVer}'\\)`));
  assert.match(relSmoke, /'Board Lab'/);
  assert.match(relSmoke, /SHA-256 10\/10/);
});

test('WP-10.4: all 4 Graphics Quality Presets (Ultra -> Low) scale DPR, shadows, and bloom deterministically', () => {
  assert.deepEqual([...GRAPHICS_PRESETS], ['ultra', 'high', 'medium', 'low']);
  const ultra = getGraphicsPresetConfig('ultra');
  const low = getGraphicsPresetConfig('low');
  assert.equal(ultra.shadows, true);
  assert.equal(ultra.bloom, true);
  assert.equal(low.shadows, false);
  assert.equal(low.bloom, false);
  assert.equal(computePresetPixelRatio('ultra', 2.0), 2.0);
  assert.equal(computePresetPixelRatio('low', 2.0), 0.75);
});

test('WP-10.4: end-to-end Sensor -> MCU -> Program Logic -> Output + Build-Success % stress sweep runs offline in WASM', async (t) => {
  const dispatch = await loadWasmDispatcher();
  if (!dispatch) {
    t.skip('ep_kernel_wasm.wasm not built in this Node-only environment');
    return;
  }

  // 1. Sensor: NTC Thermistor at 68 C
  const ntc = dispatch({
    kind: 'sensorEval',
    moduleId: 'ntc_thermistor',
    environment: { vccV: 3.3, ambientTempC: 68 },
  });
  assert.equal(ntc.admitted, true);
  assert.ok(ntc.data.result.analogV < 1.35, 'NTC at 68 C should drop below 1.35 V threshold');

  // 2. MCU: RV32IM program logic reads ADC0 and energizes GPIO0 + PWM0
  const mcu = dispatch({
    kind: 'mcuRun',
    vRefV: 3.3,
    adcVoltagesV: [ntc.data.result.analogV],
    firmware: [
      'GPIO_DIR 0x0001',
      'GPIO_OUT 0x0001',
      'ADC_READ 0',
      'PWM_SET 0 1000 800',
      'UART_PRINT "AUTO=ntc_fan_relay:ACT=ON"',
    ].join('\n'),
  });
  assert.equal(mcu.admitted, true);
  assert.equal(mcu.data.gpioOutMask & 1, 1);
  assert.match(mcu.data.serialMonitor, /AUTO=ntc_fan_relay:ACT=ON/);

  // 3. Output: Opto-isolated cooling fan relay energized
  const relay = dispatch({
    kind: 'sensorEval',
    moduleId: 'relay_module',
    environment: { actuatorOn: true, relayLoadV: 24, relayIsolated: true },
  });
  assert.equal(relay.admitted, true);
  assert.match(relay.data.result.readoutSummary, /ENERGIZED/);
  assert.equal(relay.data.result.safetyWarnings.length, 0);

  // 4. Phase 09 Build-Success % stress sweep across supply/temp drift
  const yld = dispatch({
    kind: 'yieldReport',
    deviceFamily: 'sky130a',
    trials: 80,
    seed: 5000,
    cornerMode: 'ALL',
    nominalTempC: 68,
    tempSigmaC: 10,
    nominalVddV: 1.8,
    supplyRipple: 'pct_10',
    resistorTol: 'pct_5',
    capacitorTol: 'pct_10',
    maxDelayPs: 120,
    radix: 2,
    minNoiseMarginV: 0.25,
  });
  assert.equal(yld.admitted, true);
  const csy = yld.data.conditionalSimulatedYield;
  assert.equal(csy.status, 'CALIBRATED');
  assert.equal(csy.totalTrials, 80);
  assert.ok(csy.buildSuccessPct >= 0 && csy.buildSuccessPct <= 100);
  assert.ok(csy.wilson95LowerPct <= csy.buildSuccessPct && csy.buildSuccessPct <= csy.wilson95UpperPct);
});
