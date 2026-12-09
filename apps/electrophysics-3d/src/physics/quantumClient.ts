// Main-thread client for the quantum worker and WP-8.1 / WP-8.4 live Rust/WASM kernel requests.
import { kernelClient, type LiveResponse } from '../desktop/kernelClient.js';

export type QuantumModality = 'fridge' | 'mzi' | 'tweezer';

export interface BlochState {
  x: number;
  y: number;
  z: number;
  purity: number;
}

export interface BreakthroughBundle {
  sha256?: string;
  format: string;
  kind: string;
  badge: string;
  seed: number;
  initialFidelity: number;
  optimizedFidelity: number;
  optimizedParams: Record<string, number>;
  iterations: number;
  noise: Record<string, number>;
  citation: string;
  generatedAt: string;
}

export interface QasmStudioRequest {
  qasm: string;
  seed: number;
  readoutFidelity: number;
  modality: QuantumModality;
}

export interface HybridStudioRequest {
  program: 'feedback' | 'bell' | 'ghz';
  nQubits: number;
  clockMhz: number;
  drivePowerW: number;
  seed: number;
  readoutFidelity: number;
  modality: QuantumModality;
}

export interface QecStudioRequest {
  code: 'bitflip' | 'surface' | 'rotated_surface' | 'surface_frame';
  distance: number;
  nQubits: number;
  decoder: 'mwpm' | 'union_find' | 'lookup';
  p: number;
  trials: number;
  seed: number;
  modality: QuantumModality;
}

export interface MpsStudioRequest {
  nQubits: number;
  chiMax: number;
  circuit: 'ghz' | 'random' | 'product';
  layers: number;
  seed: number;
  modality: QuantumModality;
  stepDelayMs?: number;
}

export interface MpsProgressUpdate {
  jobId: number;
  status: 'running' | 'completed' | 'cancelled' | 'refused';
  completedSteps: number;
  totalSteps: number;
  response: LiveResponse | null;
}

export interface StudioDispatchResult {
  modality: QuantumModality;
  response: LiveResponse;
  cancelled?: boolean;
}

type StateFn = (s: { bloch: BlochState[]; gateFidelity: number | null }) => void;
type ProgressFn = (k: number, total: number, error: number) => void;
type DoneFn = (bundle: BreakthroughBundle) => void;
type QecFn = (curve: Array<{ p: number; logical: number }>, bitflip: Array<{ p: number; logical: number }>) => void;

class QuantumClient {
  private worker: Worker | null = null;
  private stateFns = new Set<StateFn>();
  private progressFns = new Set<ProgressFn>();
  private doneFns = new Set<DoneFn>();
  private qecFns = new Set<QecFn>();
  private mpsJobSeq = 0;
  private activeMpsJobId: number | null = null;
  private mpsCancelledJobs = new Set<number>();

  ensure(): Worker {
    if (!this.worker) {
      this.worker = new Worker(new URL('../workers/quantum.worker.ts', import.meta.url), { type: 'module' });
      this.worker.onmessage = (e: MessageEvent) => {
        const msg = e.data;
        if (msg.type === 'state') {
          for (const fn of this.stateFns) fn({ bloch: msg.bloch, gateFidelity: msg.gateFidelity });
        } else if (msg.type === 'experimentProgress') {
          for (const fn of this.progressFns) fn(msg.k, msg.total, msg.error);
        } else if (msg.type === 'experimentDone') {
          for (const fn of this.doneFns) fn(msg.bundle);
        } else if (msg.type === 'qecResult') {
          for (const fn of this.qecFns) fn(msg.curve, msg.bitflip);
        }
      };
    }
    return this.worker;
  }

  onState(fn: StateFn): () => void {
    this.stateFns.add(fn);
    return () => this.stateFns.delete(fn);
  }

  onProgress(fn: ProgressFn): () => void {
    this.progressFns.add(fn);
    return () => this.progressFns.delete(fn);
  }

  onDone(fn: DoneFn): () => void {
    this.doneFns.add(fn);
    return () => this.doneFns.delete(fn);
  }

  onQec(fn: QecFn): () => void {
    this.qecFns.add(fn);
    return () => this.qecFns.delete(fn);
  }

  setParams(patch: Record<string, unknown>): void {
    this.ensure().postMessage({ type: 'params', patch });
  }

  applyPulse(): void {
    this.ensure().postMessage({ type: 'applyPulse' });
    void kernelClient.dispatch('quantum', {
      kind: 'quantumQasm',
      qasm: 'OPENQASM 2.0;\nqreg q[2];\ncreg c[2];\nh q[0];\ncx q[0], q[1];\nmeasure q[0] -> c[0];\nmeasure q[1] -> c[1];',
      seed: 7,
      readoutFidelity: 0.99,
    });
  }

  reset(): void {
    this.ensure().postMessage({ type: 'reset' });
  }

  runExperiment(): void {
    this.ensure().postMessage({ type: 'experiment' });
  }

  runQecSweep(): void {
    this.ensure().postMessage({ type: 'qecSweep' });
  }

  runPhotonicCheck(): void {
    this.ensure().postMessage({ type: 'photonicCheck' });
  }

  /** WP-8.4: Execute OpenQASM 2.0/3.0 + DRAG pulse program via ep-quantum::qasm. */
  async runQasmStudio(req: QasmStudioRequest): Promise<StudioDispatchResult> {
    const response = await kernelClient.dispatch('quantum', {
      kind: 'quantumQasm',
      qasm: req.qasm,
      seed: req.seed,
      readoutFidelity: req.readoutFidelity,
    });
    return { modality: req.modality, response };
  }

  /** WP-8.4: Execute hybrid RV32IM measurement feedback + cryo heat coupling via ep-quantum::hybrid. */
  async runHybridStudio(req: HybridStudioRequest): Promise<StudioDispatchResult> {
    const response = await kernelClient.dispatch('quantum', {
      kind: 'quantumHybrid',
      program: req.program,
      nQubits: req.nQubits,
      clockMhz: req.clockMhz,
      drivePowerW: req.drivePowerW,
      seed: req.seed,
      readoutFidelity: req.readoutFidelity,
    });
    return { modality: req.modality, response };
  }

  /** WP-8.4: Execute 500-qubit Pauli-frame & rotated surface-code QEC via ep-quantum::qec. */
  async runQecStudio(req: QecStudioRequest): Promise<StudioDispatchResult> {
    const response = await kernelClient.dispatch('quantum', {
      kind: 'quantumQec',
      code: req.code,
      distance: req.distance,
      nQubits: req.nQubits,
      decoder: req.decoder,
      p: req.p,
      trials: req.trials,
      seed: req.seed,
    });
    return { modality: req.modality, response };
  }

  /** Cancel any in-flight offline MPS job so obsolete updates are dropped. */
  cancelMps(): boolean {
    if (this.activeMpsJobId === null) return false;
    this.mpsCancelledJobs.add(this.activeMpsJobId);
    this.activeMpsJobId = null;
    return true;
  }

  /** WP-8.4: Run bounded offline MPS with explicit admission, step progress, and cancellation. */
  async runMpsOffline(
    req: MpsStudioRequest,
    onProgress?: (update: MpsProgressUpdate) => void,
  ): Promise<StudioDispatchResult> {
    // Supersede any prior job automatically.
    if (this.activeMpsJobId !== null) {
      this.mpsCancelledJobs.add(this.activeMpsJobId);
    }
    const jobId = ++this.mpsJobSeq;
    this.activeMpsJobId = jobId;
    const totalSteps = Math.max(1, Math.min(8, Math.floor(req.layers || 1)));
    const delayMs = req.stepDelayMs ?? (totalSteps >= 6 ? 120 : totalSteps > 1 ? 35 : 0);

    let lastResponse: LiveResponse | null = null;
    onProgress?.({ jobId, status: 'running', completedSteps: 0, totalSteps, response: null });

    for (let step = 1; step <= totalSteps; step++) {
      if (this.mpsCancelledJobs.has(jobId) || this.activeMpsJobId !== jobId) {
        onProgress?.({ jobId, status: 'cancelled', completedSteps: step - 1, totalSteps, response: lastResponse });
        return {
          modality: req.modality,
          cancelled: true,
          response:
            lastResponse ?? {
              version: 'ep-kernel/live/1',
              requestId: `mps-cancelled-${jobId}`,
              workspaceId: 'quantum',
              backend: kernelClient.getStatus().backend,
              admitted: false,
              reason: 'Offline MPS job cancelled by user',
              referenceVerified: kernelClient.getStatus().referenceVerified,
              provenance: { badge: 'SIMULATED_PHYSICS_MODEL', solver: 'ep-quantum::MpsSim (cancelled)' },
              frame: null,
              data: null,
            },
        };
      }

      const resp = await kernelClient.dispatch('quantum', {
        kind: 'quantumMps',
        nQubits: req.nQubits,
        chiMax: req.chiMax,
        circuit: req.circuit,
        layers: step,
        seed: req.seed,
      });

      if (this.mpsCancelledJobs.has(jobId) || this.activeMpsJobId !== jobId) {
        onProgress?.({ jobId, status: 'cancelled', completedSteps: step - 1, totalSteps, response: lastResponse });
        return { modality: req.modality, cancelled: true, response: resp };
      }

      lastResponse = resp;
      if (!resp.admitted) {
        this.activeMpsJobId = null;
        onProgress?.({ jobId, status: 'refused', completedSteps: step - 1, totalSteps, response: resp });
        return { modality: req.modality, response: resp };
      }

      const done = step === totalSteps;
      onProgress?.({
        jobId,
        status: done ? 'completed' : 'running',
        completedSteps: step,
        totalSteps,
        response: resp,
      });

      if (!done && delayMs > 0) {
        await new Promise((resolve) => setTimeout(resolve, delayMs));
      }
    }

    if (this.activeMpsJobId === jobId) {
      this.activeMpsJobId = null;
    }
    return { modality: req.modality, response: lastResponse! };
  }
}

export const quantumClient = new QuantumClient();
