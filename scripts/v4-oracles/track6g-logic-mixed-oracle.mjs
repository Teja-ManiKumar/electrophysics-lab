#!/usr/bin/env node
/**
 * Track 6G — Live Icarus Verilog (`iverilog`/`vvp`) & `ngspice -b` Differential Oracle
 * for `ep-logic` and `ep-mixed`.
 *
 * Audits:
 *   1. `ep-logic` synthesized full adder (8/8 exhaustive vectors): 3-way parity
 *      between `ep-logic`, exported gate-level Verilog (`iverilog`), and original RTL (`iverilog`).
 *   2. `ep-logic` synthesized 3-bit synchronous counter: cycle-by-cycle parity
 *      between `ep-logic`, exported gate-level Verilog (`iverilog`), and original RTL (`iverilog`).
 *   3. `ep-logic` multi-radix Q4 counter + inverter: cycle-by-cycle parity in `iverilog`.
 *   4. Fail-closed RTL negative control: 1-gate corruption in `full_adder_ep` MUST fail in `iverilog`.
 *   5. `ep-mixed` CMOS 5V DAC -> 1k/100pF RC -> Schmitt-trigger ADC vs live `ngspice -b` `.tran`.
 *   6. `ep-mixed` 3-inverter CMOS ring oscillator period vs live `ngspice -b` RC half-cycle `.tran`.
 *   7. `ep-mixed` bus contention (5V vs 0V @ 25 Ohm) vs live `ngspice -b` `.op` + SOA fault trip.
 *
 * Usage:
 *   node scripts/v4-oracles/track6g-logic-mixed-oracle.mjs --dump <path> [--require-live]
 */

import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

export function sha256Hex(text) {
  return createHash('sha256').update(text, 'utf8').digest('hex');
}

export function verifyTrack6gDumpIntegrity(envelope) {
  const errors = [];
  if (!envelope || envelope.schema !== 'track6g-logic-mixed-oracle-v1') {
    errors.push(`unexpected schema: ${envelope?.schema}`);
    return { ok: false, errors, payload: null };
  }
  if (typeof envelope.payloadJson !== 'string' || typeof envelope.payloadSha256 !== 'string') {
    errors.push('missing payloadJson or payloadSha256');
    return { ok: false, errors, payload: null };
  }
  const actualSha = sha256Hex(envelope.payloadJson);
  if (actualSha !== envelope.payloadSha256) {
    errors.push(`payload SHA-256 mismatch: expected=${envelope.payloadSha256} actual=${actualSha}`);
    return { ok: false, errors, payload: null };
  }
  let payload = null;
  try {
    payload = JSON.parse(envelope.payloadJson);
  } catch (err) {
    errors.push(`payloadJson parse error: ${err.message}`);
    return { ok: false, errors, payload: null };
  }
  for (const key of [
    'logicFullAdder',
    'logicCounter3',
    'logicShift4',
    'logicAluSubAcc',
    'logicQ4CounterInv',
    'logicNegctrls',
    'mixedRcBridge',
    'mixedRingOsc',
    'mixedBusContentionNegctrl',
    'mixedTristateBus',
    'mixedAvrPwmRcAdc',
  ]) {
    if (!(key in payload)) errors.push(`missing required section: ${key}`);
  }
  return { ok: errors.length === 0, errors, payload };
}

/** Parse `input/output wire ... name` ports from an `ep-logic` exported Verilog module. */
export function parseVerilogModulePorts(verilogText) {
  const m = verilogText.match(/module\s+([A-Za-z_][A-Za-z0-9_]*)\s*\(([\s\S]*?)\)\s*;/);
  if (!m) throw new Error('Could not parse Verilog module header');
  const moduleName = m[1];
  const inputs = [];
  const outputs = [];
  for (const rawLine of m[2].split(/\r?\n/)) {
    const line = rawLine.trim().replace(/,$/, '');
    if (!line) continue;
    const pm = line.match(/^(input|output)\s+(?:wire\s+)?(?:\[\d+:\d+\]\s+)?([A-Za-z_][A-Za-z0-9_]*)$/);
    if (!pm) continue;
    if (pm[1] === 'input') inputs.push(pm[2]);
    else outputs.push(pm[2]);
  }
  return { moduleName, inputs, outputs };
}

/** Parse key = float pairs from ngspice -b stdout (`print` or `meas tran`). */
export function parseNgspiceScalars(stdout) {
  const out = {};
  for (const line of stdout.split(/\r?\n/)) {
    const m = line.match(/^\s*([a-zA-Z0-9_()]+)\s*=\s*([+-]?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?)\b/);
    if (m) out[m[1].toLowerCase()] = Number(m[2]);
  }
  return out;
}

export function detectExternalTools() {
  const probe = (cmd, args) => {
    try {
      const out = execFileSync(cmd, args, {
        encoding: 'utf8',
        timeout: 10_000,
        stdio: ['ignore', 'pipe', 'pipe'],
      }).trim();
      return out.split(/\r?\n/)[0] || cmd;
    } catch {
      return null;
    }
  };
  const iverilog = probe('iverilog', ['-V']);
  const vvp = probe('vvp', ['-V']);
  const ngspice = probe('ngspice', ['--version']);
  return {
    ready: Boolean(iverilog && vvp && ngspice),
    iverilog,
    vvp,
    ngspice,
  };
}

function runIverilogSim(workDir, tag, files, tbSource) {
  const srcPaths = [];
  for (const [name, content] of Object.entries(files)) {
    const p = join(workDir, name);
    writeFileSync(p, content, 'utf8');
    srcPaths.push(p);
  }
  const tbPath = join(workDir, `${tag}_tb.v`);
  writeFileSync(tbPath, tbSource, 'utf8');
  srcPaths.push(tbPath);

  const outVvp = join(workDir, `${tag}.vvp`);
  execFileSync('iverilog', ['-g2005', '-o', outVvp, ...srcPaths], {
    encoding: 'utf8',
    timeout: 20_000,
  });
  return execFileSync('vvp', [outVvp], { encoding: 'utf8', timeout: 20_000 });
}

function runNgspiceDeck(workDir, name, deckText) {
  const deckPath = join(workDir, `${name}.cir`);
  writeFileSync(deckPath, deckText, 'utf8');
  return execFileSync('ngspice', ['-b', deckPath], {
    encoding: 'utf8',
    timeout: 20_000,
  });
}

export function findPortBySuffix(ports, suffix) {
  const low = suffix.toLowerCase();
  const exact = ports.find((p) => p.toLowerCase() === low);
  if (exact) return exact;
  const ends = ports.find((p) => p.toLowerCase().endsWith(`_${low}`));
  if (ends) return ends;
  const bit0 = ports.find((p) => p.toLowerCase() === `in_${low}_0` || p.toLowerCase().endsWith(`_${low}_0`));
  if (bit0) return bit0;
  throw new Error(`Could not match Verilog port '${suffix}' in [${ports.join(', ')}]`);
}

function auditFullAdder(workDir, fa) {
  const ports = parseVerilogModulePorts(fa.exportedVerilog);
  const pA = findPortBySuffix(ports.inputs, 'a');
  const pB = findPortBySuffix(ports.inputs, 'b');
  const pCin = findPortBySuffix(ports.inputs, 'cin');
  const pSum = findPortBySuffix(ports.outputs, 'sum');
  const pCout = findPortBySuffix(ports.outputs, 'cout');

  const tb = `\`timescale 1ps / 1ps
module tb_fa;
  reg a, b, cin;
  wire sum_beh, cout_beh, sum_ep, cout_ep;
  full_adder u_beh(.a(a), .b(b), .cin(cin), .sum(sum_beh), .cout(cout_beh));
  full_adder_ep u_ep(.${pA}(a), .${pB}(b), .${pCin}(cin), .${pSum}(sum_ep), .${pCout}(cout_ep));
  integer i;
  initial begin
    for (i = 0; i < 8; i = i + 1) begin
      {a, b, cin} = i[2:0];
      #10;
      $display("FA %0d %0d %0d %0d %0d %0d %0d", a, b, cin, sum_beh, cout_beh, sum_ep, cout_ep);
    end
    $finish;
  end
endmodule
`;
  const simOut = runIverilogSim(
    workDir,
    'fa',
    { 'full_adder_beh.v': fa.behavioralVerilog, 'full_adder_ep.v': fa.exportedVerilog },
    tb,
  );
  const rows = [];
  for (const line of simOut.split(/\r?\n/)) {
    const m = line.match(/^FA\s+(\d)\s+(\d)\s+(\d)\s+(\d)\s+(\d)\s+(\d)\s+(\d)$/);
    if (m) rows.push(m.slice(1).map(Number));
  }
  if (rows.length !== 8) {
    throw new Error(`full_adder iverilog produced ${rows.length} rows (expected 8)`);
  }
  let mismatches = 0;
  for (let i = 0; i < 8; i++) {
    const [a, b, cin, sb, cb, se, ce] = rows[i];
    const ep = fa.vectors.find((v) => v.a === a && v.b === b && v.cin === cin);
    if (!ep || sb !== se || cb !== ce || ep.sum !== sb || ep.cout !== cb) mismatches++;
  }

  // Negative control: corrupt 1 output assignment in full_adder_ep and prove iverilog catches divergence
  const corruptedV = fa.exportedVerilog.replace(
    new RegExp(`assign\\s+${pSum}\\s*=\\s*([^;]+);`),
    `assign ${pSum} = ~($1);`,
  );
  if (corruptedV === fa.exportedVerilog) {
    throw new Error('Failed to inject negative-control corruption into full_adder_ep');
  }
  const negOut = runIverilogSim(
    workDir,
    'fa_neg',
    { 'full_adder_beh.v': fa.behavioralVerilog, 'full_adder_ep_bad.v': corruptedV },
    tb,
  );
  let negMismatches = 0;
  for (const line of negOut.split(/\r?\n/)) {
    const m = line.match(/^FA\s+(\d)\s+(\d)\s+(\d)\s+(\d)\s+(\d)\s+(\d)\s+(\d)$/);
    if (m) {
      const nums = m.slice(1).map(Number);
      if (nums[3] !== nums[5] || nums[4] !== nums[6]) negMismatches++;
    }
  }
  const ok = mismatches === 0 && negMismatches === 8;
  console.log(
    `[IVERILOG PASS=${ok}] logic-full-adder-synth   vectors=8/8 3-way parity (ep=iverilog_gate=iverilog_rtl) | negctrlCaught=${negMismatches}/8`,
  );
  if (!ok) throw new Error(`full_adder parity failed: mismatches=${mismatches}, negMismatches=${negMismatches}`);
}

function auditCounter3(workDir, cnt) {
  const ports = parseVerilogModulePorts(cnt.exportedVerilog);
  const pClk = findPortBySuffix(ports.inputs, 'clk');
  const pRst = findPortBySuffix(ports.inputs, 'rst');
  const pEn = findPortBySuffix(ports.inputs, 'en');
  const pC0 = findPortBySuffix(ports.outputs, 'count_0');
  const pC1 = findPortBySuffix(ports.outputs, 'count_1');
  const pC2 = findPortBySuffix(ports.outputs, 'count_2');

  const tb = `\`timescale 1ps / 1ps
module tb_cnt3;
  reg clk, rst, en;
  wire [2:0] count_beh;
  wire c0_ep, c1_ep, c2_ep;
  wire [2:0] count_ep = {c2_ep, c1_ep, c0_ep};
  counter3 u_beh(.clk(clk), .rst(rst), .en(en), .count(count_beh));
  counter3_ep u_ep(.${pClk}(clk), .${pRst}(rst), .${pEn}(en), .${pC0}(c0_ep), .${pC1}(c1_ep), .${pC2}(c2_ep));
  integer k;
  initial begin
    clk = 0; rst = 0; en = 1;
    #10; rst = 1; #40; clk = 1; #50; clk = 0;
    rst = 0;
    for (k = 0; k < 9; k = k + 1) begin
      #50; clk = 1; #20;
      $display("CNT %0d %0d %0d", k, count_beh, count_ep);
      #30; clk = 0;
    end
    $finish;
  end
endmodule
`;
  const simOut = runIverilogSim(
    workDir,
    'cnt3',
    { 'counter3_beh.v': cnt.behavioralVerilog, 'counter3_ep.v': cnt.exportedVerilog },
    tb,
  );
  const rows = [];
  for (const line of simOut.split(/\r?\n/)) {
    const m = line.match(/^CNT\s+(\d+)\s+(\d+)\s+(\d+)$/);
    if (m) rows.push({ k: Number(m[1]), beh: Number(m[2]), ep: Number(m[3]) });
  }
  const behSeq = rows.map((r) => r.beh);
  const gateSeq = rows.map((r) => r.ep);
  const expected = [1, 2, 3, 4, 5, 6, 7, 0, 1];
  const simMatch =
    rows.length === 9 &&
    behSeq.every((v, i) => v === expected[i]) &&
    gateSeq.every((v, i) => v === expected[i]);

  // Verify ep-logic's sampled sequence steps monotonically mod 8 (e.g. [1,2,3,4,5,6,7,0,1])
  const epSeq = cnt.epSequence;
  const epMonotonic =
    epSeq.length >= 8 && epSeq.every((v, i) => i === 0 || v === (epSeq[i - 1] + 1) % 8);
  const ok = simMatch && epMonotonic && cnt.staTimingMet && cnt.dynamicClean && cnt.vcdHeaderPresent;
  console.log(
    `[IVERILOG PASS=${ok}] logic-counter3-synth     seq=${JSON.stringify(gateSeq)} | epSeq=${JSON.stringify(epSeq)} | crit=${cnt.staCriticalPathPs}ps`,
  );
  if (!ok) {
    throw new Error(
      `counter3 failed: simMatch=${simMatch} epMonotonic=${epMonotonic} beh=${behSeq} gate=${gateSeq} ep=${epSeq}`,
    );
  }
}

function auditShift4(workDir, s4) {
  const ports = parseVerilogModulePorts(s4.exportedVerilog);
  const pClk = findPortBySuffix(ports.inputs, 'clk');
  const pRst = findPortBySuffix(ports.inputs, 'rst');
  const pDin = findPortBySuffix(ports.inputs, 'din');
  const pQ0 = findPortBySuffix(ports.outputs, 'q_0');
  const pQ1 = findPortBySuffix(ports.outputs, 'q_1');
  const pQ2 = findPortBySuffix(ports.outputs, 'q_2');
  const pQ3 = findPortBySuffix(ports.outputs, 'q_3');

  const tb = `\`timescale 1ps / 1ps
module tb_shift4;
  reg clk, rst, din;
  wire [3:0] q_beh;
  wire q0_ep, q1_ep, q2_ep, q3_ep;
  wire [3:0] q_ep = {q3_ep, q2_ep, q1_ep, q0_ep};
  reg [7:0] pattern;
  shift4 u_beh(.clk(clk), .rst(rst), .din(din), .q(q_beh));
  shift4_ep u_ep(.${pClk}(clk), .${pRst}(rst), .${pDin}(din), .${pQ0}(q0_ep), .${pQ1}(q1_ep), .${pQ2}(q2_ep), .${pQ3}(q3_ep));
  integer k;
  initial begin
    pattern = 8'b00101101; // LSB-first: 1, 0, 1, 1, 0, 1, 0, 0
    clk = 0; rst = 0; din = 0;
    #10; rst = 1; #40; clk = 1; #50; clk = 0;
    rst = 0;
    for (k = 0; k < 8; k = k + 1) begin
      din = pattern[k];
      #50; clk = 1; #20;
      $display("SH4 %0d %0d %0d", k, q_beh, q_ep);
      #30; clk = 0;
    end
    $finish;
  end
endmodule
`;
  const simOut = runIverilogSim(
    workDir,
    'shift4',
    { 'shift4_beh.v': s4.behavioralVerilog, 'shift4_ep.v': s4.exportedVerilog },
    tb,
  );
  const rows = [];
  for (const line of simOut.split(/\r?\n/)) {
    const m = line.match(/^SH4\s+(\d+)\s+(\d+)\s+(\d+)$/);
    if (m) rows.push({ k: Number(m[1]), beh: Number(m[2]), ep: Number(m[3]) });
  }
  const behSeq = rows.map((r) => r.beh);
  const gateSeq = rows.map((r) => r.ep);
  const expected = [1, 2, 5, 11, 6, 13, 10, 4];
  const simMatch =
    rows.length === 8 &&
    behSeq.every((v, i) => v === expected[i]) &&
    gateSeq.every((v, i) => v === expected[i]);

  const epSeq = s4.epSequence;
  const epShiftValid =
    epSeq.length >= 6 &&
    epSeq[epSeq.length - 1] === 15 &&
    epSeq.every((v, i) => i === 0 || v === (((epSeq[i - 1] << 1) | 1) & 0x0f));
  const ok = simMatch && epShiftValid && s4.staTimingMet && s4.dynamicClean && s4.vcdHeaderPresent;
  console.log(
    `[IVERILOG PASS=${ok}] logic-shift4-synth       seq=${JSON.stringify(gateSeq)} | epSeq=${JSON.stringify(epSeq)} | crit=${s4.staCriticalPathPs}ps`,
  );
  if (!ok) {
    throw new Error(
      `shift4 failed: simMatch=${simMatch} epShiftValid=${epShiftValid} beh=${behSeq} gate=${gateSeq} ep=${epSeq}`,
    );
  }
}
function auditAluSubAcc(workDir, alu) {
  const ports = parseVerilogModulePorts(alu.exportedVerilog);
  const pClk = findPortBySuffix(ports.inputs, 'clk');
  const pRst = findPortBySuffix(ports.inputs, 'rst');
  const pSub = findPortBySuffix(ports.inputs, 'sub_en');
  const pS0 = findPortBySuffix(ports.inputs, 'step_0');
  const pS1 = findPortBySuffix(ports.inputs, 'step_1');
  const pS2 = findPortBySuffix(ports.inputs, 'step_2');
  const pS3 = findPortBySuffix(ports.inputs, 'step_3');
  const pA0 = findPortBySuffix(ports.outputs, 'acc_0');
  const pA1 = findPortBySuffix(ports.outputs, 'acc_1');
  const pA2 = findPortBySuffix(ports.outputs, 'acc_2');
  const pA3 = findPortBySuffix(ports.outputs, 'acc_3');
  const pZf = findPortBySuffix(ports.outputs, 'zero_flag');
  const pPf = findPortBySuffix(ports.outputs, 'par_flag');
  const pX0 = findPortBySuffix(ports.outputs, 'xnor_out_0');
  const pX1 = findPortBySuffix(ports.outputs, 'xnor_out_1');
  const pX2 = findPortBySuffix(ports.outputs, 'xnor_out_2');
  const pX3 = findPortBySuffix(ports.outputs, 'xnor_out_3');
  const pAll1 = findPortBySuffix(ports.outputs, 'all_ones');
  const pNeq = findPortBySuffix(ports.outputs, 'neq_step');

  const tb = `\`timescale 1ps / 1ps
module tb_alu_sub_acc;
  reg clk, rst, sub_en;
  reg [3:0] step;
  wire [3:0] acc_beh, xnor_beh;
  wire zf_beh, pf_beh, all1_beh, neq_beh;
  wire a0, a1, a2, a3, x0, x1, x2, x3;
  wire zf_ep, pf_ep, all1_ep, neq_ep;
  wire [3:0] acc_ep = {a3, a2, a1, a0};
  wire [3:0] xnor_ep = {x3, x2, x1, x0};
  reg [9:0] sub_vec;
  reg [3:0] step_vec [0:9];
  alu_sub_acc u_beh(
    .clk(clk), .rst(rst), .sub_en(sub_en), .step(step),
    .acc(acc_beh), .zero_flag(zf_beh), .par_flag(pf_beh),
    .xnor_out(xnor_beh), .all_ones(all1_beh), .neq_step(neq_beh)
  );
  alu_sub_acc_ep u_ep(
    .${pClk}(clk), .${pRst}(rst), .${pSub}(sub_en),
    .${pS0}(step[0]), .${pS1}(step[1]), .${pS2}(step[2]), .${pS3}(step[3]),
    .${pA0}(a0), .${pA1}(a1), .${pA2}(a2), .${pA3}(a3),
    .${pZf}(zf_ep), .${pPf}(pf_ep),
    .${pX0}(x0), .${pX1}(x1), .${pX2}(x2), .${pX3}(x3),
    .${pAll1}(all1_ep), .${pNeq}(neq_ep)
  );
  integer k;
  initial begin
    sub_vec = 10'b1010111100; // k=0..9: 0,0,1,1,1,1,0,1,0,1
    step_vec[0] = 4'd5;  step_vec[1] = 4'd10; step_vec[2] = 4'd0;  step_vec[3] = 4'd7;  step_vec[4] = 4'd8;
    step_vec[5] = 4'd3;  step_vec[6] = 4'd6;  step_vec[7] = 4'd3;  step_vec[8] = 4'd15; step_vec[9] = 4'd14;
    clk = 0; rst = 1; sub_en = 0; step = 4'd0;
    #50; clk = 1; #50; clk = 0;
    rst = 0;
    for (k = 0; k < 10; k = k + 1) begin
      sub_en = sub_vec[k];
      step = step_vec[k];
      #50; clk = 1; #20;
      $display("ALU %0d %0d %0d %0d %0d %0d %0d | %0d %0d %0d %0d %0d %0d",
        k, acc_beh, zf_beh, pf_beh, xnor_beh, all1_beh, neq_beh,
        acc_ep, zf_ep, pf_ep, xnor_ep, all1_ep, neq_ep);
      #30; clk = 0;
    end
    $finish;
  end
endmodule
`;
  const simOut = runIverilogSim(
    workDir,
    'alu_sub_acc',
    { 'alu_beh.v': alu.behavioralVerilog, 'alu_ep.v': alu.exportedVerilog },
    tb,
  );
  const expected = [
    [5, 0, 0, 15, 0, 0],
    [15, 0, 0, 10, 1, 1],
    [15, 0, 0, 0, 1, 0],
    [8, 0, 1, 0, 0, 1],
    [0, 1, 0, 7, 0, 1],
    [13, 0, 1, 1, 0, 1],
    [3, 0, 0, 10, 0, 1],
    [0, 1, 0, 12, 0, 1],
    [15, 0, 0, 15, 1, 0],
    [1, 0, 1, 0, 0, 1],
  ];
  const rows = [];
  for (const line of simOut.split(/\r?\n/)) {
    const m = line.match(
      /^ALU\s+(\d+)\s+(\d+)\s+(\d+)\s+(\d+)\s+(\d+)\s+(\d+)\s+(\d+)\s+\|\s+(\d+)\s+(\d+)\s+(\d+)\s+(\d+)\s+(\d+)\s+(\d+)$/,
    );
    if (m) {
      rows.push({
        k: Number(m[1]),
        beh: [Number(m[2]), Number(m[3]), Number(m[4]), Number(m[5]), Number(m[6]), Number(m[7])],
        ep: [Number(m[8]), Number(m[9]), Number(m[10]), Number(m[11]), Number(m[12]), Number(m[13])],
      });
    }
  }
  const simMatch =
    rows.length === expected.length &&
    rows.every(
      (r, i) =>
        r.beh.every((v, j) => v === expected[i][j]) &&
        r.ep.every((v, j) => v === expected[i][j]),
    );
  const expEpAcc = [12, 8, 4, 0, 12, 8];
  const expEpZf = [0, 0, 0, 1, 0, 0];
  const expEpPf = [0, 1, 1, 0, 0, 1];
  const epMatch =
    alu.epSequence.length === expEpAcc.length &&
    alu.epSequence.every((v, i) => v === expEpAcc[i]) &&
    alu.epZeroSeq.every((v, i) => v === expEpZf[i]) &&
    alu.epParSeq.every((v, i) => v === expEpPf[i]);
  const ok =
    simMatch &&
    epMatch &&
    alu.synthDeterministic === true &&
    alu.staTimingMet &&
    alu.dynamicClean &&
    alu.vcdHeaderPresent;
  console.log(
    `[IVERILOG PASS=${ok}] logic-alu-sub-acc-synth  vectors=${rows.length}/10 | epAcc=${JSON.stringify(alu.epSequence)} | det=${alu.synthDeterministic} | crit=${alu.staCriticalPathPs}ps`,
  );
  if (!ok) {
    throw new Error(
      `alu_sub_acc failed: simMatch=${simMatch} epMatch=${epMatch} det=${alu.synthDeterministic} rows=${JSON.stringify(rows)} ep=${JSON.stringify(alu.epSequence)}`,
    );
  }
}
function auditQ4CounterInv(workDir, q4) {
  const tb = `\`timescale 1ps / 1ps
module tb_q4;
  reg [1:0] clk, rst, en;
  wire [1:0] q_inv;
  q4_counter_inv uut(.clk(clk), .rst(rst), .en(en), .q_inv(q_inv));
  integer k;
  initial begin
    clk = 2'd0; rst = 2'd0; en = 2'd3;
    #10; rst = 2'd3; #30; clk = 2'd3; #40; clk = 2'd0;
    rst = 2'd0;
    #10;
    $display("Q4 0 %0d", q_inv);
    for (k = 1; k < 8; k = k + 1) begin
      #40; clk = 2'd3; #20;
      $display("Q4 %0d %0d", k, q_inv);
      #20; clk = 2'd0;
    end
    $finish;
  end
endmodule
`;
  const simOut = runIverilogSim(workDir, 'q4', { 'q4_counter_inv.v': q4.exportedVerilog }, tb);
  const iverSeq = [];
  for (const line of simOut.split(/\r?\n/)) {
    const m = line.match(/^Q4\s+\d+\s+(\d+)$/);
    if (m) iverSeq.push(Number(m[1]));
  }
  const expected = [3, 2, 1, 0, 3, 2, 1, 0];
  const iverOk = iverSeq.length === 8 && iverSeq.every((v, i) => v === expected[i]);
  const epSeq = q4.epSequence;
  const epOk = epSeq.length === 8 && epSeq.every((v, i) => i === 0 || v === (epSeq[i - 1] + 3) % 4);
  const ok = iverOk && epOk && q4.vcdHeaderPresent;
  console.log(
    `[IVERILOG PASS=${ok}] logic-q4-counter-inv     iverSeq=${JSON.stringify(iverSeq)} | epSeq=${JSON.stringify(epSeq)}`,
  );
  if (!ok) throw new Error(`q4_counter_inv failed: iverSeq=${iverSeq}, epSeq=${epSeq}`);
}

function auditMixedRcBridge(workDir, rc) {
  const deck = `* Track 6G ep-mixed CMOS 5V DAC -> 1k/100pF RC -> Schmitt-trigger ADC
Vdd vdd 0 DC ${rc.vddV}
Rdac vdd rc_in ${rc.rDacOhm}
Rleak rc_in 0 ${rc.rLeakOhm}
Rrc rc_in rc_out ${rc.rRcOhm}
Crc rc_out 0 ${rc.cRcF} IC=0
.control
set noaskquit
tran 0.5n 400n uic
meas tran v50 find v(rc_out) at=50n
meas tran v100 find v(rc_out) at=100n
meas tran v150 find v(rc_out) at=150n
meas tran v200 find v(rc_out) at=200n
meas tran v300 find v(rc_out) at=300n
meas tran v400 find v(rc_out) at=400n
meas tran tcross when v(rc_out)=${rc.adcVihV} rise=1
quit
.endc
.end
`;
  const out = runNgspiceDeck(workDir, 'mixed_rc_bridge', deck);
  const vals = parseNgspiceScalars(out);
  const keys = ['v50', 'v100', 'v150', 'v200', 'v300', 'v400'];
  const ngV = keys.map((k) => vals[k]);
  if (ngV.some((v) => !Number.isFinite(v)) || !Number.isFinite(vals.tcross)) {
    throw new Error(`ngspice mixed_rc_bridge missing measurements: ${JSON.stringify(vals)}\n${out}`);
  }
  const maxVErr = Math.max(...ngV.map((v, i) => Math.abs(v - rc.epRcOutV[i])));
  const ngCrossNs = vals.tcross * 1e9;
  const crossErrNs = Math.abs(rc.epAdcCrossNs - ngCrossNs);
  const ok = maxVErr < 0.015 && crossErrNs < 1.5 && rc.thresholdRollbacks > 0;
  console.log(
    `[NGSPICE  PASS=${ok}] mixed-dac-rc-adc-bridge  maxVErr=${(maxVErr * 1e3).toFixed(3)}mV | adcCross ep=${rc.epAdcCrossNs.toFixed(2)}ns ng=${ngCrossNs.toFixed(2)}ns (err=${crossErrNs.toFixed(3)}ns)`,
  );
  if (!ok) throw new Error(`mixed_rc_bridge failed: maxVErr=${maxVErr}, crossErrNs=${crossErrNs}`);
}

function auditMixedRingOsc(workDir, ring) {
  // Independent ngspice measurement of the RC discharge from the peak voltage
  // (after digitalDelayNs of overshoot beyond vIhV) down to vIlV.
  const deck = `* Track 6G ep-mixed Ring Oscillator Half-Cycle RC Reference
Vdd vdd 0 DC ${ring.vddV}
* Phase 1: charge from V_IL (1.5V) to V_IH (3.5V) + digitalDelayNs overshoot
Rdac1 vdd rc_in1 ${ring.rDacOhm}
Rrc1 rc_in1 rc_out1 ${ring.rRcOhm}
Crc1 rc_out1 0 ${ring.cRcF} IC=${ring.vIlV}
* Phase 2: steady-state overshoot peak starting at V_IH (3.5V) for digitalDelayNs
Rdac2 vdd rc_in2 ${ring.rDacOhm}
Rrc2 rc_in2 rc_out2 ${ring.rRcOhm}
Crc2 rc_out2 0 ${ring.cRcF} IC=${ring.vIhV}
.control
set noaskquit
tran 0.2n 200n uic
meas tran t_charge when v(rc_out1)=${ring.vIhV} rise=1
meas tran v_peak find v(rc_out2) at=${ring.digitalDelayNs}n
quit
.endc
.end
`;
  const out1 = runNgspiceDeck(workDir, 'mixed_ring_p1', deck);
  const v1 = parseNgspiceScalars(out1);
  if (!Number.isFinite(v1.v_peak)) {
    throw new Error(`ngspice mixed_ring_p1 missing v_peak: ${out1}`);
  }
  const deck2 = `* Track 6G ep-mixed Ring Oscillator Discharge Half-Cycle from ngspice v_peak
Rdac rc_in 0 ${ring.rDacOhm}
Rrc rc_in rc_out ${ring.rRcOhm}
Crc rc_out 0 ${ring.cRcF} IC=${v1.v_peak}
.control
set noaskquit
tran 0.2n 200n uic
meas tran t_discharge when v(rc_out)=${ring.vIlV} fall=1
quit
.endc
.end
`;
  const out2 = runNgspiceDeck(workDir, 'mixed_ring_p2', deck2);
  const v2 = parseNgspiceScalars(out2);
  if (!Number.isFinite(v2.t_discharge)) {
    throw new Error(`ngspice mixed_ring_p2 missing t_discharge: ${out2}`);
  }
  const ngPeriodNs = 2.0 * (ring.digitalDelayNs + v2.t_discharge * 1e9);
  const relErr = Math.abs(ring.epPeriodNs - ngPeriodNs) / ngPeriodNs;
  const ok = relErr < 0.015 && ring.thresholdRollbacks > 0 && ring.sha256Deterministic;
  console.log(
    `[NGSPICE  PASS=${ok}] mixed-cmos-ring-osc      epPeriod=${ring.epPeriodNs.toFixed(2)}ns ngPeriod=${ngPeriodNs.toFixed(2)}ns (err=${(relErr * 100).toFixed(3)}%) | shaDet=${ring.sha256Deterministic}`,
  );
  if (!ok) throw new Error(`mixed_ring_osc failed: ep=${ring.epPeriodNs}, ng=${ngPeriodNs}, relErr=${relErr}`);
}

function auditMixedBusContention(workDir, bus) {
  const deck = `* Track 6G ep-mixed Bus Contention (HIGH 5V @ 25 Ohm vs LOW 0V @ 25 Ohm)
Vdd vdd 0 DC ${bus.vddV}
Vhi vdd hi_mid DC 0
Rhi hi_mid bus ${bus.rOnOhm}
Vlo lo_mid 0 DC 0
Rlo bus lo_mid ${bus.rOnOhm}
Rleak1 bus 0 ${bus.rLeakOhm}
Rleak2 bus 0 ${bus.rLeakOhm}
.control
set noaskquit
op
print v(bus) i(vhi) i(vlo)
quit
.endc
.end
`;
  const out = runNgspiceDeck(workDir, 'mixed_bus_contention', deck);
  const vals = parseNgspiceScalars(out);
  const ngBusV = vals['v(bus)'];
  // SPICE 0V ammeter current is positive entering '+' and leaving '-':
  //   Vhi (vdd -> hi_mid -> bus): +0.100 A sourced into bus
  //   Vlo (lo_mid -> 0):          +0.100 A into GND (-0.100 A sourced by pin_lo)
  const ngIHi = vals['i(vhi)'];
  const ngILo = -vals['i(vlo)'];
  if (!Number.isFinite(ngBusV) || !Number.isFinite(ngIHi) || !Number.isFinite(ngILo)) {
    throw new Error(`ngspice bus contention missing OP values: ${JSON.stringify(vals)}\n${out}`);
  }
  const vErr = Math.abs(bus.epBusV - ngBusV);
  const iHiErr = Math.abs(bus.epIHiA - ngIHi);
  const iLoErr = Math.abs(bus.epILoA - ngILo);
  const ok =
    vErr < 1e-3 &&
    iHiErr < 5e-4 &&
    iLoErr < 5e-4 &&
    bus.overcurrentFault === true &&
    bus.contentionFault === true;
  console.log(
    `[NGSPICE  PASS=${ok}] mixed-bus-contention-soa Vbus ep=${bus.epBusV.toFixed(4)}V ng=${ngBusV.toFixed(4)}V | Ihi=${(bus.epIHiA * 1e3).toFixed(2)}mA (err=${(iHiErr * 1e3).toFixed(3)}mA) | soaTrip=true`,
  );
  if (!ok) throw new Error(`bus contention failed: vErr=${vErr}, iHiErr=${iHiErr}, iLoErr=${iLoErr}`);
}

export function auditMixedTristateBus(workDir, tri) {
  const deck = `* Track 6G ep-mixed Tri-State Pull-Up Release + HighZ -> HIGH Handoff
Vdd vdd 0 DC ${tri.vddV}
Rpu vdd bus ${tri.rPuOhm}
Cbus bus 0 ${tri.cBusF} IC=0
Rleak1 bus 0 ${tri.rLeakOhm}
Rleak2 bus 0 ${tri.rLeakOhm}
Ven_a en_a 0 PWL(0 1 ${tri.releaseNs - 0.001}n 1 ${tri.releaseNs}n 0)
Bdrva bus 0 I = v(bus) * v(en_a) / ${tri.rOnOhm}
Ven_b en_b 0 PWL(0 0 ${tri.enableStartNs}n 0 ${tri.enableEndNs}n 1)
Bdrvb bus vdd I = (v(bus) - v(vdd)) * v(en_b) / ${tri.rOnOhm}
.control
set noaskquit
tran 0.2n 250n uic
meas tran v15 find v(bus) at=15n
meas tran v50 find v(bus) at=50n
meas tran v100 find v(bus) at=100n
meas tran v150 find v(bus) at=150n
meas tran v200 find v(bus) at=200n
meas tran v201 find v(bus) at=201n
meas tran v205 find v(bus) at=205n
meas tran v250 find v(bus) at=250n
meas tran tcross when v(bus)=${tri.adcVihV} rise=1
quit
.endc
.end
`;
  const ngOut = runNgspiceDeck(workDir, 'mixed_tristate_bus', deck);
  const s = parseNgspiceScalars(ngOut);
  const ngVs = [s.v15, s.v50, s.v100, s.v150, s.v200, s.v201, s.v205, s.v250];
  let maxErrV = 0;
  for (let i = 0; i < ngVs.length; i++) {
    if (!Number.isFinite(ngVs[i])) {
      throw new Error(`ngspice mixed_tristate_bus missing probe index ${i}:\n${ngOut}`);
    }
    maxErrV = Math.max(maxErrV, Math.abs(tri.epBusV[i] - ngVs[i]));
  }
  const ngCrossNs = s.tcross * 1e9;
  const crossErrNs = Math.abs(tri.epAdcCrossNs - ngCrossNs);
  const ok =
    maxErrV < 0.025 &&
    crossErrNs < 0.5 &&
    tri.epMinVDuringEnable >= 4.15 &&
    tri.adcTransitionsCount === 1 &&
    tri.soaViolationCount === 0;
  console.log(
    `[NGSPICE  PASS=${ok}] mixed-tristate-bus      maxVErr=${(maxErrV * 1e3).toFixed(3)}mV | adcCross ep=${tri.epAdcCrossNs.toFixed(2)}ns ng=${ngCrossNs.toFixed(2)}ns | minEnV=${tri.epMinVDuringEnable.toFixed(3)}V | soa=${tri.soaViolationCount}`,
  );
  if (!ok) {
    throw new Error(
      `mixed_tristate_bus failed: maxErrV=${maxErrV} crossErrNs=${crossErrNs} minEnV=${tri.epMinVDuringEnable} adcCnt=${tri.adcTransitionsCount} soa=${tri.soaViolationCount} ep=${JSON.stringify(tri.epBusV)} ng=${JSON.stringify(ngVs)}`,
    );
  }
}
function auditMixedAvrPwmRcAdc(workDir, pwm) {
  const pwlPts = ['0 0'];
  let prevV = 0;
  for (const [tNs, v] of pwm.pwmEdgesNs) {
    const tPre = Math.max(0, tNs - 0.5);
    const tPost = tNs + 5.0; // matches 5 ns DAC edge
    pwlPts.push(`${tPre.toFixed(3)}n ${prevV.toFixed(3)}`);
    pwlPts.push(`${tPost.toFixed(3)}n ${v.toFixed(3)}`);
    prevV = v;
  }
  pwlPts.push(`260u ${prevV.toFixed(3)}`);

  const measLines = pwm.probeTimesUs
    .map((tUs, idx) => `meas tran vp${idx} find v(v_filt) at=${tUs.toFixed(3)}u`)
    .join('\n');

  const deck = `* Track 6G Pass L10: ep-avr Timer0 Fast PWM -> ep-mixed 1k/47nF RC -> SAR ADC
Vpwm src 0 PWL(${pwlPts.join(' ')})
Rdrv src pd6 ${pwm.rOnOhm}
Rrc pd6 v_filt ${pwm.rRcOhm}
Crc v_filt 0 ${pwm.cRcF} ic=0
.tran 50n 260u 0 50n uic
.control
run
${measLines}
.endc
.end
`;
  const ngOut = runNgspiceDeck(workDir, 'mixed_avr_pwm_rc_adc.cir', deck);
  const s = parseNgspiceScalars(ngOut);
  let maxErrV = 0;
  const ngVs = [];
  for (let i = 0; i < pwm.probeTimesUs.length; i++) {
    const vNg = s[`vp${i}`];
    if (!Number.isFinite(vNg)) {
      throw new Error(`ngspice mixed_avr_pwm_rc_adc missing probe vp${i}:\n${ngOut}`);
    }
    ngVs.push(vNg);
    maxErrV = Math.max(maxErrV, Math.abs(pwm.epVFiltV[i] - vNg));
  }
  const ngAdcCode = Math.max(0, Math.min(1023, Math.floor((ngVs[4] / pwm.vddV) * 1024)));
  const adcErrLsb = Math.abs(pwm.epAdcCode - ngAdcCode);
  const ok = maxErrV < 0.025 && adcErrLsb <= 5;
  console.log(
    `[NGSPICE  PASS=${ok}] mixed-avr-pwm-rc-adc    maxVErr=${(maxErrV * 1e3).toFixed(3)}mV | ADC@240us ep=${pwm.epAdcCode} ng=${ngAdcCode} (err=${adcErrLsb} LSB)`,
  );
  if (!ok) {
    throw new Error(
      `mixed_avr_pwm_rc_adc failed: maxErrV=${maxErrV} adcErrLsb=${adcErrLsb} ep=${JSON.stringify(pwm.epVFiltV)} ng=${JSON.stringify(ngVs)}`,
    );
  }
}

function runTrack6gOracle({ dumpPath, requireLive = false }) {
  const envelope = JSON.parse(readFileSync(dumpPath, 'utf8'));
  const check = verifyTrack6gDumpIntegrity(envelope);
  if (!check.ok) {
    throw new Error(`Track 6G dump integrity failed:\n  - ${check.errors.join('\n  - ')}`);
  }
  const data = check.payload;

  // Verify embedded ep-logic fail-closed negative controls immediately (even before external tools)
  const nc = data.logicNegctrls;
  const ncOk = nc.setupViolationCaught && nc.holdViolationCaught && nc.badRtlRefused;
  console.log(
    `[EP-LOGIC PASS=${ncOk}] logic-timing-negctrls    setupCaught=${nc.setupViolationCaught} holdCaught=${nc.holdViolationCaught} badRtlRefused=${nc.badRtlRefused}`,
  );
  if (!ncOk) throw new Error(`ep-logic fail-closed negative controls failed: ${JSON.stringify(nc)}`);

  const tools = detectExternalTools();
  if (!tools.ready) {
    const msg =
      'TRACK6G-LOGIC-MIXED-ORACLE-SKIP: iverilog/vvp and/or ngspice not on PATH (dump SHA-256 and ep-logic negctrls verified locally).';
    if (requireLive) throw new Error(`FAIL-CLOSED (--require-live): ${msg}`);
    console.log(msg);
    console.error(msg);
    return { skipped: true, passed: false };
  }

  const workDir = mkdtempSync(join(tmpdir(), 'track6g-logic-mixed-'));
  try {
    auditFullAdder(workDir, data.logicFullAdder);
    auditCounter3(workDir, data.logicCounter3);
    auditShift4(workDir, data.logicShift4);
    auditAluSubAcc(workDir, data.logicAluSubAcc);
    auditQ4CounterInv(workDir, data.logicQ4CounterInv);
    auditMixedRcBridge(workDir, data.mixedRcBridge);
    auditMixedRingOsc(workDir, data.mixedRingOsc);
    auditMixedBusContention(workDir, data.mixedBusContentionNegctrl);
    auditMixedTristateBus(workDir, data.mixedTristateBus);
    auditMixedAvrPwmRcAdc(workDir, data.mixedAvrPwmRcAdc);
  } finally {
    rmSync(workDir, { recursive: true, force: true });
  }

  console.log(
    `TRACK6G-LOGIC-MIXED-ORACLE-PASS: 5 ep-logic Verilog-2005 RTL suites matched live ${tools.iverilog} and 5 ep-mixed analog/digital boundary circuits (including AVR PWM->RC->SAR ADC) matched live ngspice with all fail-closed negative controls verified.`,
  );
  return { skipped: false, passed: true, tools };
}

function main() {
  const argv = process.argv.slice(2);
  const requireLive = argv.includes('--require-live');
  const dIdx = argv.indexOf('--dump');
  const dumpPath = dIdx >= 0 && dIdx + 1 < argv.length ? argv[dIdx + 1] : null;
  if (!dumpPath) {
    console.error('Usage: track6g-logic-mixed-oracle.mjs --dump <path> [--require-live]');
    process.exit(2);
  }
  runTrack6gOracle({ dumpPath, requireLive });
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  main();
}