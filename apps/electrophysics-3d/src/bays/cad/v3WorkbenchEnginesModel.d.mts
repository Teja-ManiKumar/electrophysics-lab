import type { LivePayload, LiveResponse } from '../../desktop/contracts.js';

export const V3_WORKBENCH_ENGINE_KINDS: readonly string[];
export const STARTER_VERILOG_RTL: string;
export const STARTER_DRC_RULES_SEXPR: string;
export const STARTER_OPENQASM_CIRCUIT: string;
export const STARTER_QEC_DEM_TEXT: string;
export const STARTER_ACAUSAL_EQUATION: string;
export const STARTER_GDB_WORDS_HEX: string;
export const STARTER_GDB_COMMANDS: string;

export function buildDefaultFr4Stackup(): Record<string, unknown>;
export function buildRtlCompilePayload(verilogSource: string, topModule?: string, clockPeriodPs?: number): Extract<LivePayload, { kind: 'rtlCompile' }>;
export function buildTpuAccelPayload(opts?: { m?: number; k?: number; n?: number; aVal?: number; bVal?: number; arrayDim?: number; dataflow?: 'output_stationary' | 'weight_stationary' }): Extract<LivePayload, { kind: 'accelPipeline' }>;
export function buildBusFabricPayload(opts?: { name?: string; freqMhz?: number; dataWidthBits?: number }): Extract<LivePayload, { kind: 'busFabricDebug' }>;
export function buildGdbSessionPayload(hexWordsCsv: string, commandsCsv: string): Extract<LivePayload, { kind: 'busFabricDebug' }>;
export function buildPnsRoutePayload(opts?: { boardName?: string; boardWidthMm?: number; boardHeightMm?: number; net?: string; x1Mm?: number; y1Mm?: number; x2Mm?: number; y2Mm?: number; maxVoltageV?: number }): Extract<LivePayload, { kind: 'pnsRoute' }>;
export function buildDrcConstraintsPayload(rulesText: string, traceWidthMm?: number): Extract<LivePayload, { kind: 'drcConstraints' }>;
export function buildQuantumTranspilePayload(qasmSource: string): Extract<LivePayload, { kind: 'quantumTranspile' }>;
export function buildQuantumTrajectoryPayload(qasmSource: string, opts?: { maxFusionQubits?: number; numTrajectories?: number; seed?: number; amplitudeDampingGamma?: number; dephasingProb?: number; depolarizing1q?: number }): Extract<LivePayload, { kind: 'quantumTrajectory' }>;
export function buildQecDemDecodePayload(demText: string, eventsCsv?: string): Extract<LivePayload, { kind: 'qecDemDecode' }>;
export function buildQuantumXebPayload(opts?: { numQubits?: number; depthsCsv?: string; pIncoh?: number; pCoh?: number; seed?: number }): Extract<LivePayload, { kind: 'quantumCalibrationFt' }>;
export function buildAcausalDaePayload(opts?: { name?: string; rOhm?: number; cF?: number; varName?: string; v0?: number; equation?: string; tEndS?: number; dtS?: number; integrator?: 'rk4' | 'bdf1' }): Extract<LivePayload, { kind: 'acausalDaeCompile' }>;
export function buildFmiCoSimPayload(opts?: { modelDescriptionXml?: string; name?: string; rOhm?: number; cF?: number; varName?: string; v0?: number; equation?: string; tEndS?: number; stepSizeS?: number; integrator?: 'rk4' | 'bdf1' }): Extract<LivePayload, { kind: 'fmiCoSim' }>;
export function formatPanelRefusal(engineKind: string, response: LiveResponse | null): string | null;