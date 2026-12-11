import test from 'node:test';
import assert from 'node:assert/strict';
import {
  TRACK6B_DUMP_FORMAT,
  buildOpenStaTcl,
  parseOpenStaReport,
  sha256Hex,
  verifyDumpIntegrity,
} from '../scripts/v4-oracles/track6b-silicon-oracle.mjs';

test('Track 6B OpenSTA TCL builder and report parser extract arrival and slack accurately', () => {
  const tcl = buildOpenStaTcl({
    libPath: 'C:\\libs\\sky130_tt.lib',
    verilogPath: 'C:\\tmp\\full_adder.v',
    topModule: 'full_adder',
    clockPeriodNs: 10.0,
  });
  assert.match(tcl, /read_liberty "C:\/libs\/sky130_tt\.lib"/);
  assert.match(tcl, /link_design full_adder/);
  assert.match(tcl, /create_clock -name vclk -period 10/);

  const sampleLog = `
Startpoint: a (input port clocked by vclk)
Endpoint: sum (output port clocked by vclk)
Path Group: vclk
Path Type: max

  0.0000   clock vclk (rise edge)
  1.4821   data arrival time
 10.0000   clock vclk (rise edge)
  9.5000   data required time
  8.0179   slack (MET)
`;
  const parsed = parseOpenStaReport(sampleLog);
  assert.equal(parsed.arrivalNs, 1.4821);
  assert.equal(parsed.slackNs, 8.0179);
  assert.equal(parsed.status, 'MET');
});

test('Track 6B OpenSTA parser fails closed on tool errors', () => {
  assert.throws(
    () => parseOpenStaReport('Error: module full_adder not found\n'),
    /OpenSTA reported errors/,
  );
});

test('Track 6B dump integrity verifier detects tampered GDSII bytes', () => {
  const gds = Buffer.from([0x00, 0x06, 0x00, 0x02, 0x02, 0x58]);
  const v = 'module m(input a, output y); endmodule\n';
  const goodCase = {
    id: 'c1',
    expectDrcClean: true,
    gdsiiBase64: gds.toString('base64'),
    gdsiiByteLen: gds.length,
    gdsiiSha256: sha256Hex(gds),
    mappedVerilog: v,
    mappedVerilogSha256: sha256Hex(Buffer.from(v, 'utf8')),
    epKernel: { drcClean: true, lvsClean: true },
  };
  verifyDumpIntegrity({
    format: TRACK6B_DUMP_FORMAT,
    cases: [goodCase, goodCase, goodCase],
  });

  const tampered = { ...goodCase, gdsiiSha256: '0'.repeat(64) };
  assert.throws(
    () =>
      verifyDumpIntegrity({
        format: TRACK6B_DUMP_FORMAT,
        cases: [tampered, goodCase, goodCase],
      }),
    /GDSII SHA-256 mismatch/,
  );
});