/**
 * Phase 5 — Pure 3D Physics Overlay Mapper for BayBoard.
 *
 * Converts live ep-pcb (IPC-2152 thermal rise, DRC violations) and ep-mech
 * (symplectic motor omega / stall heat) telemetry into deterministic 3D overlay
 * descriptors (RGB hex colors, board coordinates, halo radii, and rotor speed).
 */

/**
 * Map temperature in Celsius [25..150] to an ironbow-like thermal hex color.
 */
export function thermalColorHex(tempC) {
  const t = Math.max(0, Math.min(1, (Number(tempC ?? 25) - 25) / 125));
  let r = 0;
  let g = 0;
  let b = 0;
  if (t < 0.33) {
    const u = t / 0.33;
    r = Math.round(30 + u * 90);
    g = Math.round(80 + u * 110);
    b = Math.round(220 - u * 40);
  } else if (t < 0.66) {
    const u = (t - 0.33) / 0.33;
    r = Math.round(120 + u * 135);
    g = Math.round(190 - u * 40);
    b = Math.round(180 - u * 150);
  } else {
    const u = (t - 0.66) / 0.34;
    r = 255;
    g = Math.round(150 - u * 110);
    b = Math.round(30 + u * 20);
  }
  return (r << 16) | (g << 8) | b;
}

/**
 * Build a 3D BoardPhysicsOverlay descriptor from a live `pcbAnalyze` response.
 */
export function buildPcbOverlayFromResponse(data) {
  if (!data || typeof data !== 'object') return null;

  const thermalEntries = Array.isArray(data.thermalReports) ? data.thermalReports : (Array.isArray(data.thermal) ? data.thermal : []);
  const drcList = Array.isArray(data.drcViolations) ? data.drcViolations : [];

  const heatTraces = thermalEntries.map((t, idx) => {
    const tempC = Number(t.steady_temp_c ?? t.steadyTempC ?? 25);
    const deltaC = Number(t.delta_t_c ?? t.deltaTC ?? Math.max(0, tempC - 25));
    return {
      id: String(t.segment_id ?? t.segmentId ?? `T_${idx}`),
      tempC,
      deltaC,
      colorHex: thermalColorHex(tempC),
      // Normalized board coordinates [-3.5..3.5] x [-1.8..1.8]
      x1: -2.8,
      z1: -0.9 + idx * 0.45,
      x2: 2.8,
      z2: -0.9 + idx * 0.45,
      overTemp: tempC >= 105.0,
    };
  });

  const drcHalos = drcList.map((v, idx) => ({
    id: `drc_${idx}`,
    rule: String(v.rule ?? 'DRC'),
    severity: String(v.severity ?? 'error'),
    message: String(v.message ?? 'DRC violation'),
    x: -2.0 + (idx % 5) * 1.0,
    z: 0.9 + Math.floor(idx / 5) * 0.5,
    radius: 0.34,
    colorHex: String(v.severity ?? 'error') === 'warning' ? 0xf0a94f : 0xff3b30,
  }));

  const maxTempC = heatTraces.reduce((m, h) => Math.max(m, h.tempC), 25);
  return {
    kind: 'pcb',
    maxTempC,
    heatTraces,
    drcHalos,
    rotor: null,
  };
}

/**
 * Build a 3D BoardPhysicsOverlay descriptor from a live `mechSimulate` response.
 */
export function buildMechOverlayFromResponse(data) {
  if (!data || typeof data !== 'object') return null;
  const motor = data.motor ?? {};
  const enc = data.enclosure ?? {};
  const omegaRadS = Number(motor.final_omega_rad_s ?? motor.finalOmegaRadS ?? 0);
  const tempC = Number(enc.junction_temp_c ?? enc.junctionTempC ?? 25);
  const stalled = Math.abs(omegaRadS) < 0.05;

  return {
    kind: 'mech',
    maxTempC: tempC,
    heatTraces: [],
    drcHalos: stalled
      ? [
          {
            id: 'mech_stall',
            rule: 'ROTOR_STALL',
            severity: 'error',
            message: 'Locked rotor / thermal stall condition',
            x: 0,
            z: 0,
            radius: 0.65,
            colorHex: 0xff3b30,
          },
        ]
      : [],
    rotor: {
      omegaRadS,
      tempC,
      colorHex: thermalColorHex(tempC),
      stalled,
    },
  };
}