/**
 * TODO 7.1.3 — One-Click Automated Stress-Test & 3D Fault Pinpointing Model.
 * Pure import-free ES module shared between the 3D workbench and Node tests.
 * Maps live WASM YieldReportData (invention-lab/yield-report/1) attributions to
 * exact 3D workspace targets, FaultFx triggers, and fail-closed Build Success % summaries.
 */

const DOMAIN_ROUTING = {
  sky130_soa_overstress: { workspace: 'silicon', fxKind: 'arc', beaconHex: 0xef4444 },
  copper_fusing: { workspace: 'silicon', fxKind: 'melt', beaconHex: 0xf97316 },
  fr4_delamination: { workspace: 'board', fxKind: 'smoke', beaconHex: 0xf97316 },
  pcb_si_pi_drc_violation: { workspace: 'board', fxKind: 'smoke', beaconHex: 0xf59e0b },
  chip_soc_dvfs_thermal_violation: { workspace: 'soc', fxKind: 'smoke', beaconHex: 0xef4444 },
  multi_radix_noise_margin_collapse: { workspace: 'logic', fxKind: null, beaconHex: 0xa855f7 },
  cryo_quench: { workspace: 'quantum', fxKind: 'quench', beaconHex: 0x38bdf8 },
  quantum_qec_logical_threshold: { workspace: 'quantum', fxKind: 'quench', beaconHex: 0x818cf8 },
};

export function resolveFailureTarget(item) {
  if (!item || typeof item !== 'object') {
    throw new Error('Invalid failure attribution item');
  }
  const route = DOMAIN_ROUTING[item.domain] ?? { workspace: 'silicon', fxKind: null, beaconHex: 0xef4444 };
  const failingTrials = Number(item.failingTrials ?? 0);
  const severity = failingTrials >= 50 ? 'critical' : failingTrials >= 10 ? 'high' : 'warning';
  return {
    workspace: route.workspace,
    componentId: String(item.componentId || 'unknown_component'),
    nodeId: String(item.nodeId || 'unknown_node'),
    domain: String(item.domain || 'unknown'),
    label: String(item.label || 'Stress violation'),
    worstCorner: String(item.worstCorner || 'TT'),
    failingTrials,
    maxMarginShortfall: Number(item.maxMarginShortfall ?? 0),
    unit: String(item.unit || ''),
    fxKind: route.fxKind,
    beaconHex: route.beaconHex,
    severity,
  };
}

export function buildOneClickStressRequest(opts = {}) {
  const workspace = opts.workspace || 'silicon';
  const labScope =
    workspace === 'logic'
      ? 'logic'
      : workspace === 'quantum'
        ? 'quantum'
        : workspace === 'board'
          ? 'pcb'
          : workspace === 'soc'
            ? 'chips_soc'
            : 'silicon';

  const vdd = typeof opts.nominalVddV === 'number' && Number.isFinite(opts.nominalVddV) ? opts.nominalVddV : 1.92;
  const trials = typeof opts.trials === 'number' && Number.isFinite(opts.trials) ? Math.max(1, Math.round(opts.trials)) : 400;
  const seed = typeof opts.seed === 'number' && Number.isFinite(opts.seed) ? Math.max(1, Math.round(opts.seed)) : 2026;
  const drivePowerMW = typeof opts.drivePowerMW === 'number' && Number.isFinite(opts.drivePowerMW) ? opts.drivePowerMW : 5;
  const uncalibratedComponents = Array.isArray(opts.uncalibratedComponents)
    ? opts.uncalibratedComponents.map((s) => String(s).trim()).filter(Boolean)
    : [];

  return {
    kind: 'yieldReport',
    deviceFamily: opts.deviceFamily || 'sky130a',
    trials,
    seed,
    cornerMode: 'ALL',
    nominalTempC: typeof opts.nominalTempC === 'number' && Number.isFinite(opts.nominalTempC) ? opts.nominalTempC : 30,
    tempSigmaC: typeof opts.tempSigmaC === 'number' && Number.isFinite(opts.tempSigmaC) ? opts.tempSigmaC : 15,
    nominalVddV: vdd,
    supplyRipple: opts.supplyRipple || 'pct_10',
    resistorTol: 'pct_5',
    capacitorTol: 'pct_5',
    maxDelayPs: typeof opts.maxDelayPs === 'number' && Number.isFinite(opts.maxDelayPs) ? opts.maxDelayPs : 80,
    radix: typeof opts.radix === 'number' && Number.isFinite(opts.radix) ? opts.radix : 4,
    minNoiseMarginV: typeof opts.minNoiseMarginV === 'number' && Number.isFinite(opts.minNoiseMarginV) ? opts.minNoiseMarginV : 0.28,
    cryoLoadW: drivePowerMW > 12 ? drivePowerMW / 1000 : null,
    uncalibratedComponents,
    labScope,
  };
}

/**
 * Summarize a live WASM YieldReportData (invention-lab/yield-report/1) into a
 * fail-closed Build Success % + 3D pinpoint plan.
 */
export function pinpointFromYieldReport(report) {
  if (!report || typeof report !== 'object' || !report.conditionalSimulatedYield || typeof report.conditionalSimulatedYield !== 'object') {
    throw new Error('Refused fault pinpointing: missing conditionalSimulatedYield in YieldReportData');
  }
  const sim = report.conditionalSimulatedYield;
  const status = String(sim.status || 'UNKNOWN');
  const isUnknown =
    status !== 'CALIBRATED' ||
    typeof sim.buildSuccessPct !== 'number' ||
    !Number.isFinite(sim.buildSuccessPct);

  const ranked = Array.isArray(report.rankedFailures) ? report.rankedFailures : [];
  const targets = ranked
    .filter((f) => f && Number(f.failingTrials ?? 0) > 0)
    .sort((a, b) => Number(b.failingTrials ?? 0) - Number(a.failingTrials ?? 0))
    .map(resolveFailureTarget);

  return {
    status,
    isUnknown,
    buildSuccessPct: isUnknown ? null : Number(sim.buildSuccessPct),
    wilsonLowPct:
      isUnknown || typeof sim.wilson95LowerPct !== 'number' || !Number.isFinite(sim.wilson95LowerPct)
        ? null
        : Number(sim.wilson95LowerPct),
    wilsonHighPct:
      isUnknown || typeof sim.wilson95UpperPct !== 'number' || !Number.isFinite(sim.wilson95UpperPct)
        ? null
        : Number(sim.wilson95UpperPct),
    totalTrials: Number(sim.totalTrials ?? 0),
    passingTrials: Number(sim.passedTrials ?? 0),
    primaryFault: targets.length > 0 ? targets[0] : null,
    allFaults: targets,
    unknownReason: isUnknown ? String(sim.unknownReason || 'Uncalibrated component(s) present') : null,
  };
}