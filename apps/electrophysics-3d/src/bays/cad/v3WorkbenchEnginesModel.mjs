/**
 * TODO V3-009 — Shared editable starter templates, payload builders, and
 * fail-closed refusal formatters for all 11 V2/V3 interactive workbench engines.
 * Pure import-free ES module so React panels and Node/WASM tests cannot drift.
 */

export const V3_WORKBENCH_ENGINE_KINDS = Object.freeze([
  'rtlCompile',
  'accelPipeline',
  'busFabricDebug',
  'pnsRoute',
  'drcConstraints',
  'quantumTranspile',
  'quantumTrajectory',
  'qecDemDecode',
  'quantumCalibrationFt',
  'acausalDaeCompile',
  'fmiCoSim',
]);

export const STARTER_VERILOG_RTL = [
  'module custom_alu4(',
  '  input wire [3:0] a,',
  '  input wire [3:0] b,',
  '  input wire sel,',
  '  output wire [3:0] y',
  ');',
  '  assign y = sel ? (a + b) : (a ^ b);',
  'endmodule',
].join('\n');

export const STARTER_DRC_RULES_SEXPR = [
  '(version 1)',
  '(rule "min_signal_width"',
  '  (constraint track_width (min 0.15mm)))',
  '(rule "min_signal_clearance"',
  '  (constraint clearance (min 0.15mm)))',
].join('\n');

export const STARTER_OPENQASM_CIRCUIT = [
  'OPENQASM 2.0;',
  'qreg q[3];',
  'h q[0];',
  'cx q[0], q[1];',
  't q[1];',
  'cx q[1], q[2];',
].join('\n');

export const STARTER_QEC_DEM_TEXT = [
  'error(0.04) D0 D1',
  'error(0.04) D1 L0',
].join('\n');

export const STARTER_ACAUSAL_EQUATION = 'R * C * der(v) + v = 0.0';

export const STARTER_GDB_WORDS_HEX = '02a00093, 00100073';
export const STARTER_GDB_COMMANDS = '?, s, p1, k';

export function buildDefaultFr4Stackup() {
  return {
    name: 'FR4-4L-1oz-1.6mm',
    layer_count: 4,
    board_thickness_mm: 1.6,
    outer_dielectric_h_mm: 0.2,
    outer_copper_um: 35.0,
    inner_copper_um: 17.5,
    er: 4.4,
    tan_delta: 0.02,
    via_plating_um: 25.0,
    tg_c: 130.0,
  };
}

export function buildRtlCompilePayload(verilogSource, topModule = '', clockPeriodPs = 1000, extra = {}) {
  const payload = {
    kind: 'rtlCompile',
    verilogSource: String(verilogSource ?? ''),
    clockPeriodPs: Number(clockPeriodPs),
  };
  if (typeof topModule === 'string' && topModule.trim().length > 0) {
    payload.topModule = topModule.trim();
  }
  if (extra && typeof extra === 'object') {
    if (extra.files && typeof extra.files === 'object') {
      payload.files = extra.files;
      delete payload.verilogSource;
    }
    if (Array.isArray(extra.rootFiles)) {
      payload.rootFiles = extra.rootFiles;
    }
    if (extra.defines && typeof extra.defines === 'object') {
      payload.defines = extra.defines;
    }
    if (typeof extra.strictSynthesis === 'boolean') {
      payload.strictSynthesis = extra.strictSynthesis;
    }
  }
  return payload;
}

export function buildTpuAccelPayload(opts = {}) {
  const m = Number(opts.m ?? 4);
  const k = Number(opts.k ?? 4);
  const n = Number(opts.n ?? 4);
  const aVal = Number(opts.aVal ?? 1);
  const bVal = Number(opts.bVal ?? 2);
  const arrayDim = Number(opts.arrayDim ?? 2);
  const dataflow = opts.dataflow === 'weight_stationary' ? 'weight_stationary' : 'output_stationary';
  const countA = Number.isInteger(m) && Number.isInteger(k) && m > 0 && k > 0 ? m * k : 0;
  const countB = Number.isInteger(k) && Number.isInteger(n) && k > 0 && n > 0 ? k * n : 0;
  return {
    kind: 'accelPipeline',
    tpu: {
      config: {
        arrayDim,
        dataflow,
        sramBanks: 4,
        accBanks: 2,
        dmaBytesPerCycle: 8,
        dmaStartupLatency: 2,
        doubleBuffered: true,
      },
      m,
      k,
      n,
      matrixA: Array.from({ length: countA }, () => aVal),
      matrixB: Array.from({ length: countB }, () => bVal),
    },
  };
}

export function buildBusFabricPayload(opts = {}) {
  const name = String(opts.name ?? 'user_soc_fabric').trim() || 'user_soc_fabric';
  const freqMhz = Number(opts.freqMhz ?? 100);
  const dataWidthBits = Number(opts.dataWidthBits ?? 32);
  return {
    kind: 'busFabricDebug',
    fabricSpec: {
      name,
      fabricClockDomain: 'clk_sys',
      dataWidthBits,
      clockDomains: [{ name: 'clk_sys', freqMhz, resetName: 'rst_sys' }],
      masters: [
        { name: 'rv32_master', protocol: 'wishbone_b4', clockDomain: 'clk_sys', priority: 0 },
      ],
      slaves: [
        {
          name: 'sram_main',
          protocol: 'wishbone_b4',
          baseAddr: 0x0000_0000,
          sizeBytes: 0x0001_0000,
          clockDomain: 'clk_sys',
          cdcSync: 'none',
        },
      ],
      csrBaseAddr: 0x2000_0000,
      csrFields: [{ name: 'ctrl', offset: 0, resetValue: 1, policy: 'read_write' }],
      streams: [],
    },
  };
}

export function buildGdbSessionPayload(hexWordsCsv, commandsCsv) {
  const programWords = String(hexWordsCsv ?? '')
    .split(/[\s,]+/)
    .map((s) => s.trim())
    .filter(Boolean)
    .map((tok) => Number.parseInt(tok.replace(/^0x/i, ''), 16))
    .filter((v) => Number.isFinite(v) && v >= 0);
  const commands = String(commandsCsv ?? '')
    .split(',')
    .map((s) => s.trim())
    .filter(Boolean);
  return {
    kind: 'busFabricDebug',
    gdbSession: {
      programWords,
      memoryBytes: 1024,
      commands,
    },
  };
}

export function buildPnsRoutePayload(opts = {}) {
  const widthMm = Number(opts.boardWidthMm ?? 40.0);
  const heightMm = Number(opts.boardHeightMm ?? 30.0);
  return {
    kind: 'pnsRoute',
    customRoute: {
      board: {
        name: String(opts.boardName ?? 'user_pns_board'),
        width_mm: widthMm,
        height_mm: heightMm,
        stackup: buildDefaultFr4Stackup(),
        segments: [],
        vias: [],
      },
      request: {
        net: String(opts.net ?? 'SPI_MOSI'),
        layer: 'FCu',
        x1Mm: Number(opts.x1Mm ?? 4.0),
        y1Mm: Number(opts.y1Mm ?? 12.0),
        x2Mm: Number(opts.x2Mm ?? 28.0),
        y2Mm: Number(opts.y2Mm ?? 12.0),
        maxVoltageV: Number(opts.maxVoltageV ?? 3.3),
      },
    },
  };
}

export function buildDrcConstraintsPayload(rulesText, traceWidthMm = 0.25) {
  return {
    kind: 'drcConstraints',
    customDrc: {
      assembly: {
        board: {
          name: 'user_drc_board',
          width_mm: 30.0,
          height_mm: 25.0,
          stackup: buildDefaultFr4Stackup(),
          segments: [
            {
              id: 'seg_user_0',
              net: 'SIG_A',
              layer: 'FCu',
              x1_mm: 5.0,
              y1_mm: 8.0,
              x2_mm: 24.0,
              y2_mm: 8.0,
              width_mm: Number(traceWidthMm),
              is_power_net: false,
              max_voltage_v: 3.3,
            },
          ],
          vias: [],
        },
        footprints: [],
        pours: [],
      },
      rulesText: String(rulesText ?? ''),
    },
  };
}

export function buildQuantumTranspilePayload(qasmSource) {
  return {
    kind: 'quantumTranspile',
    qasmSource: String(qasmSource ?? ''),
  };
}

export function buildQuantumTrajectoryPayload(qasmSource, opts = {}) {
  return {
    kind: 'quantumTrajectory',
    qasmSource: String(qasmSource ?? ''),
    simConfig: {
      maxFusionQubits: Number(opts.maxFusionQubits ?? 2),
      numTrajectories: Number(opts.numTrajectories ?? 8),
      seed: Number(opts.seed ?? 77),
      backend: 'wasm_scalar_fallback',
      noise: {
        amplitudeDampingGamma: Number(opts.amplitudeDampingGamma ?? 0.005),
        dephasingProb: Number(opts.dephasingProb ?? 0.002),
        depolarizing1q: Number(opts.depolarizing1q ?? 0.001),
      },
    },
  };
}

export function buildQecDemDecodePayload(demText, eventsCsv = '0') {
  const events = String(eventsCsv ?? '')
    .split(/[\s,]+/)
    .map((s) => s.trim())
    .filter(Boolean)
    .map((s) => Number.parseInt(s, 10))
    .filter((n) => Number.isInteger(n) && n >= 0);
  return {
    kind: 'qecDemDecode',
    demText: String(demText ?? ''),
    detectorEvents: events,
  };
}

export function buildQuantumXebPayload(opts = {}) {
  const depths = String(opts.depthsCsv ?? '2, 6, 12')
    .split(/[\s,]+/)
    .map((s) => Number.parseInt(s.trim(), 10))
    .filter((n) => Number.isInteger(n) && n > 0);
  return {
    kind: 'quantumCalibrationFt',
    xeb: {
      numQubits: Number(opts.numQubits ?? 3),
      depths,
      pIncoh: Number(opts.pIncoh ?? 0.01),
      pCoh: Number(opts.pCoh ?? 0.002),
      seed: Number(opts.seed ?? 1234),
    },
  };
}

export function buildAcausalDaePayload(opts = {}) {
  return {
    kind: 'acausalDaeCompile',
    spec: {
      name: String(opts.name ?? 'user_rc_decay'),
      parameters: {
        R: Number(opts.rOhm ?? 1000.0),
        C: Number(opts.cF ?? 1e-3),
      },
      variables: [String(opts.varName ?? 'v')],
      initialGuesses: { [String(opts.varName ?? 'v')]: Number(opts.v0 ?? 5.0) },
      conservationNodes: [],
      equations: [
        {
          label: 'user_eq_0',
          equation: String(opts.equation ?? STARTER_ACAUSAL_EQUATION),
        },
      ],
    },
    options: {
      tEndS: Number(opts.tEndS ?? 1.0),
      dtS: Number(opts.dtS ?? 0.02),
      integrator: opts.integrator === 'bdf1' ? 'bdf1' : 'rk4',
      newtonTol: 1e-11,
      maxNewtonIters: 30,
    },
  };
}

export function buildFmiCoSimPayload(opts = {}) {
  if (typeof opts.modelDescriptionXml === 'string' && opts.modelDescriptionXml.trim().length > 0) {
    return {
      kind: 'fmiCoSim',
      modelDescriptionXml: opts.modelDescriptionXml,
    };
  }
  const dae = buildAcausalDaePayload(opts);
  return {
    kind: 'fmiCoSim',
    customSpec: dae.spec,
    tEndS: Number(opts.tEndS ?? 1.0),
    stepSizeS: Number(opts.stepSizeS ?? 0.05),
    integrator: opts.integrator === 'bdf1' ? 'bdf1' : 'rk4',
    probeVariables: [String(opts.varName ?? 'v')],
  };
}

/**
 * Format any fail-closed kernel refusal verbatim for panel display (never swallowed).
 */
export function formatPanelRefusal(engineKind, response) {
  if (!response) {
    return `${engineKind} refused: no kernel response received`;
  }
  if (response.admitted) return null;
  const reason = typeof response.reason === 'string' && response.reason.trim().length > 0
    ? response.reason.trim()
    : 'request refused by kernel admission controller';
  return `REFUSED (${engineKind}): ${reason}`;
}