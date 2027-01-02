#!/usr/bin/env node
/**
 * Stage 1A — STRICT BLIND BUILDER & CRYPTOGRAPHIC PREDICTION LOCKER
 *
 * Reads ONLY physical design specifications (no measured outputs!), builds real
 * SHA-256-sealed `.eplab` project containers for all 6 domains using the
 * unmodified `apps/electrophysics-3d/src/state/project.js` serializer, runs the
 * unmodified v1.1.0 `ep-kernel-cli` binary, writes `blind_prediction.json`, and
 * locks all 6 prediction digests in `BLIND_PREDICTION_LOCK.sha256`.
 */
import crypto from 'node:crypto';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  buildEplabProject,
  validateEplabProject,
} from '../../apps/electrophysics-3d/src/state/project.js';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO = path.resolve(__dirname, '../..');
const BASE = path.join(REPO, 'benchmarks', 'blind_replication');
const CLI_EXE = path.join(REPO, 'target', 'debug', process.platform === 'win32' ? 'ep-kernel-cli.exe' : 'ep-kernel-cli');
const REF_MANIFEST = JSON.parse(fs.readFileSync(path.join(REPO, 'data/reference-library/MANIFEST.json'), 'utf8'));
const REF_LOCKED_AT = REF_MANIFEST.generatedAt;
const FIXED_TIMESTAMP = '2027-01-02T06:30:00.000Z';

if (!fs.existsSync(CLI_EXE)) {
  throw new Error(`Missing ep-kernel-cli binary at ${CLI_EXE}. Build it with: cargo build -p ep-kernel --bin ep-kernel-cli --locked`);
}

function sha256(buf) {
  return crypto.createHash('sha256').update(buf).digest('hex');
}

function invokeKernel(requestId, workspaceId, payload) {
  const req = JSON.stringify({
    version: 'ep-kernel/live/1',
    requestId,
    workspaceId,
    payload,
  });
  const out = execFileSync(CLI_EXE, ['--backend', 'native-cli'], {
    input: req,
    encoding: 'utf8',
    maxBuffer: 32 * 1024 * 1024,
  });
  return JSON.parse(out.trim());
}

function invokeBatch(requests) {
  const ndjson = requests.map((r) => JSON.stringify(r)).join('\n') + '\n';
  const out = execFileSync(CLI_EXE, ['--ndjson', '--backend', 'native-cli'], {
    input: ndjson,
    encoding: 'utf8',
    maxBuffer: 64 * 1024 * 1024,
  });
  return out
    .trim()
    .split('\n')
    .filter(Boolean)
    .map((line) => JSON.parse(line));
}

function encodeIntelHex(words) {
  // Emit little-endian AVR 16-bit program words starting at byte address 0x0000
  const bytes = [];
  for (const w of words) {
    bytes.push(w & 0xff, (w >> 8) & 0xff);
  }
  const lines = [];
  for (let addr = 0; addr < bytes.length; addr += 16) {
    const chunk = bytes.slice(addr, addr + 16);
    const rec = [chunk.length, (addr >> 8) & 0xff, addr & 0xff, 0x00, ...chunk];
    const csum = (0x100 - (rec.reduce((a, b) => a + b, 0) & 0xff)) & 0xff;
    lines.push(':' + [...rec, csum].map((b) => b.toString(16).toUpperCase().padStart(2, '0')).join(''));
  }
  lines.push(':00000001FF');
  return lines.join('\n') + '\n';
}

function encodeRv32Bne(rs1, rs2, byteOffset) {
  const imm = byteOffset & 0x1fff;
  const b12 = (imm >> 12) & 1;
  const b10_5 = (imm >> 5) & 0x3f;
  const b4_1 = (imm >> 1) & 0xf;
  const b11 = (imm >> 11) & 1;
  return (((b12 << 31) | (b10_5 << 25) | (rs2 << 20) | (rs1 << 15) | (0b001 << 12) | (b4_1 << 8) | (b11 << 7) | 0x63) >>> 0);
}

function baseSnapshot(workspace, overrides = {}) {
  return {
    components: [],
    wires: [],
    probes: [],
    quantum: {
      pulses: { amplitude: 0.5, sigmaNs: 20, beta: -0.2 },
      modality: 'fridge',
    },
    logic: null,
    board: null,
    experiments: [],
    session: {
      workspace,
      vddSlider: 1.8,
      drivePowerMW: 0.0,
      bay1Mode: 'fridge',
      npuAttached: false,
      peelDepth: 0,
      sandboxOpen: false,
      activeBay: workspace === 'quantum' ? 1 : workspace === 'silicon' ? 2 : workspace === 'soc' ? 3 : 4,
    },
    ...overrides,
  };
}

async function sealDomainEplab(domainDir, name, snapshot) {
  const { project, payloadSHA256, bytes } = await buildEplabProject(snapshot, {
    name,
    nowIso: FIXED_TIMESTAMP,
    createdAtIso: FIXED_TIMESTAMP,
    referenceLibraryLockedAt: REF_LOCKED_AT,
    autoSave: false,
  });
  // Fail-closed round-trip verification via unmodified app validator
  await validateEplabProject(JSON.parse(bytes), { referenceLibraryLockedAt: REF_LOCKED_AT });
  const outPath = path.join(domainDir, 'design.eplab');
  fs.writeFileSync(outPath, JSON.stringify(project, null, 2) + '\n', 'utf8');
  return { outPath, payloadSHA256, fileSHA256: sha256(fs.readFileSync(outPath)) };
}

function linspace(start, stop, count) {
  const arr = [];
  for (let i = 0; i < count; i++) {
    arr.push(Number((start + ((stop - start) * i) / (count - 1)).toFixed(6)));
  }
  return arr;
}

// ---------------------------------------------------------------------------
// Domain 1 — Silicon CAD (strictly out-of-geometry & out-of-die specs)
// ---------------------------------------------------------------------------
async function runDomain1() {
  const dir = path.join(BASE, '01_silicon_cad');
  const vgN = linspace(0.0, 1.8, 37);
  const vgP = linspace(-1.8, 0.0, 37);
  const designSpec = {
    schemaVersion: 'ep-blind-design-spec/1',
    domain: '01_silicon_cad',
    title: 'Untouched Out-of-Geometry SKY130A & IHP SG13G2 MOSFETs + CMOS Inverter',
    builtFromScratch: true,
    note: 'Strictly physical W/L/T/bias sweep grids extracted from MDM headers ONLY; zero measured Id values read.',
    sweeps: [
      { id: 'sky130_nfet_w0p65_l0p25', foundry: 'SkyWater SKY130', ipcDevice: 'sky130a_nfet', polarity: 'nmos', wUm: 0.65, lUm: 0.25, tempC: 27.0, vbsV: 0.0, vdsList: [0.1, 1.8], vgsList: vgN },
      { id: 'sky130_nfet_w1p00_l0p50', foundry: 'SkyWater SKY130', ipcDevice: 'sky130a_nfet', polarity: 'nmos', wUm: 1.00, lUm: 0.50, tempC: 27.0, vbsV: 0.0, vdsList: [0.1, 1.8], vgsList: vgN },
      { id: 'sky130_pfet_w1p00_l0p50', foundry: 'SkyWater SKY130', ipcDevice: 'sky130a_pfet', polarity: 'pmos', wUm: 1.00, lUm: 0.50, tempC: 27.0, vbsV: 0.0, vdsList: [-0.1, -1.8], vgsList: vgP },
      { id: 'ihp_nmos_w5u0_l0u13_vbmin', foundry: 'IHP SG13G2', ipcDevice: 'ihp_sg13g2_nmos', polarity: 'nmos', wUm: 5.0, lUm: 0.13, tempC: 27.0, vbsV: -1.2, vdsList: [0.05, 0.5, 1.0, 1.35], vgsList: [0.574, 0.768, 0.962, 1.156, 1.35] },
      { id: 'ihp_nmos_w10u0_l1u2_300k', foundry: 'IHP SG13G2', ipcDevice: 'ihp_sg13g2_nmos', polarity: 'nmos', wUm: 10.0, lUm: 1.2, tempC: 27.0, vbsV: 0.0, vdsList: [0.05, 0.6, 1.2], vgsList: linspace(0.0, 1.35, 28) },
      { id: 'ihp_nmos_w10u0_l10u0_233k', foundry: 'IHP SG13G2', ipcDevice: 'ihp_sg13g2_nmos', polarity: 'nmos', wUm: 10.0, lUm: 10.0, tempC: -40.0, vbsV: 0.0, vdsList: [0.05, 0.6, 1.2], vgsList: linspace(0.0, 1.35, 28) },
      { id: 'ihp_nmos_w10u0_l10u0_300k', foundry: 'IHP SG13G2', ipcDevice: 'ihp_sg13g2_nmos', polarity: 'nmos', wUm: 10.0, lUm: 10.0, tempC: 27.0, vbsV: 0.0, vdsList: [0.05, 0.6, 1.2], vgsList: linspace(0.0, 1.35, 28) },
      { id: 'ihp_nmos_w10u0_l10u0_398k', foundry: 'IHP SG13G2', ipcDevice: 'ihp_sg13g2_nmos', polarity: 'nmos', wUm: 10.0, lUm: 10.0, tempC: 125.0, vbsV: 0.0, vdsList: [0.05, 0.6, 1.2], vgsList: linspace(0.0, 1.35, 28) },
    ],
    inverterCell: { cellKind: 'sky130_inv1', wNNm: 420, wPNm: 840, lNm: 150 },
  };
  fs.writeFileSync(path.join(dir, 'design_spec.json'), JSON.stringify(designSpec, null, 2) + '\n', 'utf8');

  const eplab = await sealDomainEplab(
    dir,
    'blind-d1-sky130-ihp-mosfet',
    baseSnapshot('silicon', {
      components: [
        { id: 'm1', kind: 'nmos', nodes: ['d', 'g', 's', 'b'], position: [-1.5, 0, 0], params: { wUm: 0.65, lUm: 0.25 } },
        { id: 'm2', kind: 'pmos', nodes: ['d', 'g', 's', 'b'], position: [1.5, 0, 0], params: { wUm: 1.0, lUm: 0.50 } },
      ],
      studioConfigs: { tapeout: { cellKind: 'sky130_inv1', wNNm: 420, wPNm: 840, lNm: 150 } },
    }),
  );

  // Batch all unmodified CircuitCornerEval calls through native ep-kernel-cli
  const requests = [];
  const reqMeta = [];
  for (const sw of designSpec.sweeps) {
    if (sw.foundry === 'IHP SG13G2') {
      // Probe unmodified IPC honesty: does v1.1.0 support IHP SG13G2 via CircuitCornerEval?
      requests.push({
        version: 'ep-kernel/live/1',
        requestId: `d1-${sw.id}-probe`,
        workspaceId: 'silicon',
        payload: {
          kind: 'circuitCornerEval',
          device: sw.ipcDevice,
          corner: 'TT',
          tempC: sw.tempC,
          vgsV: 1.2,
          vdsV: 1.2,
          wUm: sw.wUm,
          lUm: sw.lUm,
        },
      });
      reqMeta.push({ kind: 'ihp_probe', sweepId: sw.id });
      continue;
    }
    for (const vds of sw.vdsList) {
      for (const vgs of sw.vgsList) {
        requests.push({
          version: 'ep-kernel/live/1',
          requestId: `d1-${sw.id}-${vds}-${vgs}`,
          workspaceId: 'silicon',
          payload: {
            kind: 'circuitCornerEval',
            device: sw.ipcDevice,
            corner: 'TT',
            tempC: sw.tempC,
            vgsV: vgs,
            vdsV: vds,
            wUm: sw.wUm,
            lUm: sw.lUm,
          },
        });
        reqMeta.push({ kind: 'corner', sweepId: sw.id, vds, vgs, wUm: sw.wUm, lUm: sw.lUm });
      }
    }
  }
  const responses = invokeBatch(requests);
  const sweepPredictions = {};
  const ihpSupportProbe = {};
  for (let i = 0; i < responses.length; i++) {
    const m = reqMeta[i];
    const r = responses[i];
    if (m.kind === 'ihp_probe') {
      ihpSupportProbe[m.sweepId] = { admitted: r.admitted, reason: r.reason || null };
      continue;
    }
    if (!sweepPredictions[m.sweepId]) sweepPredictions[m.sweepId] = [];
    sweepPredictions[m.sweepId].push({
      vdsV: m.vds,
      vgsV: m.vgs,
      admitted: r.admitted,
      idA: r.admitted ? (r.data?.idA ?? r.data?.id_a ?? r.data?.drainCurrentA ?? null) : null,
      vthV: r.admitted ? (r.data?.vthV ?? r.data?.vth_v ?? null) : null,
      gmS: r.admitted ? (r.data?.gmS ?? r.data?.gm_s ?? null) : null,
      reason: r.reason || null,
      sampleKeys: i === 0 ? Object.keys(r.data || {}) : undefined,
      rawSample: i === 0 ? r.data : undefined,
    });
  }

  // Also run unmodified SiliconTapeout for sky130_inv1
  const invRes = invokeKernel('d1-inv1-tapeout', 'silicon', {
    kind: 'siliconTapeout',
    cellKind: 'sky130_inv1',
    wNNm: 420,
    wPNm: 840,
    lNm: 150,
  });

  // Also run unmodified spiceAnalyze dcSweep with SKY130 BSIM4 LEVEL=54 model (bsim4_sky130a_nfet)
  const spiceNetlist = [
    '* Blind SKY130 nfet_01v8 W=0.65u L=0.25u Vds=1.8V',
    '.MODEL SKY130_FD_PR__NFET_01V8 NMOS LEVEL=54',
    'Vds vdd 0 1.8',
    'Rsense vdd d 1.0',
    'Vgs g 0 0.0',
    'M1 d g 0 0 SKY130_FD_PR__NFET_01V8 W=0.65u L=0.25u',
    '.END',
  ].join('\n');
  const spiceRes = invokeKernel('d1-spice-nmos', 'silicon', {
    kind: 'spiceAnalyze',
    mode: 'dcSweep',
    spiceSource: spiceNetlist,
    sweepSource: 'Vgs',
    probeNode: 'd',
    startV: 0.0,
    stopV: 1.8,
    points: 37,
  });

  const pred = {
    schemaVersion: 'ep-blind-prediction/1',
    domain: '01_silicon_cad',
    kernelVersion: '1.1.0',
    lockedAt: FIXED_TIMESTAMP,
    eplabSha256: eplab.fileSHA256,
    eplabPayloadSha256: eplab.payloadSHA256,
    cornerModelPredictions: sweepPredictions,
    ihpIpcSupportProbe: ihpSupportProbe,
    spiceLevel54Probe: { admitted: spiceRes.admitted, reason: spiceRes.reason || null, sweep: spiceRes.data?.sweep || null },
    inverterTapeout: {
      admitted: invRes.admitted,
      drc: invRes.data?.drc || null,
      lvs: invRes.data?.lvs || null,
      rcx: invRes.data?.rcx || null,
      gdsiiByteLen: invRes.data?.gdsiiByteLen ?? invRes.data?.gdsiiBytes ?? null,
      keys: Object.keys(invRes.data || {}),
    },
  };
  fs.writeFileSync(path.join(dir, 'blind_prediction.json'), JSON.stringify(pred, null, 2) + '\n', 'utf8');
  return '01_silicon_cad';
}

// ---------------------------------------------------------------------------
// Domain 2 — Board Lab (1N4148 Diode + RC Filter + FR-4 50-ohm Microstrip)
// ---------------------------------------------------------------------------
async function runDomain2() {
  const dir = path.join(BASE, '02_board_lab');
  const designSpec = {
    schemaVersion: 'ep-blind-design-spec/1',
    domain: '02_board_lab',
    title: 'Discrete 1N4148 Diode I-V + 1k/100nF RC Filter + FR-4 50-ohm Microstrip',
    builtFromScratch: true,
    diode1N4148: {
      part: '1N4148',
      seriesResistorOhm: 1.0,
      sweepCurrentsMa: [0.1, 1.0, 10.0, 100.0],
      tempC: 25.0,
      modelSource: 'ep-circuit shipped DiodeParams::signal_1n4148() (IS=2.52e-9, N=1.752, RS=0.568)',
    },
    genericSiDiode: {
      modelSource: 'ep-circuit default SPICE3 DiodeParams (IS=1e-14, N=1.0, RS=0.5)',
      sweepV: { start: 0.0, stop: 1.0, points: 101 },
    },
    rcLowPass: { rOhm: 1000.0, cF: 100e-9, fStartHz: 10.0, fStopHz: 100000.0, points: 41 },
    fr4Microstrip: {
      kind: 'microstrip',
      traceWidthMm: 3.0,
      copperThicknessMm: 0.035,
      substrateHeightMm: 1.6,
      substrateEr: 4.5,
      tanDelta: 0.02,
      lengthMm: 100.0,
      freqsGhz: [1.0, 2.0, 5.0],
    },
    touchstoneAuditFile: 'raw/skrf_wr2p2_line.s2p',
  };
  fs.writeFileSync(path.join(dir, 'design_spec.json'), JSON.stringify(designSpec, null, 2) + '\n', 'utf8');

  const eplab = await sealDomainEplab(
    dir,
    'blind-d2-diode-rc-microstrip',
    baseSnapshot('board', {
      board: {
        viewMode: 'pcb',
        supplyV: 5.0,
        components: [
          { id: 'R1', kind: 'resistor', label: '1k', value: 1000 },
          { id: 'D1', kind: 'diode', label: '1N4148', value: 0.7 },
          { id: 'C1', kind: 'capacitor', label: '100nF', value: 1e-7 },
        ],
        jumpers: [],
        selectedProbeNet: 'out',
      },
    }),
  );

  // 1. 1N4148 diode sweep using shipped DiodeParams::signal_1n4148()
  const d14148Spice = [
    '* Blind 1N4148 DC I-V with 1 Ohm shunt sense resistor',
    '.MODEL D1N4148 D(IS=2.52E-9 N=1.752 RS=0.568)',
    'V1 in 0 0.0',
    'D1 in sense D1N4148',
    'R1 sense 0 1.0',
    '.END',
  ].join('\n');
  const d14148Res = invokeKernel('d2-1n4148-dc', 'circuit', {
    kind: 'spiceAnalyze',
    mode: 'dcSweep',
    spiceSource: d14148Spice,
    sweepSource: 'V1',
    probeNode: 'sense',
    startV: 0.0,
    stopV: 1.2,
    points: 241,
  });

  // 2. Generic default SPICE3 diode (to evaluate blindly against IHP real wafer PN diode at 300 K)
  const dGenSpice = [
    '* Blind default SPICE3 Si PN diode with 1 Ohm shunt sense resistor',
    '.MODEL DGEN D(IS=1E-14 N=1.0 RS=0.5)',
    'V1 in 0 0.0',
    'D1 in sense DGEN',
    'R1 sense 0 1.0',
    '.END',
  ].join('\n');
  const dGenRes = invokeKernel('d2-dgen-dc', 'circuit', {
    kind: 'spiceAnalyze',
    mode: 'dcSweep',
    spiceSource: dGenSpice,
    sweepSource: 'V1',
    probeNode: 'sense',
    startV: 0.0,
    stopV: 1.0,
    points: 101,
  });

  // 3. RC low-pass AC Bode
  const rcSpice = [
    '* Blind 1k + 100nF RC low-pass',
    'V1 in 0 AC 1.0',
    'R1 in out 1000',
    'C1 out 0 100n',
    '.END',
  ].join('\n');
  const rcRes = invokeKernel('d2-rc-ac', 'circuit', {
    kind: 'spiceAnalyze',
    mode: 'acBode',
    spiceSource: rcSpice,
    sweepSource: 'V1',
    probeNode: 'out',
    fStartHz: 10.0,
    fStopHz: 100000.0,
    points: 41,
  });

  // 4. FR-4 50-ohm Microstrip 2D EM FVM solve
  const emResults = designSpec.fr4Microstrip.freqsGhz.map((fGhz) => {
    const r = invokeKernel(`d2-em-${fGhz}`, 'board', {
      kind: 'emFieldSolve',
      mode: 'tline_2d',
      tline: {
        kind: 'microstrip',
        traceWidthMm: 3.0,
        copperThicknessMm: 0.035,
        substrateHeightMm: 1.6,
        substrateEr: 4.5,
        tanDelta: 0.02,
        lengthMm: 100.0,
        freqGhz: fGhz,
        gridNx: 81,
        gridNy: 55,
      },
    });
    return { freqGhz: fGhz, admitted: r.admitted, data: r.data, reason: r.reason || null };
  });

  const pred = {
    schemaVersion: 'ep-blind-prediction/1',
    domain: '02_board_lab',
    kernelVersion: '1.1.0',
    lockedAt: FIXED_TIMESTAMP,
    eplabSha256: eplab.fileSHA256,
    eplabPayloadSha256: eplab.payloadSHA256,
    diode1N4148: { admitted: d14148Res.admitted, solver: d14148Res.solver, data: d14148Res.data, reason: d14148Res.reason || null },
    diodeGenericSi: { admitted: dGenRes.admitted, solver: dGenRes.solver, data: dGenRes.data, reason: dGenRes.reason || null },
    rcLowPassAc: { admitted: rcRes.admitted, solver: rcRes.solver, data: rcRes.data, reason: rcRes.reason || null },
    fr4MicrostripEm: emResults,
  };
  fs.writeFileSync(path.join(dir, 'blind_prediction.json'), JSON.stringify(pred, null, 2) + '\n', 'utf8');
  return '02_board_lab';
}

// ---------------------------------------------------------------------------
// Domain 3 — Logic & ICs (31-stage inverter chain + TT07 reset bug model)
// ---------------------------------------------------------------------------
async function runDomain3() {
  const dir = path.join(BASE, '03_logic_ics');
  const invStages = [];
  for (let i = 0; i < 31; i++) {
    const out = i === 30 ? 'y' : `n${i + 1}`;
    const inp = i === 0 ? 'a' : `n${i}`;
    invStages.push(`  assign ${out} = ~${inp};`);
  }
  const invChainVerilog = [
    'module ro_chain31(input a, output y);',
    ...Array.from({ length: 30 }, (_, i) => `  wire n${i + 1};`),
    ...invStages,
    'endmodule',
  ].join('\n');

  const tt07ResetBugVerilog = [
    'module tt07_puf_reset_bug(input clk, input rst_n, input en, output q);',
    '  wire gated_d;',
    '  assign gated_d = en & ~rst_n;',
    '  assign q = gated_d;',
    'endmodule',
  ].join('\n');

  const crcCombinational = [
    'module parity_alu(input a, input b, input c, input d, output y_xor, output y_maj);',
    '  wire t1, t2;',
    '  assign t1 = a ^ b;',
    '  assign t2 = c ^ d;',
    '  assign y_xor = t1 ^ t2;',
    '  assign y_maj = (a & b) | (b & c) | (a & c);',
    'endmodule',
  ].join('\n');

  const designSpec = {
    schemaVersion: 'ep-blind-design-spec/1',
    domain: '03_logic_ics',
    title: 'SKY130 31-Stage Inverter Chain, Parity/Majority ALU & TT07 Reset-Bug Logic Model',
    builtFromScratch: true,
    verilogModules: {
      invChain31: invChainVerilog,
      tt07ResetBug: tt07ResetBugVerilog,
      parityAlu: crcCombinational,
    },
    clockPeriodPs: 2000,
    gateDelayPs: 40,
  };
  fs.writeFileSync(path.join(dir, 'design_spec.json'), JSON.stringify(designSpec, null, 2) + '\n', 'utf8');

  const eplab = await sealDomainEplab(
    dir,
    'blind-d3-sky130-ro31-alu',
    baseSnapshot('logic', {
      logic: {
        family: 'binary',
        customRadix: null,
        gates: [
          { id: 'G1', kind: 'xor', x: -1, y: 0 },
          { id: 'G2', kind: 'xor', x: 0, y: 0 },
          { id: 'G3', kind: 'xor', x: 1, y: 0 },
        ],
        wires: [],
        inputs: { a: 1, b: 0, c: 1, d: 1 },
        customIcs: [],
        instantiatedIcs: [],
        selectedIcId: null,
        alu: null,
      },
    }),
  );

  const staChain = invokeKernel('d3-ro31-sta', 'logic', {
    kind: 'logicTimingHdl',
    verilogSource: invChainVerilog,
    clockPeriodPs: 2000,
    gateDelayPs: 40,
    tHoldPs: 5,
    maxTicks: 400,
  });
  const gdsChain = invokeKernel('d3-ro31-gds', 'silicon', {
    kind: 'rtlToGds',
    verilogSource: invChainVerilog,
    clockPeriodPs: 2000,
    wNNm: 420,
    wPNm: 840,
    lNm: 150,
  });
  const gdsAlu = invokeKernel('d3-alu-gds', 'silicon', {
    kind: 'rtlToGds',
    verilogSource: crcCombinational,
    clockPeriodPs: 2000,
    wNNm: 420,
    wPNm: 840,
    lNm: 150,
  });
  const inv3Tap = invokeKernel('d3-sky130-inv3', 'silicon', {
    kind: 'siliconTapeout',
    cellKind: 'sky130_inv3_chain',
    wNNm: 420,
    wPNm: 840,
    lNm: 150,
  });
  const tt07Sim = invokeKernel('d3-tt07-rst', 'logic', {
    kind: 'logicTimingHdl',
    verilogSource: tt07ResetBugVerilog,
    clockPeriodPs: 2000,
    gateDelayPs: 40,
    tHoldPs: 5,
    maxTicks: 200,
  });

  const pred = {
    schemaVersion: 'ep-blind-prediction/1',
    domain: '03_logic_ics',
    kernelVersion: '1.1.0',
    lockedAt: FIXED_TIMESTAMP,
    eplabSha256: eplab.fileSHA256,
    eplabPayloadSha256: eplab.payloadSHA256,
    ro31LogicTiming: { admitted: staChain.admitted, reason: staChain.reason || null, data: staChain.data },
    ro31RtlToGds: { admitted: gdsChain.admitted, reason: gdsChain.reason || null, data: gdsChain.data ? { drc: gdsChain.data.drc, lvs: gdsChain.data.lvs, rcx: gdsChain.data.rcx, sta: gdsChain.data.sta, gateCount: gdsChain.data.gateCount, gdsiiByteLen: gdsChain.data.gdsiiByteLen } : null },
    parityAluRtlToGds: { admitted: gdsAlu.admitted, reason: gdsAlu.reason || null, data: gdsAlu.data ? { drc: gdsAlu.data.drc, lvs: gdsAlu.data.lvs, rcx: gdsAlu.data.rcx, sta: gdsAlu.data.sta, gateCount: gdsAlu.data.gateCount, gdsiiByteLen: gdsAlu.data.gdsiiByteLen } : null },
    sky130Inv3Tapeout: { admitted: inv3Tap.admitted, reason: inv3Tap.reason || null, data: inv3Tap.data ? { drc: inv3Tap.data.drc, lvs: inv3Tap.data.lvs, rcx: inv3Tap.data.rcx, sta: inv3Tap.data.sta, keys: Object.keys(inv3Tap.data) } : null },
    tt07ResetBugSim: { admitted: tt07Sim.admitted, reason: tt07Sim.reason || null, data: tt07Sim.data },
  };
  fs.writeFileSync(path.join(dir, 'blind_prediction.json'), JSON.stringify(pred, null, 2) + '\n', 'utf8');
  return '03_logic_ics';
}

// ---------------------------------------------------------------------------
// Domain 4 — SoC Architect (Bare-Metal ATmega328P + Bare-Metal RV32IM)
// ---------------------------------------------------------------------------
async function runDomain4() {
  const dir = path.join(BASE, '04_soc_architect');
  // Bare-metal ATmega328P program: sum = sum_{i=1..5} (3 * i) = 45 (0x2D)
  // Uses LDI, MUL, ADD, DEC, BRNE, ST X, OUT PORTB, LD X, CPSE, LDI (skipped), BREAK
  const avrWords = [
    0xE005, // 0x00: LDI R16, 5
    0xE013, // 0x01: LDI R17, 3
    0xE020, // 0x02: LDI R18, 0
    0xE0A0, // 0x03: LDI R26 (XL), 0x00
    0xE0B1, // 0x04: LDI R27 (XH), 0x01
    0x9F01, // 0x05: MUL R16, R17
    0x0D20, // 0x06: ADD R18, R0
    0x950A, // 0x07: DEC R16
    0xF7E1, // 0x08: BRNE -4 (to 0x05)
    0x932C, // 0x09: ST X, R18 (SRAM[0x0100] = 0x2D)
    0xBB25, // 0x0A: OUT 0x05 (PORTB), R18
    0x913C, // 0x0B: LD R19, X
    0x1323, // 0x0C: CPSE R18, R19
    0xEF4F, // 0x0D: LDI R20, 0xFF (skipped if equal)
    0x9598, // 0x0E: BREAK
  ];
  const avrHex = encodeIntelHex(avrWords);

  // Bare-metal RV32IM program: acc = sum_{i=1..6} i*(i+3) = 154 (0x9A)
  const rv32Words = [
    0x00600293, // 0x00: addi x5, x0, 6
    0x00000313, // 0x04: addi x6, x0, 0
    0x00328393, // 0x08: addi x7, x5, 3
    0x02728433, // 0x0c: mul  x8, x5, x7
    0x00830333, // 0x10: add  x6, x6, x8
    0xfff28293, // 0x14: addi x5, x5, -1
    encodeRv32Bne(5, 0, -16), // 0x18: bne x5, x0, 0x08
    0x00030533, // 0x1c: add  x10, x6, x0
    0x00100073, // 0x20: ebreak
  ];

  const designSpec = {
    schemaVersion: 'ep-blind-design-spec/1',
    domain: '04_soc_architect',
    title: 'Bare-Metal ATmega328P MUL/SRAM/PORTB Firmware & RV32IM MAC Kernel',
    builtFromScratch: true,
    atmega328p: {
      mcu: 'ATmega328P',
      fCpuHz: 16_000_000,
      vCcV: 5.0,
      programWordsHex: avrWords.map((w) => '0x' + w.toString(16).padStart(4, '0')),
      intelHex: avrHex,
      algorithm: 'acc = sum_{i=1..5}(3*i); store SRAM[0x0100], OUT PORTB, verify LD+CPSE',
    },
    rv32im: {
      isa: 'RV32IM',
      programWordsHex: rv32Words.map((w) => '0x' + w.toString(16).padStart(8, '0')),
      algorithm: 'acc = sum_{i=1..6}(i*(i+3)) -> x10; EBREAK',
      gemmTile: { m: 4, n: 4, k: 4 },
      nominalTileTempC: 65.0,
    },
  };
  fs.writeFileSync(path.join(dir, 'design_spec.json'), JSON.stringify(designSpec, null, 2) + '\n', 'utf8');

  const eplab = await sealDomainEplab(
    dir,
    'blind-d4-avr-rv32im-baremetal',
    baseSnapshot('soc', {
      studioConfigs: {
        chip: { isa: 'RV32IM', programWords: rv32Words, avrHex },
      },
    }),
  );

  const avrRes = invokeKernel('d4-avr-mac', 'board', {
    kind: 'avrRun',
    intelHex: avrHex,
    maxCycles: 200,
    vCcV: 5.0,
  });
  const rvRes = invokeKernel('d4-rv32-mac', 'soc', {
    kind: 'chipStep',
    programWords: rv32Words,
    maxCycles: 200,
    m: 4,
    n: 4,
    k: 4,
    tileTempsC: [65.0],
  });

  const pred = {
    schemaVersion: 'ep-blind-prediction/1',
    domain: '04_soc_architect',
    kernelVersion: '1.1.0',
    lockedAt: FIXED_TIMESTAMP,
    eplabSha256: eplab.fileSHA256,
    eplabPayloadSha256: eplab.payloadSHA256,
    atmega328p: { admitted: avrRes.admitted, solver: avrRes.solver, reason: avrRes.reason || null, data: avrRes.data },
    rv32im: { admitted: rvRes.admitted, solver: rvRes.solver, reason: rvRes.reason || null, data: rvRes.data },
  };
  fs.writeFileSync(path.join(dir, 'blind_prediction.json'), JSON.stringify(pred, null, 2) + '\n', 'utf8');
  return '04_soc_architect';
}

// ---------------------------------------------------------------------------
// Domain 5 — Quantum Lab (Sycamore 2019 & ETH Zurich d=3 Surface Code 2022)
// ---------------------------------------------------------------------------
async function runDomain5() {
  const dir = path.join(BASE, '05_quantum_lab');
  const bellQasm = [
    'OPENQASM 2.0;',
    'qreg q[2];',
    'creg c[2];',
    'h q[0];',
    'cx q[0], q[1];',
    'measure q[0] -> c[0];',
    'measure q[1] -> c[1];',
  ].join('\n');

  const designSpec = {
    schemaVersion: 'ep-blind-design-spec/1',
    domain: '05_quantum_lab',
    title: '2-Qubit Superconducting Transmon Bell + GRAPE X(pi/2) + d=3 Rotated Surface Code + Bluefors XLD400 Cryo Budget',
    builtFromScratch: true,
    bellQasm,
    readoutFidelity: 0.962, // Arute et al., Nature 574 (2019): 1 - 0.038 simultaneous readout error
    qec: { code: 'rotated_surface', distance: 3, pPhysical: 0.015, trials: 1000, seed: 42, decoder: 'mwpm' },
    grapeControl: { preset: 'transmon_xpi2_grape', uMax: 0.25 },
    cryoStack: {
      driveLine: {
        qubit_freq_hz: 5.5e9,
        room_temp_k: 300.0,
        input_power_dbm: -10.0,
        active_lines: 53,
        stages: [
          { name: '50K', temp_k: 50.0, attenuation_db: 0.0, cooling_capacity_w: 40.0 },
          { name: '4K', temp_k: 4.0, attenuation_db: 20.0, cooling_capacity_w: 1.5 },
          { name: 'Still_0.8K', temp_k: 0.8, attenuation_db: 0.0, cooling_capacity_w: 0.1 },
          { name: 'CP_0.1K', temp_k: 0.1, attenuation_db: 10.0, cooling_capacity_w: 0.1 },
          { name: 'MXC_15mK', temp_k: 0.015, attenuation_db: 20.0, cooling_capacity_w: 0.012 },
        ],
      },
      iqImbalance: { gain_mismatch: 0.02, phase_skew_rad: 0.026, dc_offset_i: 0.005, dc_offset_q: 0.005 },
    },
  };
  fs.writeFileSync(path.join(dir, 'design_spec.json'), JSON.stringify(designSpec, null, 2) + '\n', 'utf8');

  const eplab = await sealDomainEplab(
    dir,
    'blind-d5-transmon-sycamore-krinner',
    baseSnapshot('quantum', {
      quantum: {
        pulses: { amplitude: 0.5, sigmaNs: 12.5, beta: -0.2 },
        modality: 'fridge',
      },
      studioConfigs: { quantum: { qasm: bellQasm, readoutFidelity: 0.962 } },
    }),
  );

  const qasmRes = invokeKernel('d5-bell-qasm', 'quantum', {
    kind: 'quantumQasm',
    qasm: bellQasm,
    seed: 42,
    readoutFidelity: 0.962,
  });
  const grapeRes = invokeKernel('d5-grape-xpi2', 'quantum', {
    kind: 'quantumOptimalControl',
    preset: 'transmon_xpi2_grape',
    uMax: 0.25,
  });
  const qecRes = invokeKernel('d5-surface-d3', 'quantum', {
    kind: 'quantumQec',
    code: 'rotated_surface',
    p: 0.015,
    trials: 1000,
    seed: 42,
    distance: 3,
    nQubits: 17,
    decoder: 'mwpm',
  });
  const cryoRes = invokeKernel('d5-cryo-stack', 'quantum', {
    kind: 'quantumCryoStack',
    driveLine: designSpec.cryoStack.driveLine,
    iqImbalance: designSpec.cryoStack.iqImbalance,
  });

  const pred = {
    schemaVersion: 'ep-blind-prediction/1',
    domain: '05_quantum_lab',
    kernelVersion: '1.1.0',
    lockedAt: FIXED_TIMESTAMP,
    eplabSha256: eplab.fileSHA256,
    eplabPayloadSha256: eplab.payloadSHA256,
    bellQasm: { admitted: qasmRes.admitted, solver: qasmRes.solver, reason: qasmRes.reason || null, data: qasmRes.data },
    grapeXpi2: { admitted: grapeRes.admitted, solver: grapeRes.solver, reason: grapeRes.reason || null, data: grapeRes.data ? { gateFidelity: grapeRes.data.gateFidelity, infidelity: grapeRes.data.infidelity, leakageMax: grapeRes.data.leakageMax, durationNs: grapeRes.data.durationNs, keys: Object.keys(grapeRes.data) } : null },
    rotatedSurfaceD3: { admitted: qecRes.admitted, solver: qecRes.solver, reason: qecRes.reason || null, data: qecRes.data },
    cryoStack: { admitted: cryoRes.admitted, solver: cryoRes.solver, reason: cryoRes.reason || null, data: cryoRes.data },
  };
  fs.writeFileSync(path.join(dir, 'blind_prediction.json'), JSON.stringify(pred, null, 2) + '\n', 'utf8');
  return '05_quantum_lab';
}

// ---------------------------------------------------------------------------
// Domain 6 — Multiphysics (IPC-2152 1 oz Copper Trace Joule Self-Heating)
// ---------------------------------------------------------------------------
async function runDomain6() {
  const dir = path.join(BASE, '06_multiphysics');
  // IPC-2152 baseline geometries: 1 oz (35 um) external copper on 1.6 mm FR-4, still air, no plane
  const widthsMil = [10, 20, 30, 50, 100];
  const currents10C = [1.0, 1.7, 2.3, 3.5, 5.5];
  const currents20C = [1.4, 2.4, 3.2, 4.8, 7.8];
  const segments = [];
  const segCurrents = {};
  for (let i = 0; i < widthsMil.length; i++) {
    const wMm = Number((widthsMil[i] * 0.0254).toFixed(4));
    const y10 = 10 + i * 10;
    const id10 = `ext10_${widthsMil[i]}mil`;
    segments.push({ id: id10, net: `N_${id10}`, layer: 'FCu', x1_mm: 5.0, y1_mm: y10, x2_mm: 105.0, y2_mm: y10, width_mm: wMm, is_power_net: true, max_voltage_v: 5.0 });
    segCurrents[id10] = currents10C[i];

    const y20 = 60 + i * 10;
    const id20 = `ext20_${widthsMil[i]}mil`;
    segments.push({ id: id20, net: `N_${id20}`, layer: 'FCu', x1_mm: 5.0, y1_mm: y20, x2_mm: 105.0, y2_mm: y20, width_mm: wMm, is_power_net: true, max_voltage_v: 5.0 });
    segCurrents[id20] = currents20C[i];
  }
  // Inner-layer 0.5 oz (17.5 um) probe trace to verify copper_thickness_m() honestly on 4L FR-4
  const innerSeg = { id: 'in1_0p5oz_20mil', net: 'N_in1', layer: 'In1Cu', x1_mm: 5.0, y1_mm: 115.0, x2_mm: 105.0, y2_mm: 115.0, width_mm: 0.508, is_power_net: true, max_voltage_v: 5.0 };

  const designSpec = {
    schemaVersion: 'ep-blind-design-spec/1',
    domain: '06_multiphysics',
    title: 'IPC-2152 1 oz External Copper Trace Joule Self-Heating + 4L Inner Copper Thickness Probe + Thermal PDE Step',
    builtFromScratch: true,
    tAmbC: 25.0,
    copperThicknessUm: 35.0,
    traceLengthMm: 100.0,
    widthsMil,
    currents10C_A: currents10C,
    currents20C_A: currents20C,
    innerProbe4L: { outerCopperUm: 35.0, innerCopperUm: 17.5, widthMil: 20, currentA: 1.5 },
    thermalStepProbe: { cols: 16, rows: 16, dtS: 0.01, steps: 100, powerW: 1.0, drivePowerW: 0.0 },
  };
  fs.writeFileSync(path.join(dir, 'design_spec.json'), JSON.stringify(designSpec, null, 2) + '\n', 'utf8');

  const eplab = await sealDomainEplab(
    dir,
    'blind-d6-ipc2152-electrothermal',
    baseSnapshot('board', {
      board: {
        viewMode: 'pcb',
        supplyV: 5.0,
        components: [],
        jumpers: [],
        selectedProbeNet: 'N_ext10_10mil',
        pcbAssembly: {
          board: {
            name: 'IPC-2152-1oz-2L',
            width_mm: 115.0,
            height_mm: 120.0,
            stackup: {
              name: 'FR4-2L-1oz-1.6mm',
              layer_count: 2,
              board_thickness_mm: 1.6,
              outer_dielectric_h_mm: 1.6,
              outer_copper_um: 35.0,
              inner_copper_um: 0.0,
              er: 4.4,
              tan_delta: 0.02,
              via_plating_um: 25.0,
              tg_c: 130.0,
            },
            segments,
            vias: [],
          },
          footprints: [],
        },
      },
    }),
  );

  const pcb2LRes = invokeKernel('d6-ipc2152-2l', 'board', {
    kind: 'pcbAnalyze',
    board: {
      name: 'IPC-2152-1oz-2L',
      width_mm: 115.0,
      height_mm: 120.0,
      stackup: {
        name: 'FR4-2L-1oz-1.6mm',
        layer_count: 2,
        board_thickness_mm: 1.6,
        outer_dielectric_h_mm: 1.6,
        outer_copper_um: 35.0,
        inner_copper_um: 0.0,
        er: 4.4,
        tan_delta: 0.02,
        via_plating_um: 25.0,
        tg_c: 130.0,
      },
      segments,
      vias: [],
    },
    tempC: 25.0,
    signalRiseTimeNs: 1.0,
    segmentCurrentsA: segCurrents,
  });

  const pcb4LInnerRes = invokeKernel('d6-ipc2152-4l-inner', 'board', {
    kind: 'pcbAnalyze',
    board: {
      name: 'IPC-2152-0p5oz-4L-Inner',
      width_mm: 115.0,
      height_mm: 125.0,
      stackup: {
        name: 'FR4-4L-1oz-0p5oz-1.6mm',
        layer_count: 4,
        board_thickness_mm: 1.6,
        outer_dielectric_h_mm: 0.2,
        outer_copper_um: 35.0,
        inner_copper_um: 17.5,
        er: 4.4,
        tan_delta: 0.02,
        via_plating_um: 25.0,
        tg_c: 130.0,
      },
      segments: [innerSeg],
      vias: [],
    },
    tempC: 25.0,
    signalRiseTimeNs: 1.0,
    segmentCurrentsA: { in1_0p5oz_20mil: 1.5 },
  });

  const thermRes = invokeKernel('d6-thermal-pde', 'silicon', {
    kind: 'thermalStep',
    cols: 16,
    rows: 16,
    dtS: 0.01,
    steps: 100,
    powerW: 1.0,
    drivePowerW: 0.0,
  });

  const pred = {
    schemaVersion: 'ep-blind-prediction/1',
    domain: '06_multiphysics',
    kernelVersion: '1.1.0',
    lockedAt: FIXED_TIMESTAMP,
    eplabSha256: eplab.fileSHA256,
    eplabPayloadSha256: eplab.payloadSHA256,
    ipc2152External1oz: { admitted: pcb2LRes.admitted, solver: pcb2LRes.solver, reason: pcb2LRes.reason || null, thermalReports: pcb2LRes.data?.thermalReports || [] },
    ipc2152Inner4L0p5oz: { admitted: pcb4LInnerRes.admitted, solver: pcb4LInnerRes.solver, reason: pcb4LInnerRes.reason || null, thermalReports: pcb4LInnerRes.data?.thermalReports || [] },
    thermalPdeStep: { admitted: thermRes.admitted, solver: thermRes.solver, reason: thermRes.reason || null, data: thermRes.data },
  };
  fs.writeFileSync(path.join(dir, 'blind_prediction.json'), JSON.stringify(pred, null, 2) + '\n', 'utf8');
  return '06_multiphysics';
}

async function main() {
  const domains = [
    await runDomain1(),
    await runDomain2(),
    await runDomain3(),
    await runDomain4(),
    await runDomain5(),
    await runDomain6(),
  ];
  const lockLines = [];
  for (const d of domains) {
    const predPath = path.join(BASE, d, 'blind_prediction.json');
    const digest = sha256(fs.readFileSync(predPath));
    lockLines.push(`${digest}  ${d}/blind_prediction.json`);
    console.log(`LOCKED ${d}: ${digest}`);
  }
  const lockPath = path.join(BASE, 'BLIND_PREDICTION_LOCK.sha256');
  fs.writeFileSync(lockPath, lockLines.join('\n') + '\n', 'utf8');
  console.log(`\nWrote ${lockPath} (${lockLines.length} sealed blind predictions).`);
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
