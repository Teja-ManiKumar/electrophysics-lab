/**
 * TODO 7.1.3 & TODO V3-013 — One-Click Automated Multi-Domain Stress Campaign & 3D Fault Pinpointing Model.
 * Pure import-free ES module shared between the 3D workbench and Node tests.
 * Extracts the user's active arbitrary design (placed MOSFETs/components & copper traces),
 * maps live WASM YieldReportData attributions to exact 3D fault beacons + camera focus targets,
 * and enforces fail-closed UNKNOWN (INSUFFICIENT_MODEL_DATA) when n == 0 or parts are uncalibrated.
 */

const DOMAIN_ROUTING = {
  sky130_soa_overstress: { workspace: 'silicon', fxKind: 'arc', beaconHex: 0xef4444, focus: [0.0, 0.35, 0.0] },
  copper_fusing: { workspace: 'silicon', fxKind: 'melt', beaconHex: 0xf97316, focus: [0.6, 0.25, 0.0] },
  fr4_delamination: { workspace: 'board', fxKind: 'smoke', beaconHex: 0xf97316, focus: [0.0, 0.2, 0.0] },
  pcb_si_pi_drc_violation: { workspace: 'board', fxKind: 'smoke', beaconHex: 0xf59e0b, focus: [0.2, 0.2, 0.0] },
  chip_soc_dvfs_thermal_violation: { workspace: 'soc', fxKind: 'smoke', beaconHex: 0xef4444, focus: [0.0, 0.35, 0.0] },
  multi_radix_noise_margin_collapse: { workspace: 'logic', fxKind: null, beaconHex: 0xa855f7, focus: [0.0, 0.25, 0.0] },
  cryo_quench: { workspace: 'quantum', fxKind: 'quench', beaconHex: 0x38bdf8, focus: [0.0, 0.6, 0.0] },
  quantum_qec_logical_threshold: { workspace: 'quantum', fxKind: 'quench', beaconHex: 0x818cf8, focus: [0.0, 0.55, 0.0] },
  timing_setup_violation: { workspace: 'silicon', fxKind: 'arc', beaconHex: 0xf59e0b, focus: [0.0, 0.3, 0.0] },
};

const DEFAULT_UNMODELED_RISKS = Object.freeze([
  'Mechanical shock, vibration fatigue, and thermal-cycling solder fatigue',
  'Cosmic-ray single-event upsets (SEU) and alpha-particle soft errors',
  'Assembly solder voids, reflow tolerance, and wafer random defect density (D0)',
]);

/**
 * Extract the user's active arbitrary design from workbench store state so stress campaigns
 * always evaluate the user's real components and copper traces (never a hardcoded demo).
 */
export function extractActiveDesignFromStore(state) {
  const devices = [];
  const traces = [];
  if (!state || typeof state !== 'object') {
    return { designId: 'empty_design', devices, traces };
  }

  const ws = String(state.workspace || 'silicon');
  const vddNominal = typeof state.vddSlider === 'number' && Number.isFinite(state.vddSlider) ? state.vddSlider : 1.8;
  const scratchComps = Array.isArray(state.scratchpad?.[ws]?.components)
    ? state.scratchpad[ws].components
    : [];
  const sandboxComps = ws === 'silicon' && Array.isArray(state.sandboxComponents)
    ? state.sandboxComponents
    : [];
  const allComps = scratchComps.length > 0 ? scratchComps : sandboxComps;

  for (const c of allComps) {
    if (!c || typeof c !== 'object') continue;
    const id = String(c.id || c.label || 'U_DEV');
    const kind = String(c.kind || 'nmos');
    const pos = Array.isArray(c.position) && c.position.length >= 2
      ? [-2 + Number(c.position[0]) * 1.4, 0.3, -1.4 + Number(c.position[1]) * 1.2]
      : undefined;
    const params = c.params && typeof c.params === 'object' ? c.params : {};
    const vStress = typeof params.vStressV === 'number' && Number.isFinite(params.vStressV)
      ? params.vStressV
      : vddNominal;
    const soaLimit = typeof params.soaLimitV === 'number' && Number.isFinite(params.soaLimitV)
      ? params.soaLimitV
      : undefined;
    const calibrated = params.calibrated !== false && kind !== 'uncalibrated_custom';
    devices.push({
      componentId: id,
      netId: Array.isArray(c.nodes) && c.nodes[0] ? String(c.nodes[0]) : 'vdd_rail',
      kind,
      vStressV: vStress,
      ...(soaLimit !== undefined ? { soaLimitV: soaLimit } : {}),
      calibrated,
      ...(pos ? { position3d: pos } : {}),
    });
  }

  const pcbSegments = Array.isArray(state.board?.pcbAssembly?.board?.segments)
    ? state.board.pcbAssembly.board.segments
    : [];
  for (let i = 0; i < pcbSegments.length; i += 1) {
    const seg = pcbSegments[i];
    if (!seg || typeof seg !== 'object') continue;
    const widthMm = Number(seg.width_mm ?? seg.widthMm ?? 0.25);
    const currentA = Number(seg.current_a ?? seg.currentA ?? 0.15);
    traces.push({
      traceId: String(seg.id || `TR_${i + 1}`),
      netId: String(seg.net || 'net_cu'),
      currentA: Number.isFinite(currentA) && currentA >= 0 ? currentA : 0.15,
      widthMm: Number.isFinite(widthMm) && widthMm > 0 ? widthMm : 0.25,
      thicknessUm: Number(seg.thickness_um ?? seg.thicknessUm ?? 35.0),
    });
  }

  return {
    designId: `active_${ws}_${devices.length}d_${traces.length}t`,
    devices,
    traces,
  };
}

export function resolveFailureTarget(item, activeDesign = null) {
  if (!item || typeof item !== 'object') {
    throw new Error('Invalid failure attribution item');
  }
  const route = DOMAIN_ROUTING[item.domain] ?? {
    workspace: 'silicon',
    fxKind: null,
    beaconHex: 0xef4444,
    focus: [0.0, 0.3, 0.0],
  };
  const failingTrials = Number(item.failingTrials ?? 0);
  const severity = failingTrials >= 50 ? 'critical' : failingTrials >= 10 ? 'high' : 'warning';
  const componentId = String(item.componentId || 'unknown_component');
  const nodeId = String(item.nodeId || 'unknown_node');

  let cameraFocusTarget = [...route.focus];
  if (activeDesign && typeof activeDesign === 'object') {
    const devMatch = Array.isArray(activeDesign.devices)
      ? activeDesign.devices.find((d) => d?.componentId === componentId)
      : null;
    const trMatch = Array.isArray(activeDesign.traces)
      ? activeDesign.traces.find((t) => t?.traceId === componentId)
      : null;
    if (Array.isArray(devMatch?.position3d) && devMatch.position3d.length === 3) {
      cameraFocusTarget = devMatch.position3d.map(Number);
    } else if (Array.isArray(trMatch?.position3d) && trMatch.position3d.length === 3) {
      cameraFocusTarget = trMatch.position3d.map(Number);
    }
  }

  return {
    workspace: route.workspace,
    componentId,
    nodeId,
    domain: String(item.domain || 'unknown'),
    label: String(item.label || 'Stress violation'),
    physicalMechanism: String(item.label || 'Stress violation'),
    worstCorner: String(item.worstCorner || 'TT'),
    failingTrials,
    maxMarginShortfall: Number(item.maxMarginShortfall ?? 0),
    unit: String(item.unit || ''),
    fxKind: route.fxKind,
    beaconHex: route.beaconHex,
    severity,
    cameraFocusTarget,
  };
}

export function buildOneClickStressRequest(opts = {}) {
  const workspace = opts.workspace || 'silicon';
  const labScope =
    opts.labScope ||
    (workspace === 'logic'
      ? 'logic'
      : workspace === 'quantum'
        ? 'quantum'
        : workspace === 'board'
          ? 'pcb'
          : workspace === 'soc'
            ? 'chips_soc'
            : 'silicon');

  const vdd = typeof opts.nominalVddV === 'number' && Number.isFinite(opts.nominalVddV) ? opts.nominalVddV : 1.92;
  const trials = typeof opts.trials === 'number' && Number.isFinite(opts.trials) ? Math.max(0, Math.round(opts.trials)) : 400;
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
    cornerMode: opts.cornerMode || 'ALL',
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
    ...(opts.activeDesign ? { activeDesign: opts.activeDesign } : {}),
    ...(opts.verifiedCalibrationSha256 ? { verifiedCalibrationSha256: opts.verifiedCalibrationSha256 } : {}),
  };
}

/**
 * Summarize a live WASM YieldReportData (invention-lab/yield-report/1) into a
 * fail-closed Build Success % + 3D pinpoint plan with ValidationTier & unmodeledRisks.
 */
export function pinpointFromYieldReport(report, activeDesign = null) {
  if (!report || typeof report !== 'object' || !report.conditionalSimulatedYield || typeof report.conditionalSimulatedYield !== 'object') {
    throw new Error('Refused fault pinpointing: missing conditionalSimulatedYield in YieldReportData');
  }
  const sim = report.conditionalSimulatedYield;
  const totalTrials = Number(sim.totalTrials ?? 0);
  const statusRaw = String(sim.status || 'UNKNOWN');
  const isUnknown =
    totalTrials <= 0 ||
    statusRaw !== 'CALIBRATED' ||
    typeof sim.buildSuccessPct !== 'number' ||
    !Number.isFinite(sim.buildSuccessPct);
  const status = isUnknown ? 'UNKNOWN' : statusRaw;

  const ranked = Array.isArray(report.rankedFailures) ? report.rankedFailures : [];
  const targets = ranked
    .filter((f) => f && Number(f.failingTrials ?? 0) > 0)
    .sort((a, b) => Number(b.failingTrials ?? 0) - Number(a.failingTrials ?? 0))
    .map((f) => resolveFailureTarget(f, activeDesign));

  const validationTier = String(
    report.physicsBuildSuccess?.validationTier || 'MODEL_PREDICTED_PRE_HARDWARE'
  );
  const unmodeledRisks = Array.isArray(report.physicsBuildSuccess?.unmodeledRiskDisclosures) &&
    report.physicsBuildSuccess.unmodeledRiskDisclosures.length > 0
    ? report.physicsBuildSuccess.unmodeledRiskDisclosures
    : [...DEFAULT_UNMODELED_RISKS];

  const unknownReason = isUnknown
    ? String(sim.unknownReason || 'INSUFFICIENT_MODEL_DATA: zero trials or uncalibrated component data')
    : null;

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
    totalTrials,
    passingTrials: Number(sim.passedTrials ?? 0),
    primaryFault: targets.length > 0 ? targets[0] : null,
    allFaults: targets,
    unknownReason,
    validationTier,
    unmodeledRisks,
  };
}