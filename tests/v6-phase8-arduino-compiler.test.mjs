import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  DEFAULT_ARDUINO_SKETCH,
  compileArduinoSketchToHex,
} from '../apps/electrophysics-3d/src/bays/board/arduinoSketchCompiler.mjs';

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
    requestId: `p4-arduino-${payload.kind}`,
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

test('Priority 4 (v6.1): Arduino C/C++ sketch compiles to Intel HEX and executes live on WASM ATmega328P', { skip: !hasWasm }, async () => {
  const compiled = compileArduinoSketchToHex(DEFAULT_ARDUINO_SKETCH);
  assert.equal(compiled.ok, true, compiled.diagnostics.join('; '));
  assert.ok(compiled.intelHex && compiled.intelHex.startsWith(':'));
  assert.ok(compiled.intelHex.endsWith(':00000001FF'));

  const resp = await dispatchWasm({
    kind: 'avrRun',
    intelHex: compiled.intelHex,
    preset: 'usart_hello',
    maxCycles: 20000,
    vCcV: 5.0,
    bodLevel: '4.3',
    adcChannels: [{ channel: 0, voltageV: 2.5, sourceImpedanceOhm: 1000 }],
  });

  assert.equal(resp.admitted, true, resp.refusalReason ?? 'expected admitted');
  assert.equal(resp.data.halted, true);
  assert.equal(resp.data.usartTx, 'EP-V6 UNO READY\n');
  assert.match(String(resp.data.pb5Mode), /High|Output/i);
  assert.ok(
    typeof resp.data.adcLastCode === 'number' && Math.abs(resp.data.adcLastCode - 512) <= 4,
    `expected ADC ~512 at 2.5V/5V, got ${resp.data.adcLastCode}`
  );
});

test('Priority 4 (v6.1): malformed or unsupported Arduino sketch fails closed with line diagnostic', () => {
  const empty = compileArduinoSketchToHex('   ');
  assert.equal(empty.ok, false);

  const bad = compileArduinoSketchToHex('void setup() {\n  unknownHardwareCall(99);\n}');
  assert.equal(bad.ok, false);
  assert.match(bad.diagnostics[0], /Line 2/);
});

test('Wave 2A: refuses unknown #include headers fail-closed while allowing supported AVR/Arduino headers', () => {
  const supported = compileArduinoSketchToHex(`
    #include <Arduino.h>
    #include <SPI.h>
    void setup() { pinMode(13, OUTPUT); }
    void loop() { digitalWrite(13, HIGH); }
  `);
  assert.equal(supported.ok, true, `Expected supported includes to compile, got: ${supported.diagnostics.join('; ')}`);

  const unsupported = compileArduinoSketchToHex(`
    #include <Servo.h>
    void setup() { pinMode(13, OUTPUT); }
    void loop() { digitalWrite(13, HIGH); }
  `);
  assert.equal(unsupported.ok, false);
  assert.ok(
    unsupported.diagnostics.some((d) => /unsupported #include 'Servo\.h'/i.test(d)),
    `Expected unsupported #include diagnostic, got: ${unsupported.diagnostics.join('; ')}`,
  );
});