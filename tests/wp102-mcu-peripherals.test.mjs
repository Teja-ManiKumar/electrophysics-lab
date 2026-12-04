// WP-10.2 Hard Acceptance Gate — Standalone MCU peripheral bus in Rust/WASM
// Exercises compiled ep_kernel_wasm.wasm `mcuRun` for ADC, PWM, echo timer,
// 1-Wire/I2C/SPI/UART framing, 5 V -> 3.3 V over-voltage fault detection,
// and fail-closed refusal on invalid firmware.
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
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
  return (payload, requestId = 'wp102-node-test') => {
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

test('WP-10.2: WASM mcuRun executes RV32IM firmware across GPIO, 12-bit ADC, PWM, Timer, 1-Wire, I2C, SPI, and UART', async (t) => {
  const dispatch = await loadWasmDispatcher();
  if (!dispatch) {
    t.skip('ep_kernel_wasm.wasm not built in this Node-only environment');
    return;
  }
  const res = dispatch({
    kind: 'mcuRun',
    vRefV: 3.3,
    adcVoltagesV: [1.65],
    echoUs: 580,
    firmware: [
      'GPIO_DIR 0x0001',
      'GPIO_OUT 0x0001',
      'ADC_READ 0',
      'PWM_SET 0 1600 400',
      'TIMER_TRIG',
      'OW_CMD 0xBE',
      'I2C_READ 0x48 0x00',
      'SPI_XFER 0 0x9F',
      'UART_PRINT "HELLO_WP102"',
    ].join('\n'),
  });

  assert.equal(res.admitted, true);
  assert.equal(res.backend, 'wasm');
  assert.equal(res.provenance.badge, 'SIMULATED_ARCHITECTURAL_MODEL');
  assert.equal(res.data.adcCodes[0], 2048);
  assert.equal(res.data.registers[10], 2048);
  assert.equal(res.data.pwmChannels[0].dutyRatio, 0.25);
  assert.equal(res.data.timerEchoUs, 580);
  assert.equal(res.data.onewireLastRx, 0x90);
  assert.equal(res.data.i2cLastRx, 0x19);
  assert.equal(res.data.spiLastRx, 0xa5);
  assert.equal(res.data.serialMonitor, 'HELLO_WP102\n');
  assert.equal(res.data.faults.length, 0);

  const channels = new Set(res.data.traceEvents.map((e) => e.channel));
  for (const ch of ['GPIO0', 'PWM0', 'TIMER_TRIG', 'TIMER_ECHO', 'OW_DQ', 'I2C_SCL', 'I2C_SDA', 'SPI_SCK', 'UART_TX']) {
    assert.ok(channels.has(ch), `expected bus trace channel ${ch}`);
  }
});

test('WP-10.2: WASM mcuRun flags 5 V into 3.3 V GPIO over-voltage and fails closed on invalid firmware', async (t) => {
  const dispatch = await loadWasmDispatcher();
  if (!dispatch) {
    t.skip('ep_kernel_wasm.wasm not built in this Node-only environment');
    return;
  }
  const ov = dispatch({
    kind: 'mcuRun',
    vRefV: 3.3,
    gpioInputsV: { '4': 5.0 },
    firmware: 'UART_PRINT "OV_TEST"',
  });
  assert.equal(ov.admitted, true);
  assert.ok(
    ov.data.faults.some((f) => f.kind === 'gpio_over_voltage' && f.pinLabel === 'GPIO4'),
    'expected explicit 5 V -> 3.3 V over-voltage fault on GPIO4',
  );

  const bad = dispatch({
    kind: 'mcuRun',
    firmware: 'BOGUS_OPCODE 123',
  });
  assert.equal(bad.admitted, false);
  assert.match(bad.reason, /unknown or malformed firmware statement/i);
});
