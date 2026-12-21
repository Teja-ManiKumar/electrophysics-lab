import test from 'node:test';
import assert from 'node:assert/strict';
import {
  findPortBySuffix,
  parseNgspiceScalars,
  parseVerilogModulePorts,
  sha256Hex,
  verifyTrack6gDumpIntegrity,
} from '../scripts/v4-oracles/track6g-logic-mixed-oracle.mjs';

function makeValidEnvelope() {
  const payloadObj = {
    logicFullAdder: { vectors: [] },
    logicCounter3: { epSequence: [] },
    logicShift4: { epSequence: [] },
    logicAluSubAcc: { epSequence: [] },
    logicQ4CounterInv: { epSequence: [] },
    logicNegctrls: { setupViolationCaught: true, holdViolationCaught: true, badRtlRefused: true },
    mixedRcBridge: { epAdcCrossNs: 123.4 },
    mixedRingOsc: { epPeriodNs: 204.2 },
    mixedBusContentionNegctrl: { epBusV: 2.5 },
    mixedTristateBus: { epAdcCrossNs: 137.9 },
    mixedAvrPwmRcAdc: { epAdcCode: 512 },
  };
  const payloadJson = JSON.stringify(payloadObj);
  return {
    schema: 'track6g-logic-mixed-oracle-v1',
    payloadSha256: sha256Hex(payloadJson),
    payloadJson,
  };
}

test('Track 6G dump verifier accepts valid SHA-256 envelope and rejects 1-byte tamper', () => {
  const env = makeValidEnvelope();
  assert.equal(verifyTrack6gDumpIntegrity(env).ok, true);

  const tampered = { ...env, payloadJson: env.payloadJson.replace('123.4', '123.5') };
  const res = verifyTrack6gDumpIntegrity(tampered);
  assert.equal(res.ok, false);
  assert.match(res.errors[0], /SHA-256 mismatch/);
});

test('Track 6G Verilog port parser and ngspice scalar parser extract exact tokens', () => {
  const rtl = `
\`timescale 1ps / 1ps
module counter3_ep (
    input  wire clk,
    input  wire rst,
    input  wire en,
    output wire count_0,
    output wire count_1
);
endmodule`;
  const parsed = parseVerilogModulePorts(rtl);
  assert.equal(parsed.moduleName, 'counter3_ep');
  assert.deepEqual(parsed.inputs, ['clk', 'rst', 'en']);
  assert.deepEqual(parsed.outputs, ['count_0', 'count_1']);

  const ngOut = `
v50                 =  1.930656e+00
tcross              =  1.234072e-07
v(bus) = 2.500000e+00
i(vhi) = -1.000000e-01
`;
  const scalars = parseNgspiceScalars(ngOut);
  assert.equal(scalars.v50, 1.930656);
  assert.equal(scalars.tcross, 1.234072e-7);
  assert.equal(scalars['v(bus)'], 2.5);
  assert.equal(scalars['i(vhi)'], -0.1);
});

test('Track 6G port matcher resolves ep-logic IN_<name>_0 and CLK_<name> synthesized ports', () => {
  assert.equal(findPortBySuffix(['IN_a_0', 'IN_b_0', 'IN_cin_0'], 'a'), 'IN_a_0');
  assert.equal(findPortBySuffix(['IN_a_0', 'IN_b_0', 'IN_cin_0'], 'cin'), 'IN_cin_0');
  assert.equal(findPortBySuffix(['CLK_clk', 'IN_rst_0', 'IN_en_0'], 'clk'), 'CLK_clk');
  assert.equal(findPortBySuffix(['CLK_clk', 'IN_rst_0', 'IN_en_0'], 'rst'), 'IN_rst_0');
  assert.equal(findPortBySuffix(['clk', 'rst', 'en', 'count_0', 'count_1'], 'count_1'), 'count_1');
});