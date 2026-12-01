// @ts-nocheck
// Plain ECMAScript so root Node 20/22/24 unit tests and Vite execute the exact
// same WP-7.4 Silicon CAD view-mode, camera-framing and probe-contact logic.

export const SILICON_VIEW_MODES = Object.freeze(['wafer', 'q4-stack']);
export const DEFAULT_SILICON_VIEW_MODE = 'wafer';
export const PROBE_SEAT_DURATION_S = 0.25;
export const PROBE_APPROACH_CLEARANCE = 0.24;
export const PROBE_MAX_SPRING_COMPRESSION = 0.045;
export const PROBE_CONTACT_TOLERANCE = 0.005;

export function validateSiliconViewMode(mode) {
  if (typeof mode !== 'string' || !SILICON_VIEW_MODES.includes(mode)) {
    throw new RangeError(`Invalid Silicon CAD view mode: ${String(mode)}`);
  }
  return mode;
}

/**
 * Declared Q4 Cell Stack coordinate transform (1 scene unit = 1 um, centered
 * on the studio stage when Q4 Cell Stack mode is active).
 */
export function createQ4StageTransform(presentation) {
  if (!presentation || presentation.units !== 'um' || !(presentation.verticalExaggeration > 0)) {
    throw new RangeError('Q4 stage transform requires sealed um presentation parameters');
  }
  return Object.freeze({
    units: 'um',
    sceneUnitsPerUm: 1,
    origin: Object.freeze([0, 0, 0]),
    verticalExaggeration: presentation.verticalExaggeration,
    substrateClipUm: presentation.substrateClipUm,
    substrateTrueThicknessUm: presentation.substrateTrueThicknessUm,
    source: presentation.source,
  });
}

/** Deterministic camera framing for the Q4 Cell Stack inspection root. */
export function computeQ4CameraFrame(totalWidthUm = 12, stackTopScene = 4.2) {
  if (!Number.isFinite(totalWidthUm) || totalWidthUm <= 0 || !Number.isFinite(stackTopScene) || stackTopScene <= 0) {
    throw new RangeError('Invalid Q4 stage bounds for camera framing');
  }
  return Object.freeze({
    target: Object.freeze([0, Number((stackTopScene * 0.42).toFixed(4)), 0]),
    radius: Number(Math.max(11.5, totalWidthUm * 1.15).toFixed(4)),
    azimuth: 0.32,
    elevation: 0.48,
  });
}

/** Capture a plain-data copy of CameraRig orbit pose (current + goal). */
export function captureCameraPose(rig) {
  if (!rig || !rig.target || !rig.goalTarget) return null;
  const pose = {
    target: [rig.target.x, rig.target.y, rig.target.z],
    goalTarget: [rig.goalTarget.x, rig.goalTarget.y, rig.goalTarget.z],
    radius: rig.radius,
    goalRadius: rig.goalRadius,
    azimuth: rig.azimuth,
    goalAzimuth: rig.goalAzimuth,
    elevation: rig.elevation,
    goalElevation: rig.goalElevation,
  };
  const nums = [...pose.target, ...pose.goalTarget, pose.radius, pose.goalRadius, pose.azimuth, pose.goalAzimuth, pose.elevation, pose.goalElevation];
  if (!nums.every(Number.isFinite)) {
    throw new RangeError('Captured camera pose contains non-finite values');
  }
  return pose;
}

/** Apply a captured pose or framing preset to CameraRig cleanly. */
export function applyCameraPose(rig, pose, instant = true) {
  if (!rig || !pose) return false;
  const gt = pose.goalTarget ?? pose.target;
  const t = pose.target ?? gt;
  const gr = pose.goalRadius ?? pose.radius;
  const r = pose.radius ?? gr;
  const ga = pose.goalAzimuth ?? pose.azimuth;
  const a = pose.azimuth ?? ga;
  const ge = pose.goalElevation ?? pose.elevation;
  const e = pose.elevation ?? ge;

  rig.goalTarget.set(gt[0], gt[1], gt[2]);
  rig.goalRadius = gr;
  rig.goalAzimuth = ga;
  rig.goalElevation = ge;
  if (instant) {
    rig.target.set(t[0], t[1], t[2]);
    rig.radius = r;
    rig.azimuth = a;
    rig.elevation = e;
  }
  return true;
}

/**
 * Spring-loaded probe contact kinematics driven by actual placement & contact.
 */
export function createProbeContactState(id, targetId, x, contactY, z, opts = {}) {
  if (!Number.isFinite(x) || !Number.isFinite(contactY) || !Number.isFinite(z)) {
    throw new RangeError(`Invalid probe placement coordinates for probe ${String(id)}`);
  }
  const immediate = Boolean(opts.immediate);
  return {
    id,
    targetId: targetId ?? null,
    x,
    contactY,
    z,
    elapsed: immediate ? PROBE_SEAT_DURATION_S : 0,
    duration: PROBE_SEAT_DURATION_S,
    progress: immediate ? 1 : 0,
    currentY: immediate ? contactY : contactY + PROBE_APPROACH_CLEARANCE,
    springCompression: immediate ? PROBE_MAX_SPRING_COMPRESSION : 0,
    contacted: immediate,
  };
}

export function retargetProbeContact(state, x, contactY, z, targetId = state.targetId) {
  if (!Number.isFinite(x) || !Number.isFinite(contactY) || !Number.isFinite(z)) {
    throw new RangeError('Invalid probe retarget coordinates');
  }
  const moved =
    Math.abs(state.x - x) > 1e-4 ||
    Math.abs(state.contactY - contactY) > 1e-4 ||
    Math.abs(state.z - z) > 1e-4 ||
    state.targetId !== targetId;
  state.targetId = targetId;
  if (!moved) return state;
  state.x = x;
  state.contactY = contactY;
  state.z = z;
  state.elapsed = 0;
  state.progress = 0;
  state.currentY = contactY + PROBE_APPROACH_CLEARANCE;
  state.springCompression = 0;
  state.contacted = false;
  return state;
}

export function stepProbeContact(state, dt) {
  if (state.contacted && state.progress >= 1) return state;
  const safeDt = Number.isFinite(dt) && dt > 0 ? Math.min(dt, 0.1) : 0;
  state.elapsed = Math.min(state.duration, state.elapsed + safeDt);
  const raw = state.duration > 0 ? state.elapsed / state.duration : 1;
  // First 75% descends onto the pad; final 25% compresses the internal spring plunger.
  const travel = Math.min(1, raw / 0.75);
  const smoothTravel = travel * travel * (3 - 2 * travel);
  const engage = raw <= 0.75 ? 0 : (raw - 0.75) / 0.25;
  const smoothEngage = engage * engage * (3 - 2 * engage);
  state.progress = raw;
  state.currentY = state.contactY + PROBE_APPROACH_CLEARANCE * (1 - smoothTravel);
  state.springCompression = PROBE_MAX_SPRING_COMPRESSION * smoothEngage;
  if (raw >= 1 || Math.abs(state.currentY - state.contactY) <= PROBE_CONTACT_TOLERANCE) {
    if (raw >= 1) {
      state.currentY = state.contactY;
      state.springCompression = PROBE_MAX_SPRING_COMPRESSION;
    }
    state.contacted = true;
  }
  return state;
}
