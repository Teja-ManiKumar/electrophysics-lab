/**
 * TODO V3-099 — Canonical 6-Lab Physics-Assumption Transparency Model.
 *
 * Single source of truth for governing equations, verified operating envelopes,
 * active calibration/validation tiers, spec/scorecard references, unmodeled-risk
 * disclosures, and guided 4-stage "Invent -> Simulate -> Stress -> Export" checklists.
 */

export const STUDIO_LAB_IDS = Object.freeze([
  'silicon',
  'logic',
  'soc',
  'board',
  'quantum',
  'multiphysics',
]);

export const VALIDATION_TIERS = Object.freeze([
  'MODEL_PREDICTED_PRE_HARDWARE',
  'HARDWARE_CALIBRATED',
  'PHYSICALLY_QUALIFIED',
]);

export const WORKFLOW_STAGE_KEYS = Object.freeze([
  'invent',
  'simulate',
  'stress',
  'export',
]);

export const PHYSICS_TRANSPARENCY_SPECS = Object.freeze({
  silicon: Object.freeze({
    labId: 'silicon',
    label: 'Silicon & Device Lab',
    governingEquations: 'Analytical BSIM4 + Ward-Dutton Charge + 2.5D/3D RCX',
    modelOrder: 'Compact analytical short-channel MOSFET + 2D TCAD Poisson/DD + coupled Fourier thermal',
    defaultExecutionProfile: 'native_desktop',
    defaultValidationTier: 'MODEL_PREDICTED_PRE_HARDWARE',
    specPath: 'docs/v3-specs/TRACK_02_VERILOGA_COMPACT_SPICE_TCAD.md',
    scorecardPath: 'docs/VERIFICATION_STATUS.md',
    operatingEnvelope: Object.freeze([
      Object.freeze({ metric: 'vddV', label: 'Core V_gs / VDD', min: 0.0, max: 1.95, warnRatio: 0.9, unit: 'V' }),
      Object.freeze({ metric: 'junctionC', label: 'Junction Temp', min: -40.0, max: 125.0, warnRatio: 0.85, unit: 'C' }),
      Object.freeze({ metric: 'traceC', label: 'Metal Trace Temp', min: -40.0, max: 1085.0, warnRatio: 0.75, unit: 'C' }),
    ]),
    unmodeledRisks: Object.freeze([
      'Random wafer defect density (D0), cosmic SEU, and lithographic edge-placement variation',
      'Die-to-package bondwire stray inductance, mechanical shock, and solder void fatigue',
    ]),
    workflow: Object.freeze({
      paramLabel: 'Target VDD (V)',
      defaultParam: '1.80',
      stages: Object.freeze([
        { key: 'invent', title: '1. Invent', task: 'Edit transistor sizing or netlist in freeform scratchpad' },
        { key: 'simulate', title: '2. Simulate', task: 'Solve DC OP / transient waveform and inspect node voltages' },
        { key: 'stress', title: '3. Stress', task: 'Run PVT corners & Wilson 95% CI sweep against 1.95 V SOA ceiling' },
        { key: 'export', title: '4. Export', task: 'Seal .eplab archive or GDSII/dossier bundle with SHA-256 manifest' },
      ]),
    }),
  }),
  logic: Object.freeze({
    labId: 'logic',
    label: 'Logic & Custom ICs Lab',
    governingEquations: 'IEEE 1364/1800 Structural Elaboration + NLDM/CCS STA + CDCL SAT',
    modelOrder: 'Multi-radix 7-state event simulation + Quine-McCluskey/FSM synthesis + path-based STA',
    defaultExecutionProfile: 'native_desktop',
    defaultValidationTier: 'MODEL_PREDICTED_PRE_HARDWARE',
    specPath: 'docs/v3-specs/TRACK_04_HDL_SYNTHESIS_STA_FORMAL.md',
    scorecardPath: 'docs/VERIFICATION_STATUS.md',
    operatingEnvelope: Object.freeze([
      Object.freeze({ metric: 'radix', label: 'Logic Radix R', min: 2, max: 16, warnRatio: 0.9, unit: 'levels' }),
      Object.freeze({ metric: 'vddV', label: 'Rail Supply VDD', min: 0.6, max: 3.3, warnRatio: 0.92, unit: 'V' }),
    ]),
    unmodeledRisks: Object.freeze([
      'Unrouted downstream physical interconnect crosstalk and clock-tree coupling',
      'Threshold drift under simultaneous switching power-rail bounce on fabricated silicon',
    ]),
    workflow: Object.freeze({
      paramLabel: 'Target Clock Period (ns)',
      defaultParam: '10.0',
      stages: Object.freeze([
        { key: 'invent', title: '1. Invent', task: 'Compose arbitrary gates, custom radix macros, or IEEE 1800 RTL' },
        { key: 'simulate', title: '2. Simulate', task: 'Verify truth table, propagation hazards, and glitch freedom' },
        { key: 'stress', title: '3. Stress', task: 'Check noise margins NM >= VDD/(2*(R-1)) and SS corner WNS' },
        { key: 'export', title: '4. Export', task: 'Package SHA-256 sealed Custom IC macro or Verilog-2005 netlist' },
      ]),
    }),
  }),
  soc: Object.freeze({
    labId: 'soc',
    label: 'Processors & SoC Lab',
    governingEquations: 'RV32IMAC/RV64GC Lockstep RVFI + Coupled 3D Thermal DVFS',
    modelOrder: 'Cycle-accurate ISA/MMU/cache digital twin + 3D Fourier thermal-power feedback',
    defaultExecutionProfile: 'native_desktop',
    defaultValidationTier: 'MODEL_PREDICTED_PRE_HARDWARE',
    specPath: 'docs/v3-specs/TRACK_06_SOC_COMPUTE_VERIFICATION.md',
    scorecardPath: 'docs/VERIFICATION_STATUS.md',
    operatingEnvelope: Object.freeze([
      Object.freeze({ metric: 'junctionC', label: 'Die Junction Temp', min: -40.0, max: 200.0, warnRatio: 0.85, unit: 'C' }),
      Object.freeze({ metric: 'pcbC', label: 'Package/Board Temp', min: -40.0, max: 260.0, warnRatio: 0.8, unit: 'C' }),
    ]),
    unmodeledRisks: Object.freeze([
      'Wafer-lot static leakage spread and thermal interface material aging over mission life',
      'Board-level VRM droop during simultaneous multi-tile TPU/GPU wakeup bursts',
    ]),
    workflow: Object.freeze({
      paramLabel: 'DVFS Cap Frequency (MHz)',
      defaultParam: '700',
      stages: Object.freeze([
        { key: 'invent', title: '1. Invent', task: 'Configure RV32/RV64 workload, bus fabric, or TPU tile geometry' },
        { key: 'simulate', title: '2. Simulate', task: 'Execute instructions and observe live 3D interposer packet heat' },
        { key: 'stress', title: '3. Stress', task: 'Run lockstep RVFI + thermal DVFS runaway envelope test' },
        { key: 'export', title: '4. Export', task: 'Export FPGA wrapper (.xdc/.sdc) and SHA-256 signoff dossier' },
      ]),
    }),
  }),
  board: Object.freeze({
    labId: 'board',
    label: 'PCB, SI/PI & Firmware Lab',
    governingEquations: 'Djordjevic-Sarkar Dispersive Stackup + Coupled Telegrapher SI + FVM PDN',
    modelOrder: 'RLCG transmission lines + PRBS eye/BER bathtub + 2L-16L+ DRC/DFM + closed-loop MCU',
    defaultExecutionProfile: 'native_desktop',
    defaultValidationTier: 'MODEL_PREDICTED_PRE_HARDWARE',
    specPath: 'docs/v3-specs/TRACK_07_PCB_SIPI_PACKAGE_MIXED.md',
    scorecardPath: 'docs/VERIFICATION_STATUS.md',
    operatingEnvelope: Object.freeze([
      Object.freeze({ metric: 'pcbC', label: 'FR-4 Laminate Temp', min: -40.0, max: 260.0, warnRatio: 0.8, unit: 'C' }),
      Object.freeze({ metric: 'traceC', label: 'Copper Trace Temp', min: -40.0, max: 1085.0, warnRatio: 0.7, unit: 'C' }),
      Object.freeze({ metric: 'supplyV', label: 'Board Rail Supply', min: 0.0, max: 12.0, warnRatio: 0.9, unit: 'V' }),
    ]),
    unmodeledRisks: Object.freeze([
      'Fiberglass weave skew, solder-joint voiding, and connector contact wear',
      'Enclosure airflow turbulence, ambient EMI coupling, and mechanical vibration fatigue',
    ]),
    workflow: Object.freeze({
      paramLabel: 'Target Z_diff (Ohm)',
      defaultParam: '100.0',
      stages: Object.freeze([
        { key: 'invent', title: '1. Invent', task: 'Place parts, jumpers, or stackup layers with live schematic sync' },
        { key: 'simulate', title: '2. Simulate', task: 'Solve MNA voltages, coupled SI crosstalk, and MCU firmware bus' },
        { key: 'stress', title: '3. Stress', task: 'Validate DRC/DFM, IPC-2152 ampacity, and OCP fault shutdown' },
        { key: 'export', title: '4. Export', task: 'Emit Gerber RS-274X/X2, Excellon, STEP AP242, and dossier manifest' },
      ]),
    }),
  }),
  quantum: Object.freeze({
    labId: 'quantum',
    label: 'Quantum Hardware & QEC Lab',
    governingEquations: 'Charge/HO Basis QObj + EPR/LOM + Sparse Blossom d=17..50 QEC',
    modelOrder: '3-level open-system Lindblad/PTM + GRAPE control + surface-code spacetime DEM',
    defaultExecutionProfile: 'native_desktop',
    defaultValidationTier: 'MODEL_PREDICTED_PRE_HARDWARE',
    specPath: 'docs/v3-specs/TRACK_08_QUANTUM_HARDWARE_DYNAMICS.md',
    scorecardPath: 'docs/VERIFICATION_STATUS.md',
    operatingEnvelope: Object.freeze([
      Object.freeze({ metric: 'drivePowerMW', label: 'MXC Microwave Load', min: 0.0, max: 12.0, warnRatio: 0.8, unit: 'mW' }),
      Object.freeze({ metric: 'cryoK', label: 'MXC Stage Temp', min: 0.005, max: 0.05, warnRatio: 0.8, unit: 'K' }),
    ]),
    unmodeledRisks: Object.freeze([
      'Time-varying two-level-system (TLS) defects and ionizing quasiparticle bursts',
      'Real cryostat infrared radiation leaks and coaxial line thermalization variance',
    ]),
    workflow: Object.freeze({
      paramLabel: 'Drive Load (mW)',
      defaultParam: '8.0',
      stages: Object.freeze([
        { key: 'invent', title: '1. Invent', task: 'Author OpenQASM circuit, transmon layout, or DRAG pulse envelope' },
        { key: 'simulate', title: '2. Simulate', task: 'Run Lindblad trajectory, EPR/LOM quantization, or Bloch readout' },
        { key: 'stress', title: '3. Stress', task: 'Verify p_phys < p_th QEC sweep, JJ collisions, and <= 12 mW MXC load' },
        { key: 'export', title: '4. Export', task: 'Seal experiment bundle, QPU GDSII, and cryo yield signoff dossier' },
      ]),
    }),
  }),
  multiphysics: Object.freeze({
    labId: 'multiphysics',
    label: 'Acausal Multiphysics & FMI Lab',
    governingEquations: '7-Domain SI-Checked Acausal DAE + Radau IIA-5 / BDF-1..5 + FMI 3.0',
    modelOrder: 'Pantelides/BLT alias elimination + dynamic dummy derivatives + implicit 3-FMU master',
    defaultExecutionProfile: 'native_desktop',
    defaultValidationTier: 'MODEL_PREDICTED_PRE_HARDWARE',
    specPath: 'docs/v3-specs/TRACK_10_ACAUSAL_DAE_FMI_FLOWS.md',
    scorecardPath: 'docs/VERIFICATION_STATUS.md',
    operatingEnvelope: Object.freeze([
      Object.freeze({ metric: 'daeIndex', label: 'DAE Structural Index', min: 0, max: 3, warnRatio: 1.0, unit: 'index' }),
      Object.freeze({ metric: 'junctionC', label: 'Thermal Coupling Node', min: -40.0, max: 200.0, warnRatio: 0.85, unit: 'C' }),
      Object.freeze({ metric: 'pcbC', label: 'Enclosure Thermal Node', min: -40.0, max: 260.0, warnRatio: 0.8, unit: 'C' }),
    ]),
    unmodeledRisks: Object.freeze([
      'Distributed 3D turbulent convection, non-linear contact wear, and fastener creep',
      'External sensor drift and unmodeled actuator saturation backlash on hardware',
    ]),
    workflow: Object.freeze({
      paramLabel: 'Coupling Step dt (ms)',
      defaultParam: '10.0',
      stages: Object.freeze([
        { key: 'invent', title: '1. Invent', task: 'Author unit-checked acausal equations across 7 conservation domains' },
        { key: 'simulate', title: '2. Simulate', task: 'Run Radau IIA-5 / BDF-1..5 consistent initialization & event root-find' },
        { key: 'stress', title: '3. Stress', task: 'Compare coupled 3-FMU waveform relaxation vs monolithic DAE (< 1e-5)' },
        { key: 'export', title: '4. Export', task: 'Emit FMI 2.0/3.0 XML + SHA-256 sealed multiphysics dossier' },
      ]),
    }),
  }),
});

export function getPhysicsTransparencySpec(labId) {
  return PHYSICS_TRANSPARENCY_SPECS[labId] ?? PHYSICS_TRANSPARENCY_SPECS.silicon;
}

/**
 * Evaluate live telemetry values against a lab's verified operating envelope.
 */
export function evaluateEnvelopeStatus(labId, telemetry = {}) {
  const spec = getPhysicsTransparencySpec(labId);
  const warnings = [];
  let status = 'ok';
  for (const bound of spec.operatingEnvelope) {
    const raw = telemetry?.[bound.metric];
    if (typeof raw !== 'number' || !Number.isFinite(raw)) continue;
    if (raw > bound.max || raw < bound.min) {
      status = 'exceeded';
      warnings.push(
        `${bound.label} ${raw.toFixed(bound.max <= 1 ? 3 : 2)} ${bound.unit} outside [${bound.min}, ${bound.max}] ${bound.unit}`,
      );
    } else if (bound.max > 0 && raw >= bound.max * bound.warnRatio) {
      if (status !== 'exceeded') status = 'warning';
      warnings.push(
        `${bound.label} ${raw.toFixed(bound.max <= 1 ? 3 : 2)} ${bound.unit} approaching ceiling ${bound.max} ${bound.unit}`,
      );
    }
  }
  return { status, warnings };
}

/**
 * Enforce the hard V3-099 invariant: Build Success % must NEVER be displayed
 * without ValidationTier, sample size n, Wilson 95% CI, and unmodeled-risk count.
 */
export function hasBuildSuccessEpistemicBundle(bundle) {
  if (!bundle || typeof bundle !== 'object') return false;
  return (
    VALIDATION_TIERS.includes(bundle.validationTier) &&
    Number.isInteger(bundle.totalTrials) &&
    bundle.totalTrials >= 1 &&
    Number.isFinite(bundle.wilson95LowerPct) &&
    Number.isFinite(bundle.wilson95UpperPct) &&
    bundle.wilson95LowerPct <= bundle.wilson95UpperPct &&
    Number.isInteger(bundle.unmodeledRiskCount) &&
    bundle.unmodeledRiskCount >= 1
  );
}
