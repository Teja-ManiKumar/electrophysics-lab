import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import {
  resolveArduinoProjectSources,
  compileArduinoSketchToHex,
  compileArduinoWithLocalBridge,
} from '../apps/electrophysics-3d/src/bays/board/arduinoSketchCompiler.mjs';
import {
  evalFuncGenAt,
  stampFuncGenElements,
  measureDmm,
  validateInstrumentRack,
  evaluateInstrumentRack,
} from '../apps/electrophysics-3d/src/bays/board/virtualLabInstruments.mjs';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const wasmPath = path.join(repoRoot, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');
const encoder = new TextEncoder();
const decoder = new TextDecoder();

let cachedExp = null;
async function dispatchWasm(payload, workspaceId = 'board') {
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
    requestId: 'wave6-' + payload.kind,
    workspaceId,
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

test('Wave 6B (3.9): multi-file Arduino #include resolver handles nested headers, guards, cycles, traversal & local avr-gcc bridge', async () => {
  const files = {
    'pins.h': '#pragma once\n#define STATUS_LED 13\n#define SENSE_PIN A0\n',
    'driver.h': [
      '#ifndef DRIVER_H',
      '#define DRIVER_H',
      '#include "pins.h"',
      'void driveStatusHigh() {',
      '  pinMode(STATUS_LED, OUTPUT);',
      '  digitalWrite(STATUS_LED, HIGH);',
      '}',
      '#endif',
    ].join('\n'),
  };
  const mainSketch = [
    '#include <Arduino.h>',
    '#include "pins.h"',
    '#include "driver.h"',
    'void setup() {',
    '  driveStatusHigh();',
    '}',
    'void loop() {',
    '  int raw = analogRead(SENSE_PIN);',
    '}',
  ].join('\n');

  const res = compileArduinoSketchToHex(mainSketch, { files, continuousLoop: true });
  assert.equal(res.ok, true, `compile diagnostics: ${res.diagnostics.join('; ')}`);
  assert.ok(res.intelHex && res.intelHex.includes(':00000001FF'));
  assert.deepEqual(res.resolvedFiles, ['pins.h', 'driver.h']);
  assert.deepEqual(res.systemIncludes, ['Arduino.h']);

  // Circular include must be refused fail-closed
  const cyc = resolveArduinoProjectSources('#include "a.h"\nvoid setup(){}\nvoid loop(){}', {
    'a.h': '#include "b.h"\n',
    'b.h': '#include "a.h"\n',
  });
  assert.equal(cyc.ok, false);
  assert.match(cyc.diagnostics.join(' '), /circular #include/i);

  // Path traversal must be refused fail-closed
  const trav = resolveArduinoProjectSources('#include "../etc/passwd"\nvoid setup(){}\nvoid loop(){}', {});
  assert.equal(trav.ok, false);
  assert.match(trav.diagnostics.join(' '), /traversal/i);

  // Local avr-gcc bridge routing when available + clean fallback when unavailable
  const mockBridge = {
    async compileArduinoSketch(flattened) {
      assert.match(flattened, /driveStatusHigh/);
      return {
        available: true,
        ok: true,
        toolchain: 'local-avr-gcc',
        intelHex: res.intelHex,
        wordCount: res.wordCount,
        diagnostics: [],
      };
    },
  };
  const bridged = await compileArduinoWithLocalBridge(mainSketch, { files, bridge: mockBridge });
  assert.equal(bridged.ok, true);
  assert.equal(bridged.toolchain, 'local-avr-gcc');

  const fallback = await compileArduinoWithLocalBridge(mainSketch, {
    files,
    bridge: { async compileArduinoSketch() { return { available: false, ok: false }; } },
  });
  assert.equal(fallback.ok, true);
  assert.equal(fallback.toolchain, 'builtin-avr-v8');

  const strictFail = await compileArduinoWithLocalBridge(mainSketch, {
    files,
    requireLocalAvrGcc: true,
    bridge: null,
  });
  assert.equal(strictFail.ok, false);
  assert.equal(strictFail.toolchain, 'local-avr-gcc-unavailable');
});

test('Wave 6A/6B WASM (3.10): compiled multi-file Arduino sketch co-simulates with external netlist (GPIO R_on droop, overcurrent & BOD)', async (t) => {
  if (!existsSync(wasmPath)) { t.skip('ep_kernel_wasm.wasm not built'); return; }

  const files = {
    'board_cfg.h': '#pragma once\n#define LED_PIN 13\n',
  };
  const sketch = [
    '#include "board_cfg.h"',
    'void setup() {',
    '  pinMode(LED_PIN, OUTPUT);',
    '  digitalWrite(LED_PIN, HIGH);',
    '}',
    'void loop() {',
    '  digitalWrite(LED_PIN, HIGH);',
    '}',
  ].join('\n');

  const compiled = compileArduinoSketchToHex(sketch, { files, continuousLoop: true });
  assert.equal(compiled.ok, true, compiled.diagnostics.join('; '));

  // 1. Finite R_on GPIO droop on 100 Ohm load + 50% resistor divider sampled on A0 net
  const cosim = await dispatchWasm({
    kind: 'mcuCircuitCosim',
    intelHex: compiled.intelHex,
    boardProfile: 'uno_r3',
    supplyV: 5.0,
    supplySeriesOhm: 0.5,
    bodLevel: '2.7v',
    nodes: ['gnd', 'vcc', 'led_node', 'divider_mid'],
    elements: [
      { kind: 'resistor', a: 'led_node', b: 'gnd', r: 100.0, label: 'R_led' },
      { kind: 'resistor', a: 'vcc', b: 'divider_mid', r: 1000.0, label: 'R_top' },
      { kind: 'resistor', a: 'divider_mid', b: 'gnd', r: 1000.0, label: 'R_bot' },
    ],
    pinMap: { D13: 'led_node', A0: 'divider_mid' },
    probeNets: ['vcc', 'led_node', 'divider_mid'],
    windowCount: 4,
    cyclesPerWindow: 200,
  });
  assert.equal(cosim.admitted, true, `refused: ${cosim.reason}`);
  const vLed = cosim.data.finalNodes.led_node;
  assert.ok(vLed > 3.7 && vLed < 4.15, `expected GPIO R_on droop ~3.98V, got ${vLed}`);
  assert.equal(cosim.data.pinOvercurrent, false);
  assert.equal(cosim.data.bodResetCount, 0);

  // 2. Heavy 8 Ohm rail load with 10 Ohm supply series R -> Vcc droop triggers BOD reset
  const bod = await dispatchWasm({
    kind: 'mcuCircuitCosim',
    intelHex: compiled.intelHex,
    boardProfile: 'uno_r3',
    supplyV: 5.0,
    supplySeriesOhm: 10.0,
    bodLevel: '2.7v',
    nodes: ['gnd', 'vcc', 'led_node'],
    elements: [
      { kind: 'resistor', a: 'vcc', b: 'gnd', r: 8.0, label: 'R_fault' },
      { kind: 'resistor', a: 'led_node', b: 'gnd', r: 1000.0, label: 'R_led' },
    ],
    pinMap: { D13: 'led_node' },
    probeNets: ['vcc', 'led_node'],
    windowCount: 3,
    cyclesPerWindow: 100,
  });
  assert.equal(bod.admitted, true);
  assert.ok(bod.data.vccMinV < 2.7, `expected Vcc droop < 2.7V, got ${bod.data.vccMinV}`);
  assert.ok(bod.data.bodResetCount >= 1, 'expected BOD reset event');
});

test('Wave 6B (Sec. 12): net-wired virtual lab instruments (FuncGen 50-ohm stamp, DMM, Oscilloscope, Logic Analyzer)', async (t) => {
  if (!existsSync(wasmPath)) { t.skip('ep_kernel_wasm.wasm not built'); return; }

  // 1. Function Generator (50 Ohm output impedance, 4 V DC) driving a 50 Ohm load -> loaded output = 2.0 V
  const fg = {
    id: 'fg1',
    kind: 'funcgen',
    outNet: 'sig',
    refNet: 'gnd',
    waveform: 'DC',
    freqHz: 0,
    amplitudeV: 4.0,
    offsetV: 0.0,
    rOutOhm: 50.0,
  };
  assert.equal(evalFuncGenAt({ ...fg, waveform: 'SQUARE', freqHz: 1000, amplitudeV: 2.5, offsetV: 2.5 }, 0.0001), 5.0);

  const baseNodes = ['gnd', 'sig'];
  const stamp = stampFuncGenElements(fg, 0, baseNodes);
  const dcRes = await dispatchWasm({
    kind: 'circuitDc',
    nodes: [...baseNodes, ...stamp.addedNodes],
    elements: [
      ...stamp.elements,
      { kind: 'resistor', a: 'sig', b: 'gnd', r: 50.0, label: 'R_load50' },
    ],
  });
  assert.equal(dcRes.admitted, true, `circuitDc refused: ${dcRes.reason}`);

  // 2. DMM wired across (sig, gnd) reads exact matched-load 2.0 V
  const dmmReadout = measureDmm(
    { id: 'dmm1', mode: 'DC_V', posNet: 'sig', negNet: 'gnd' },
    { availableNodes: baseNodes, nodeVoltages: dcRes.data.nodes },
  );
  assert.ok(Math.abs(dmmReadout.value - 2.0) < 1e-6, `expected 2.0V matched load, got ${dmmReadout.value}`);

  // 3. Oscilloscope + Logic Analyzer on a 1 kHz 50% duty square wave + indeterminate mid-rail transition
  const samples = [];
  for (let i = 0; i < 40; i++) {
    const timeS = i * 0.0001; // 100 us step -> 10 samples per 1 ms period (1 kHz)
    const phase = (i % 10);
    const vClk = phase === 0 ? 2.5 : phase < 5 ? 5.0 : 0.0; // phase 0 hits CMOS X zone (1.5V..3.5V)
    samples.push({ timeS, nodeVoltages: { gnd: 0, clk: vClk, sig: 2.0 } });
  }

  const rack = [
    { id: 'dmm_sig', kind: 'dmm', mode: 'DC_V', posNet: 'sig', negNet: 'gnd' },
    {
      id: 'scope1',
      kind: 'oscilloscope',
      channels: [{ id: 'CH1', net: 'clk', coupling: 'DC' }],
      triggerChannel: 'CH1',
      triggerLevelV: 2.0,
      triggerEdge: 'rising',
    },
    {
      id: 'la1',
      kind: 'logic_analyzer',
      channels: [{ id: 'D0', net: 'clk' }],
      thresholdPreset: 'cmos_5v',
    },
  ];
  const evalRes = evaluateInstrumentRack(rack, {
    availableNodes: ['gnd', 'clk', 'sig'],
    nodeVoltages: { gnd: 0, clk: 5.0, sig: 2.0 },
    samples,
  });
  assert.equal(evalRes.ok, true, evalRes.errors.join('; '));
  assert.equal(evalRes.readouts.scope1.triggered, true);
  assert.ok(Math.abs(evalRes.readouts.scope1.channels[0].vpp - 5.0) < 1e-6);
  assert.ok(Math.abs(evalRes.readouts.scope1.channels[0].freqHz - 1000) < 120);
  assert.equal(evalRes.readouts.la1.channels[0].indeterminateCount, 4);

  // 4. Fail-closed refusal on unbound/nonexistent net
  const badRack = validateInstrumentRack(
    [{ id: 'dmm_bad', kind: 'dmm', mode: 'DC_V', posNet: 'missing_net', negNet: 'gnd' }],
    ['gnd', 'sig'],
  );
  assert.equal(badRack.ok, false);
  assert.match(badRack.errors[0], /missing_net/);
});