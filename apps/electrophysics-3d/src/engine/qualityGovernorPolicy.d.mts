export const GOVERNOR_DEFAULTS: {
  readonly warmupMs: number;
  readonly windowMs: number;
  readonly stepDownFps: number;
  readonly lowFloorFps: number;
  readonly requiredSlowWindows: number;
};

export function evaluateGovernorWindow(input: {
  currentQuality: 'ultra' | 'high' | 'medium' | 'low';
  measuredFps: number;
  consecutiveSlowWindows: number;
  tabHidden?: boolean;
  degradedOnce?: boolean;
}): {
  nextQuality: 'ultra' | 'high' | 'medium' | 'low' | null;
  consecutiveSlowWindows: number;
};