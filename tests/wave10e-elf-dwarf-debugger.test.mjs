import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { verifyElfDebugAssertions } from '../scripts/v4-oracles/track10e-elf-dwarf-oracle.mjs';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, '..');
const wasmPath = path.join(repoRoot, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');

/** Minimal pure-JS ELF32 + DWARF-4 builder mirroring ep-core for WASM end-to-end tests. */
function buildSyntheticElf32({ machine, codeBytes, symbols, sourceFile, lines }) {
  const pushU16 = (arr, v) => arr.push(v & 0xff, (v >> 8) & 0xff);
  const pushU32 = (arr, v) => arr.push(v & 0xff, (v >> 8) & 0xff, (v >> 16) & 0xff, (v >>> 24) & 0xff);
  const addStr = (arr, s) => {
    const off = arr.length;
    for (const b of Buffer.from(s, 'utf8')) arr.push(b);
    arr.push(0);
    return off;
  };

  const shstr = [0];
  const shText = addStr(shstr, '.text');
  const shSym = addStr(shstr, '.symtab');
  const shStr = addStr(shstr, '.strtab');
  const shDline = addStr(shstr, '.debug_line');
  const shShstr = addStr(shstr, '.shstrtab');

  const strtab = [0];
  const symtab = new Array(16).fill(0);
  for (const [name, addr, size, info] of symbols) {
    const noff = addStr(strtab, name);
    pushU32(symtab, noff);
    pushU32(symtab, addr);
    pushU32(symtab, size);
    symtab.push(info, 0);
    pushU16(symtab, 1);
  }

  const dlHdr = [1, 1, 1, 251, 14, 13, 0, 1, 1, 1, 1, 0, 0, 0, 1, 0, 0, 1, 0];
  for (const b of Buffer.from(sourceFile, 'utf8')) dlHdr.push(b);
  dlHdr.push(0, 0, 0, 0, 0);

  const dlProg = [];
  let prevLine = 1;
  let maxAddr = 0;
  for (const [addr, line] of lines) {
    dlProg.push(0, 5, 2);
    pushU32(dlProg, addr);
    let delta = line - prevLine;
    prevLine = line;
    dlProg.push(3);
    while (true) {
      let byte = delta & 0x7f;
      delta >>= 7;
      const done = (delta === 0 && (byte & 0x40) === 0) || (delta === -1 && (byte & 0x40) !== 0);
      if (!done) byte |= 0x80;
      dlProg.push(byte);
      if (done) break;
    }
    dlProg.push(1);
    maxAddr = Math.max(maxAddr, addr + 4);
  }
  dlProg.push(0, 5, 2);
  pushU32(dlProg, maxAddr);
  dlProg.push(0, 1, 1);

  const dline = [];
  pushU32(dline, 2 + 4 + dlHdr.length + dlProg.length);
  pushU16(dline, 4);
  pushU32(dline, dlHdr.length);
  dline.push(...dlHdr, ...dlProg);

  const phoff = 52;
  const textOff = phoff + 32;
  const symOff = textOff + codeBytes.length;
  const strOff = symOff + symtab.length;
  const dlOff = strOff + strtab.length;
  const shstrOff = dlOff + dline.length;
  const shoff = shstrOff + shstr.length;

  const elf = [0x7f, 0x45, 0x4c, 0x46, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0];
  pushU16(elf, 2);
  pushU16(elf, machine);
  pushU32(elf, 1);
  pushU32(elf, 0);
  pushU32(elf, phoff);
  pushU32(elf, shoff);
  pushU32(elf, 0);
  pushU16(elf, 52);
  pushU16(elf, 32);
  pushU16(elf, 1);
  pushU16(elf, 40);
  pushU16(elf, 6);
  pushU16(elf, 5);

  pushU32(elf, 1);
  pushU32(elf, textOff);
  pushU32(elf, 0);
  pushU32(elf, 0);
  pushU32(elf, codeBytes.length);
  pushU32(elf, codeBytes.length);
  pushU32(elf, 5);
  pushU32(elf, 4);

  elf.push(...codeBytes, ...symtab, ...strtab, ...dline, ...shstr);

  const pushShdr = (name, type, flags, addr, off, sz, link, esz) => {
    pushU32(elf, name);
    pushU32(elf, type);
    pushU32(elf, flags);
    pushU32(elf, addr);
    pushU32(elf, off);
    pushU32(elf, sz);
    pushU32(elf, link);
    pushU32(elf, 0);
    pushU32(elf, 1);
    pushU32(elf, esz);
  };
  pushShdr(0, 0, 0, 0, 0, 0, 0, 0);
  pushShdr(shText, 1, 6, 0, textOff, codeBytes.length, 0, 0);
  pushShdr(shSym, 2, 0, 0, symOff, symtab.length, 3, 16);
  pushShdr(shStr, 3, 0, 0, strOff, strtab.length, 0, 0);
  pushShdr(shDline, 1, 0, 0, dlOff, dline.length, 0, 0);
  pushShdr(shShstr, 3, 0, 0, shstrOff, shstr.length, 0, 0);

  return Buffer.from(elf).toString('base64');
}

let cachedWasm = null;
async function loadWasmDispatcher() {
  if (cachedWasm) return cachedWasm;
  const enc = new TextEncoder();
  const dec = new TextDecoder();
  const mod = await WebAssembly.compile(readFileSync(wasmPath));
  let mem = null;
  const imports = {};
  for (const imp of WebAssembly.Module.imports(mod)) {
    if (!imports[imp.module]) imports[imp.module] = {};
    if (imp.kind !== 'function') continue;
    imports[imp.module][imp.name] = imp.name.includes('wbindgen_throw')
      ? (ptr, len) => { throw new Error(dec.decode(new Uint8Array(mem.buffer, ptr, len))); }
      : () => 0;
  }
  const inst = await WebAssembly.instantiate(mod, imports);
  mem = inst.exports.memory;
  const exp = inst.exports;
  cachedWasm = (payload) => {
    const reqBytes = enc.encode(JSON.stringify({
      version: 'ep-kernel/live/1',
      requestId: 'wave10e-' + payload.kind,
      workspaceId: 'chip',
      payload,
    }));
    const ptr = exp.ep_wasm_alloc(reqBytes.length);
    try {
      new Uint8Array(exp.memory.buffer, ptr, reqBytes.length).set(reqBytes);
      const outLen = exp.ep_wasm_dispatch(ptr, reqBytes.length);
      const outPtr = exp.ep_wasm_out_ptr();
      const len = Math.min(outLen, exp.ep_wasm_out_len());
      return JSON.parse(dec.decode(new Uint8Array(exp.memory.buffer, outPtr, len)));
    } finally {
      exp.ep_wasm_free(ptr, reqBytes.length);
    }
  };
  return cachedWasm;
}

test('Wave 10E: verifyElfDebugAssertions validates DWARF, breakpoints & watchpoints fail-closed', () => {
  const ok = verifyElfDebugAssertions({
    haltedCleanly: true,
    dwarfVersion: 4,
    mainBreakpointHit: true,
    sourceStepLines: [34, 37, 41],
    watchpointHit: { symbol: 'g_watch_var', addr: 0x0100, newValue: 0x5a },
  });
  assert.equal(ok.ok, true);

  const bad = verifyElfDebugAssertions({
    haltedCleanly: true,
    dwarfVersion: null,
    mainBreakpointHit: false,
    sourceStepLines: [],
    watchpointHit: null,
  });
  assert.equal(bad.ok, false);
  assert.ok(bad.issues.length >= 3);
});

test('Wave 10E WASM: elfDebugInspect & elfDebugRun execute AVR and RV32IM ELF32+DWARF with watchpoints', async (t) => {
  if (!existsSync(wasmPath)) {
    t.skip('ep_kernel_wasm.wasm not present');
    return;
  }
  const call = await loadWasmDispatcher();

  // 1. AVR ELF32+DWARF4: LDI r16,0x42; STS 0x0400,r16; BREAK
  const avrWords = [0xe402, 0x9300, 0x0400, 0x9598];
  const avrCode = [];
  for (const w of avrWords) avrCode.push(w & 0xff, (w >> 8) & 0xff);
  const avrB64 = buildSyntheticElf32({
    machine: 83,
    codeBytes: avrCode,
    symbols: [
      ['main', 0, 8, (1 << 4) | 2],
      ['g_val', 0x00800400, 1, (1 << 4) | 1],
    ],
    sourceFile: 'app/avr_main.c',
    lines: [[0, 10], [2, 11], [6, 12]],
  });

  const avrInspect = call({ kind: 'elfDebugInspect', elfBase64: avrB64 });
  assert.equal(avrInspect.admitted, true, `AVR inspect failed: ${avrInspect.reason}`);
  assert.equal(avrInspect.data.arch, 'avr');
  assert.equal(avrInspect.data.dwarfVersion, 4);
  assert.equal(avrInspect.data.symbolCount, 2);

  const avrWp = call({
    kind: 'elfDebugRun',
    elfBase64: avrB64,
    mode: 'continue',
    maxCycles: 1000,
    watchpoints: [{ id: 'wp1', symbol: 'g_val' }],
  });
  assert.equal(avrWp.admitted, true, `AVR run failed: ${avrWp.reason}`);
  assert.equal(avrWp.data.report.stopReason, 'watchpoint_hit');
  assert.equal(avrWp.data.report.watchpointHit.newValue, 0x42);
  assert.equal(avrWp.data.report.watchpointHit.line, 11);

  // 2. RV32IM ELF32+DWARF4: UART 'H' + EBREAK
  const lui = (rd, imm20) => (((imm20 & 0xfffff) << 12) | ((rd & 31) << 7) | 0x37) >>> 0;
  const addi = (rd, rs1, imm12) => ((((imm12 & 0xfff) << 20) | ((rs1 & 31) << 15) | ((rd & 31) << 7) | 0x13)) >>> 0;
  const sw = (rs1, rs2, imm12) => ((((imm12 >> 5) & 0x7f) << 25) | ((rs2 & 31) << 20) | ((rs1 & 31) << 15) | (2 << 12) | ((imm12 & 31) << 7) | 0x23) >>> 0;
  const rvWords = [lui(1, 0xf), addi(2, 0, 72), sw(1, 2, 0), 0x00100073];
  const rvCode = [];
  for (const w of rvWords) rvCode.push(w & 0xff, (w >> 8) & 0xff, (w >> 16) & 0xff, (w >>> 24) & 0xff);
  const rvB64 = buildSyntheticElf32({
    machine: 243,
    codeBytes: rvCode,
    symbols: [['main', 0, 16, (1 << 4) | 2]],
    sourceFile: 'app/rv32_uart.c',
    lines: [[0, 20], [4, 21], [8, 22], [12, 23]],
  });

  const rvRun = call({ kind: 'elfDebugRun', elfBase64: rvB64, mode: 'continue', maxCycles: 500 });
  assert.equal(rvRun.admitted, true, `RV32 run failed: ${rvRun.reason}`);
  assert.equal(rvRun.data.arch, 'riscv32');
  assert.equal(rvRun.data.report.stopReason, 'halted_or_trap');
  assert.equal(rvRun.data.report.uartTxUtf8, 'H');

  // 3. Fail-closed refusal on corrupted ELF bytes.
  const bad = call({ kind: 'elfDebugInspect', elfBase64: Buffer.from('NOT_ELF').toString('base64') });
  assert.equal(bad.admitted, false);
});