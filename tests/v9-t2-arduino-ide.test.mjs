import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { compileArduinoSketchToHex } from '../apps/electrophysics-3d/src/bays/board/arduinoSketchCompiler.mjs';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const wasmPath = path.join(repoRoot, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');
const encoder = new TextEncoder();
const decoder = new TextDecoder();

let cachedExp = null;
async function dispatchWasm(payload) {
  if (!cachedExp) {
    const mod = await WebAssembly.compile(readFileSync(wasmPath));
    let mem = null;
    const imports = {};
    for (const imp of WebAssembly.Module.imports(mod)) {
      if (!imports[imp.module]) imports[imp.module] = {};
      if (imp.kind !== 'function') continue;
      imports[imp.module][imp.name] = imp.name.includes('wbindgen_throw')
        ? (ptr, len) => { throw new Error(decoder.decode(new Uint8Array(mem.buffer, ptr, len))); }
        : () => 0;
    }
    const inst = await WebAssembly.instantiate(mod, imports);
    mem = inst.exports.memory;
    cachedExp = inst.exports;
  }
  const reqBytes = encoder.encode(JSON.stringify({
    version: 'ep-kernel/live/1',
    requestId: `v9-t2-ide-${payload.kind}`,
    workspaceId: 'board',
    payload,
  }));
  const ptr = cachedExp.ep_wasm_alloc(reqBytes.length);
  try {
    new Uint8Array(cachedExp.memory.buffer, ptr, reqBytes.length).set(reqBytes);
    const outLen = cachedExp.ep_wasm_dispatch(ptr, reqBytes.length);
    const outPtr = cachedExp.ep_wasm_out_ptr();
    const len = Math.min(outLen, cachedExp.ep_wasm_out_len());
    return JSON.parse(decoder.decode(new Uint8Array(cachedExp.memory.buffer, outPtr, len)));
  } finally {
    cachedExp.ep_wasm_free(ptr, reqBytes.length);
  }
}

test('v9.0 Track 2 Phase 2: continuous Arduino C compiler executes interactive Serial RX/TX, D2->D13 GPIO & SSD1306 I2C OLED live on WASM', async (t) => {
  if (!existsSync(wasmPath)) { t.skip('ep_kernel_wasm.wasm not built in this Node-only environment'); return; }
  // 1. Compile interactive Serial RX/TX + Button sketch in continuousLoop mode
  const echoSketch = `
void setup() {
  Serial.begin(9600);
  pinMode(2, INPUT);
  pinMode(LED_BUILTIN, OUTPUT);
  Serial.println("ECHO");
}
void loop() {
  int b = digitalRead(2);
  if (b == 1) {
    digitalWrite(LED_BUILTIN, HIGH);
  } else {
    digitalWrite(LED_BUILTIN, LOW);
  }
  if (Serial.available() > 0) {
    int c = Serial.read();
    Serial.write(c);
  }
  delay(1);
}`;
  const comp1 = compileArduinoSketchToHex(echoSketch, { continuousLoop: true });
  assert.equal(comp1.ok, true, comp1.diagnostics.join(' | '));
  assert.equal(comp1.continuousLoop, true);

  const s1 = await dispatchWasm({ kind: 'avrSessionStart', intelHex: comp1.intelHex, boardProfile: 'uno_r3' });
  assert.equal(s1.admitted, true);

  const r1 = await dispatchWasm({
    kind: 'avrSessionStep',
    cycles: 4000,
    digitalInputs: { D2: true },
    serialRx: 'HI!',
  });
  assert.equal(r1.admitted, true);
  assert.equal(r1.data.halted, false);
  assert.ok(r1.data.serialTxTotal.includes('ECHO'));
  assert.ok(r1.data.serialTxTotal.includes('HI!'));
  assert.equal(r1.data.pins.find((p) => p.name === 'D13').high, true);

  // Flip D2 LOW on next frame -> D13 immediately follows LOW
  const r2 = await dispatchWasm({
    kind: 'avrSessionStep',
    cycles: 4000,
    digitalInputs: { D2: false },
  });
  assert.equal(r2.data.pins.find((p) => p.name === 'D13').high, false);

  // 2. Compile SSD1306 I2C OLED sketch and verify live GDDRAM framebuffer pixels in WASM
  const oledSketch = `
void setup() {
  Wire.begin();
  Wire.beginTransmission(0x3C);
  Wire.write(0x00);
  Wire.write(0xAF);
  Wire.write(0x20);
  Wire.write(0x00);
  Wire.write(0xB0);
  Wire.write(0x00);
  Wire.write(0x10);
  Wire.endTransmission();
}
void loop() {
  Wire.beginTransmission(0x3C);
  Wire.write(0x40);
  Wire.write(0xFF);
  Wire.write(0xAA);
  Wire.endTransmission();
  delay(2);
}`;
  const comp2 = compileArduinoSketchToHex(oledSketch, { continuousLoop: true });
  assert.equal(comp2.ok, true, comp2.diagnostics.join(' | '));

  await dispatchWasm({ kind: 'avrSessionStart', intelHex: comp2.intelHex, boardProfile: 'nano' });
  const rOled = await dispatchWasm({ kind: 'avrSessionStep', cycles: 6000 });
  assert.equal(rOled.admitted, true);
  assert.equal(rOled.data.boardProfile, 'nano');
  assert.equal(rOled.data.oled.displayOn, true);
  assert.ok(rOled.data.oled.litPixels >= 12, `expected lit pixels on OLED, got ${rOled.data.oled.litPixels}`);
  assert.ok(typeof rOled.data.oled.gddramBase64 === 'string');
  assert.equal(Buffer.from(rOled.data.oled.gddramBase64, 'base64').length, 1024);

  // 3. Verify frontend wiring across BoardArduinoPanel and BayBoard
  const panelSrc = readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'ui', 'board', 'BoardArduinoPanel.tsx'), 'utf8');
  const baySrc = readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'bays', 'bayBoard.ts'), 'utf8');
  assert.ok(panelSrc.includes('avrSessionStart') && panelSrc.includes('board-uno-oled-canvas'));
  assert.ok(baySrc.includes('unoLed13Mat') && baySrc.includes('ep:arduino-pin-state'));
});