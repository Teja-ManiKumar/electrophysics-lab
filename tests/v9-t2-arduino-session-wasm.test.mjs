import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const wasmPath = path.join(repoRoot, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');
const encoder = new TextEncoder();
const decoder = new TextDecoder();

function encodeWordsToHex(words) {
  const bytes = [];
  for (const w of words) {
    bytes.push(w & 0xff, (w >> 8) & 0xff);
  }
  const lines = [];
  for (let addr = 0; addr < bytes.length; addr += 16) {
    const chunk = bytes.slice(addr, addr + 16);
    const len = chunk.length;
    const hi = (addr >> 8) & 0xff;
    const lo = addr & 0xff;
    let sum = len + hi + lo;
    let hex = `:${len.toString(16).padStart(2, '0')}${addr.toString(16).padStart(4, '0')}00`;
    for (const b of chunk) {
      sum += b;
      hex += b.toString(16).padStart(2, '0');
    }
    const cs = ((~sum + 1) & 0xff).toString(16).padStart(2, '0');
    lines.push((hex + cs).toUpperCase());
  }
  lines.push(':00000001FF');
  return lines.join('\n') + '\n';
}

// Tiny AVR8 encoder for real-time persistent loop:
// 1. Enable USART0 TX+RX (UCSR0B = 0x18), set D13 (PB5) as OUTPUT
// 2. Loop: mirror external input D2 (PIND bit 2) -> D13 (PORTB bit 5),
//          if UCSR0A.RXC0 set -> read UDR0, add 1 (Caesar +1), write UDR0, repeat forever.
const ldi = (d, k) => 0xe000 | (((k >> 4) & 0x0f) << 8) | ((d & 0x0f) << 4) | (k & 0x0f);
const ioOut = (a, r) => 0xb800 | (((a >> 4) & 0x03) << 9) | ((r & 0x1f) << 4) | (a & 0x0f);
const ioIn = (d, a) => 0xb000 | (((a >> 4) & 0x03) << 9) | ((d & 0x1f) << 4) | (a & 0x0f);
const sts = (addr, r) => [0x9200 | ((r & 0x1f) << 4), addr & 0xffff];
const lds = (d, addr) => [0x9000 | ((d & 0x1f) << 4), addr & 0xffff];
const andi = (d, k) => 0x7000 | (((k >> 4) & 0x0f) << 8) | ((d & 0x0f) << 4) | (k & 0x0f);
const subi = (d, k) => 0x5000 | (((k >> 4) & 0x0f) << 8) | ((d & 0x0f) << 4) | (k & 0x0f);
const breq = (k) => 0xf001 | ((k & 0x7f) << 3);
const rjmp = (k) => 0xc000 | (k & 0x0fff);

function buildLiveEchoAndGpioHex() {
  const w = [];
  // UCSR0B (0xC1) = 0x18 (RXEN0 | TXEN0)
  w.push(ldi(16, 0x18), ...sts(0x00c1, 16));
  // DDRB (0x24 -> IO 0x04) = 1<<5 (D13 OUTPUT)
  w.push(ldi(16, 0x20), ioOut(0x04, 16));
  const loopPc = w.length;
  // Read PIND (0x29 -> IO 0x09), test bit 2 (D2)
  w.push(ioIn(17, 0x09), andi(17, 0x04));
  // If zero -> set PB5 LOW (skip 3 words)
  w.push(breq(3));
  w.push(ldi(16, 0x20), ioOut(0x05, 16), rjmp(2));
  w.push(ldi(16, 0x00), ioOut(0x05, 16));
  // Check UCSR0A (0xC0) bit 7 (RXC0)
  w.push(...lds(18, 0x00c0), andi(18, 0x80));
  const skipRx = 5; // lds(2) + subi(1) + sts(2)
  w.push(breq(skipRx));
  w.push(...lds(19, 0x00c6)); // read UDR0
  w.push(subi(19, 0xff));     // r19 = r19 + 1
  w.push(...sts(0x00c6, 19)); // echo to UDR0
  // Jump back to loopPc
  w.push(rjmp(loopPc - (w.length + 1)));
  return { hex: encodeWordsToHex(w), loopPc };
}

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
    requestId: `v9-t2-${payload.kind}`,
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

test('v9.0 Track 2 Phase 1: persistent WASM AVR session streams GPIO, bidirectional Serial RX/TX, breakpoints & reset', async (t) => {
  if (!existsSync(wasmPath)) { t.skip('ep_kernel_wasm.wasm not built in this Node-only environment'); return; }
  const { hex, loopPc } = buildLiveEchoAndGpioHex();

  // 1. Start persistent session
  const start = await dispatchWasm({
    kind: 'avrSessionStart',
    intelHex: hex,
    boardProfile: 'uno_r3',
  });
  assert.equal(start.admitted, true, start.reason ?? 'expected admitted');
  assert.equal(start.data.pins.length, 20);
  assert.equal(start.data.fCpuHz, 16_000_000);

  // 2. Step with D2=HIGH and Serial RX "AB" -> D13 goes HIGH and Serial TX echoes "BC"
  const step1 = await dispatchWasm({
    kind: 'avrSessionStep',
    cycles: 500,
    digitalInputs: { D2: true },
    serialRx: 'AB',
  });
  assert.equal(step1.admitted, true);
  const d13High = step1.data.pins.find((p) => p.name === 'D13');
  assert.equal(d13High.high, true);
  assert.equal(step1.data.serialTxDelta, 'BC');
  assert.equal(step1.data.halted, false);

  // 3. Step again with D2=LOW and breakpoint at loopPc -> D13 flips LOW & breakpoint triggers
  const step2 = await dispatchWasm({
    kind: 'avrSessionStep',
    cycles: 500,
    digitalInputs: { D2: false },
    breakpoints: [loopPc],
  });
  assert.equal(step2.admitted, true);
  assert.equal(step2.data.breakpointHit, loopPc);
  assert.equal(step2.data.pc, loopPc);
  assert.ok(step2.data.cycles > step1.data.cycles);

  // 4. Single-step advances PC past breakpoint
  const step3 = await dispatchWasm({
    kind: 'avrSessionStep',
    singleStep: true,
    digitalInputs: { D2: false },
  });
  assert.equal(step3.admitted, true);
  assert.equal(step3.data.instructionsExecuted, step2.data.instructionsExecuted + 1);

  // 5. Reset restores PC=0 & clears serial log while preserving flash
  const rst = await dispatchWasm({ kind: 'avrSessionReset' });
  assert.equal(rst.admitted, true);
  assert.equal(rst.data.pc, 0);
  assert.equal(rst.data.serialTxTotal, '');
});