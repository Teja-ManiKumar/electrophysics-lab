// WP-10.3 Hard Acceptance Gate — Sealed 38-module sensor & actuator library
// Verifies SHA-256 vault seal, exact 38-module catalog coverage, live WASM
// `sensorEval` transfer functions across analog/timing/bus/output modules,
// relay mains-isolation warning, and fail-closed validation.
import test from 'node:test';
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const VAULT = path.join(ROOT, 'data', 'reference-library');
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
  return (payload, requestId = 'wp103-node-test') => {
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

test('WP-10.3: 09_embedded_sensors_actuators.json is SHA-256 sealed in MANIFEST.json with exactly 38 modules', () => {
  const manifest = JSON.parse(fs.readFileSync(path.join(VAULT, 'MANIFEST.json'), 'utf8'));
  const entry = manifest.files.find((f) => f.file === '09_embedded_sensors_actuators.json');
  assert.ok(entry, '09_embedded_sensors_actuators.json missing from MANIFEST.json');

  const raw = fs.readFileSync(path.join(VAULT, '09_embedded_sensors_actuators.json'));
  const actualSha = crypto.createHash('sha256').update(raw).digest('hex');
  assert.equal(actualSha, entry.sha256);
  assert.equal(raw.byteLength, entry.size_bytes);

  const doc = JSON.parse(raw.toString('utf8'));
  assert.equal(doc.module_count, 38);
  assert.equal(doc.modules.length, 38);
  const uniqueIds = new Set(doc.modules.map((m) => m.id));
  assert.equal(uniqueIds.size, 38);
});

test('WP-10.3: WASM sensorEval evaluates all 38 modules, tracks live environment stimuli, and flags unisolated mains relay', async (t) => {
  const dispatch = await loadWasmDispatcher();
  if (!dispatch) {
    t.skip('ep_kernel_wasm.wasm not built in this Node-only environment');
    return;
  }

  // Evaluate all 38 modules at once
  const all = dispatch({ kind: 'sensorEval', environment: { ambientTempC: 25, lightLux: 300 } });
  assert.equal(all.admitted, true);
  assert.equal(all.backend, 'wasm');
  assert.equal(all.data.moduleCount, 38);
  assert.equal(all.data.results.length, 38);

  // Analog NTC responds to temperature
  const cold = dispatch({ kind: 'sensorEval', moduleId: 'ntc_thermistor', environment: { ambientTempC: 10 } });
  const hot = dispatch({ kind: 'sensorEval', moduleId: 'ntc_thermistor', environment: { ambientTempC: 70 } });
  assert.ok(cold.data.result.analogV > hot.data.result.analogV);

  // Timing HC-SR04 responds to distance
  const near = dispatch({ kind: 'sensorEval', moduleId: 'hcsr04_ultrasonic', environment: { obstacleCm: 20 } });
  const far = dispatch({ kind: 'sensorEval', moduleId: 'hcsr04_ultrasonic', environment: { obstacleCm: 120 } });
  assert.ok(far.data.result.echoUs > near.data.result.echoUs * 5);

  // Bus DS18B20 1-Wire 9-byte scratchpad & RC522 RFID SPI 5-byte UID+BCC
  const ds = dispatch({ kind: 'sensorEval', moduleId: 'ds18b20_temp', environment: { ambientTempC: 30 } });
  assert.equal(ds.data.result.protocolBytes.length, 9);
  const rfid = dispatch({ kind: 'sensorEval', moduleId: 'rc522_rfid', environment: {} });
  assert.equal(rfid.data.result.protocolBytes.length, 5);

  // Output Relay flags MAINS_ISOLATION_WARNING on unisolated 230 V load
  const relay = dispatch({
    kind: 'sensorEval',
    moduleId: 'relay_module',
    environment: { actuatorOn: true, relayLoadV: 230, relayIsolated: false },
  });
  assert.ok(
    relay.data.result.safetyWarnings.some((w) => w.includes('MAINS_ISOLATION_WARNING')),
    'expected explicit MAINS_ISOLATION_WARNING',
  );

  // Unknown module fails closed
  const bad = dispatch({ kind: 'sensorEval', moduleId: 'fake_unsealed_sensor', environment: {} });
  assert.equal(bad.admitted, false);
  assert.match(bad.reason, /unknown sensor\/actuator module/i);
});
