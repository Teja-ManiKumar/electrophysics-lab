import test from 'node:test';
import assert from 'node:assert/strict';
import {
  TRACK6B_DUMP_FORMAT,
  buildOpenStaTcl,
  mutateSpiceForLvsNegCtrl,
  parseOpenStaReport,
  parseSequentialOpenStaReport,
  sha256Hex,
  verifyDumpIntegrity,
} from '../scripts/v4-oracles/track6b-silicon-oracle.mjs';

test('Track 6B OpenSTA TCL builder and report parser handle combinational and sequential Setup/Hold', () => {
  const combTcl = buildOpenStaTcl({
    libPath: 'C:\\libs\\sky130_tt.lib',
    verilogPath: 'C:\\tmp\\full_adder.v',
    topModule: 'full_adder',
    clockPeriodNs: 10.0,
  });
  assert.match(combTcl, /read_liberty "C:\/libs\/sky130_tt\.lib"/);
  assert.match(combTcl, /link_design full_adder/);
  assert.match(combTcl, /create_clock -name vclk -period 10/);

  const seqTcl = buildOpenStaTcl({
    libPath: '/libs/sky130_tt.lib',
    verilogPath: '/tmp/counter3.v',
    topModule: 'counter3',
    clockPeriodNs: 10.0,
    clockPort: 'CLK_clk',
  });
  assert.match(seqTcl, /create_clock -name clk -period 10 \[get_ports CLK_clk\]/);
  assert.match(seqTcl, /-from \[all_registers -clock_pins\] -to \[all_registers -data_pins\] -path_delay max/);
  assert.match(seqTcl, /-from \[all_registers -clock_pins\] -to \[all_registers -data_pins\] -path_delay min/);

  const sampleSeqLog = `
=== TRACK6B_STA_SETUP ===
  1.4821   data arrival time
  8.4500   slack (MET)
=== TRACK6B_STA_HOLD ===
  0.3120   data arrival time
  0.2910   slack (MET)
`;
  const seqParsed = parseSequentialOpenStaReport(sampleSeqLog);
  assert.equal(seqParsed.setup.arrivalNs, 1.4821);
  assert.equal(seqParsed.setup.slackNs, 8.45);
  assert.equal(seqParsed.setup.status, 'MET');
  assert.equal(seqParsed.hold.arrivalNs, 0.312);
  assert.equal(seqParsed.hold.slackNs, 0.291);
  assert.equal(seqParsed.hold.status, 'MET');
});

test('Track 6B OpenSTA parser fails closed on tool errors', () => {
  assert.throws(
    () => parseOpenStaReport('Error: module full_adder not found\n'),
    /OpenSTA reported errors/,
  );
});

test('Track 6B SPICE mutator injects a deterministic single-gate LVS fault', () => {
  const spice = [
    '.subckt top VDD VSS a y',
    'MN0 y a VSS VSS sky130_fd_pr__nfet_01v8 W=4.200e-7 L=1.500e-7',
    'MP1 y a VDD VDD sky130_fd_pr__pfet_01v8 W=8.400e-7 L=1.500e-7',
    '.ends',
  ].join('\n');
  const mutated = mutateSpiceForLvsNegCtrl(spice);
  assert.match(mutated, /MN0 y VDD VSS VSS/);
  assert.match(mutated, /MP1 y a VDD VDD/);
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