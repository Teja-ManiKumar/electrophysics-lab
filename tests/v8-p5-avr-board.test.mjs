import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { compileArduinoSketchToHex } from '../apps/electrophysics-3d/src/bays/board/arduinoSketchCompiler.mjs';
import { ACTIVE_PARTS_CATALOG, findActivePart } from '../apps/electrophysics-3d/src/bays/board/activePartsCatalog.mjs';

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

async function dispatchWasm(payload) {
  const exp = await getWasmExports();
  const reqBytes = encoder.encode(JSON.stringify({
    version: 'ep-kernel/live/1',
    requestId: 'v8-p5-avr-test',
    workspaceId: 'board',
    payload,
  }));
  const ptr = exp.ep_wasm_alloc(reqBytes.length);
  try {
    new Uint8Array(exp.memory.buffer, ptr, reqBytes.length).set(reqBytes);
    const outLen = exp.ep_wasm_dispatch(ptr, reqBytes.length);
    const outPtr = exp.ep_wasm_out_ptr();
    const len = Math.min(outLen, exp.ep_wasm_out_len());
    return JSON.parse(decoder.decode(new Uint8Array(exp.memory.buffer, outPtr, len)));
  } finally {
    exp.ep_wasm_free(ptr, reqBytes.length);
  }
}

test('v8.0 Phase 5: C subset compiler compiles arrays, for-loops, if/else, user functions, SPI/I2C/shiftOut & runs live on WASM ATmega328P', { skip: !hasWasm }, async () => {
  const sketch = `
    int vals[4] = {10, 20, 30, 40};
    int total = 0;

    void emitTag(int v) {
      Serial.print("SUM=");
      Serial.println(v);
    }

    void setup() {
      Serial.begin(9600);
      pinMode(13, OUTPUT);
      pinMode(8, OUTPUT);
      pinMode(7, OUTPUT);
      analogWrite(9, 128);
      SPI.begin();
      Wire.begin();
      Wire.beginTransmission(0x3C);
      Wire.write(0xAF);
      Wire.endTransmission();
      shiftOut(8, 7, MSBFIRST, 0x55);

      for (int i = 0; i < 4; i++) {
        total += vals[i];
      }
      if (total == 100) {
        digitalWrite(13, HIGH);
      } else {
        digitalWrite(13, LOW);
      }
      emitTag(total);
    }

    void loop() {
      delay(1);
    }
  `;

  const compiled = compileArduinoSketchToHex(sketch);
  assert.equal(compiled.ok, true, compiled.diagnostics.join('; '));
  assert.ok(compiled.wordCount > 40);

  const resp = await dispatchWasm({
    kind: 'avrRun',
    intelHex: compiled.intelHex,
    preset: 'usart_hello',
    maxCycles: 40000,
    vCcV: 5.0,
    bodLevel: '4.3',
    adcChannels: [{ channel: 0, voltageV: 2.5, sourceImpedanceOhm: 1000 }],
  });

  assert.equal(resp.admitted, true, resp.refusalReason ?? 'expected admitted');
  assert.equal(resp.data.halted, true);
  assert.equal(resp.data.usartTx, 'SUM=100\n');
  assert.match(String(resp.data.pb5Mode), /High|Output/i);
});

test('v8.0 Phase 5: ISR & attachInterrupt vector compilation, active electronics catalog, and roadmap signoff', () => {
  const isrSketch = `
    volatile int ticks = 0;
    void onPulse() {
      ticks++;
    }
    ISR(TIMER0_COMPA_vect) {
      ticks++;
    }
    void setup() {
      attachInterrupt(digitalPinToInterrupt(2), onPulse, RISING);
    }
    void loop() {
      delay(1);
    }
  `;
  const compiled = compileArduinoSketchToHex(isrSketch);
  assert.equal(compiled.ok, true, compiled.diagnostics.join('; '));
  assert.ok(compiled.wordCount > 52, 'expected full ATmega328P vector table + ISR handlers');

  // Verify all 10 active electronics catalog parts
  assert.equal(ACTIVE_PARTS_CATALOG.length, 10);
  for (const id of ['diode', 'zener', 'bjt_npn', 'bjt_pnp', 'opamp', 'timer555', 'shift_74hc595', 'reg_7805', 'display_7seg', 'display_oled']) {
    const part = findActivePart(id);
    assert.ok(part, `missing active part ${id}`);
    assert.ok(part.pins.length >= 2);
  }

  const gallery = readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'ui', 'board', 'BoardComponentGallery.tsx'), 'utf8');
  const roadmap = readFileSync(path.join(repoRoot, 'docs', 'V8_INDEPENDENT_EDA_ROADMAP.md'), 'utf8');
  assert.ok(gallery.includes('ACTIVE_PARTS_CATALOG'));
  assert.match(roadmap, /\|\s*\*\*Phase 5\*\*\s*\|[^\n]*\|\s*\*\*Complete\*\*\s*\|/);
});