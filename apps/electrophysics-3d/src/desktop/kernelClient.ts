export type { KernelStatus, LivePayload, LiveResponse } from './contracts.js';
import { decodeEpwf, EPWF_VERSION, type EpwfDecoded } from './binaryFrame.js';
import { desktopBridge, type DesktopBridge } from './bridge.js';
import {
  KERNEL_PROTOCOL_VERSION,
  type KernelAdmissionRequest,
  type KernelStatus,
  type LivePayload,
  type LiveRequest,
  type LiveResponse,
} from './contracts.js';

export interface JobProgressEvent {
  jobId: string;
  progress01: number;
  status: 'running' | 'completed' | 'canceled' | 'failed';
}

type Listener = (status: KernelStatus) => void;
type ProgressListener = (event: JobProgressEvent) => void;

export interface KernelClient {
  init(): Promise<KernelStatus>;
  dispatch(workspaceId: string, payload: LivePayload): Promise<LiveResponse>;
  checkAdmission(workspaceId: string, request: KernelAdmissionRequest): Promise<LiveResponse>;
  solveDivider(workspaceId: string, vdd: number, r1?: number, r2?: number): Promise<LiveResponse>;
  dispatchMixedBinary(workspaceId: string, payload: Extract<LivePayload, { kind: 'mixedSignalRun' }>): Promise<EpwfDecoded>;
  cancelWorkspace(workspaceId: string): void;
  cancelJob(jobId: string): void;
  subscribeJobProgress(fn: ProgressListener): () => void;
  getStatus(): KernelStatus;
  subscribe(fn: Listener): () => void;
}

function makeFailedResponse(req: LiveRequest, backend: string, reason: string): LiveResponse {
  return {
    version: KERNEL_PROTOCOL_VERSION,
    requestId: req.requestId,
    workspaceId: req.workspaceId,
    backend,
    admitted: false,
    reason,
    referenceVerified: false,
    provenance: { badge: 'SIMULATED_PHYSICS_MODEL', solver: `ep-kernel/${backend} (error)` },
    frame: null,
    data: null,
  };
}

export function createKernelClient(bridge: DesktopBridge = desktopBridge): KernelClient {
  let seq = 0;
  let worker: Worker | null = null;
  let initPromise: Promise<KernelStatus> | null = null;
  const pending = new Map<string, { resolve: (json: string) => void; reject: (err: Error) => void }>();
  const pendingBin = new Map<string, { resolve: (buf: ArrayBuffer) => void; reject: (err: Error) => void }>();
  const latestWorkspaceSeq = new Map<string, number>();
  const listeners = new Set<Listener>();
  const progressListeners = new Set<ProgressListener>();

  let status: KernelStatus = {
    backend: 'starting',
    state: 'starting',
    label: 'KERNEL: STARTING',
    referenceVerified: false,
    lastRequestId: null,
    lastWorkspaceId: null,
    lastRefusalReason: null,
    lastFrame: null,
    lastResponse: null,
    error: null,
  };

  const emit = (patch: Partial<KernelStatus>) => {
    status = { ...status, ...patch };
    for (const fn of listeners) fn(status);
  };

  function ensureWorker(): Worker {
    if (worker) return worker;
    worker = new Worker(new URL('../workers/kernel.worker.ts', import.meta.url), { type: 'module' });
    worker.onmessage = (e: MessageEvent) => {
      const msg = e.data as {
        type: string;
        id: string;
        jobId?: string;
        progress01?: number;
        status?: JobProgressEvent['status'];
        ok: boolean;
        responseJson?: string;
        buffer?: ArrayBuffer;
        error?: string;
      };
      if (msg.type === 'jobProgress' && msg.jobId && msg.status) {
        const ev: JobProgressEvent = {
          jobId: msg.jobId,
          progress01: msg.progress01 ?? 0,
          status: msg.status,
        };
        for (const fn of progressListeners) fn(ev);
        return;
      }
      if (msg.type === 'dispatchBinaryResult') {
        const pb = pendingBin.get(msg.id);
        if (!pb) return;
        pendingBin.delete(msg.id);
        if (msg.ok && msg.buffer) pb.resolve(msg.buffer);
        else pb.reject(new Error(msg.error ?? 'WASM binary worker error'));
        return;
      }
      const p = pending.get(msg.id);
      if (!p) return;
      pending.delete(msg.id);
      if (msg.ok) p.resolve(msg.responseJson ?? '');
      else p.reject(new Error(msg.error ?? 'WASM worker error'));
    };
    worker.onerror = (ev) => {
      const err = new Error(ev.message || 'WASM kernel worker crashed');
      for (const [, p] of pending) p.reject(err);
      pending.clear();
      for (const [, pb] of pendingBin) pb.reject(err);
      pendingBin.clear();
      emit({ backend: 'error', state: 'error', label: 'KERNEL: ERROR', error: err.message });
    };
    return worker;
  }

  async function init(): Promise<KernelStatus> {
    if (initPromise) return initPromise;
    initPromise = (async () => {
      try {
        if (bridge.isDesktop()) {
          const ver = await bridge.version();
          if (!ver.kernelAttached) {
            throw new Error('Native Tauri shell reported kernelAttached=false');
          }
          const req: LiveRequest = {
            version: KERNEL_PROTOCOL_VERSION,
            requestId: `init-${++seq}`,
            workspaceId: 'quantum',
            payload: { kind: 'idle' },
          };
          const raw = await bridge.dispatch(JSON.stringify(req));
          const parsed = JSON.parse(raw) as LiveResponse;
          if (!parsed.admitted || !parsed.referenceVerified) {
            throw new Error(parsed.reason ?? 'Native kernel idle probe failed');
          }
          emit({
            backend: 'native-rust',
            state: 'ready',
            label: 'KERNEL: NATIVE RUST',
            referenceVerified: parsed.referenceVerified,
            lastRequestId: parsed.requestId,
            lastWorkspaceId: parsed.workspaceId,
            lastFrame: parsed.frame,
            lastResponse: parsed,
            error: null,
          });
          return status;
        }

        // Browser / Playwright mode -> ep-kernel-wasm in a dedicated Worker.
        const w = ensureWorker();
        const wasmUrl = new URL('/wasm/ep_kernel_wasm.wasm', globalThis.location?.origin ?? 'http://localhost:3001').href;
        const initId = `wasm-init-${++seq}`;
        await new Promise<void>((resolve, reject) => {
          pending.set(initId, { resolve: () => resolve(), reject });
          w.postMessage({ type: 'init', id: initId, wasmUrl });
        });
        const req: LiveRequest = {
          version: KERNEL_PROTOCOL_VERSION,
          requestId: `init-${++seq}`,
          workspaceId: 'quantum',
          payload: { kind: 'idle' },
        };
        const raw = await dispatchRawWasm(JSON.stringify(req));
        const parsed = JSON.parse(raw) as LiveResponse;
        if (!parsed.admitted || !parsed.referenceVerified) {
          throw new Error(parsed.reason ?? 'WASM kernel idle probe failed');
        }
        emit({
          backend: 'wasm',
          state: 'ready',
          label: 'KERNEL: WASM',
          referenceVerified: parsed.referenceVerified,
          lastRequestId: parsed.requestId,
          lastWorkspaceId: parsed.workspaceId,
          lastFrame: parsed.frame,
          lastResponse: parsed,
          error: null,
        });
        return status;
      } catch (err) {
        const message = err instanceof Error ? err.message : String(err);
        emit({
          backend: 'error',
          state: 'error',
          label: 'KERNEL: ERROR',
          referenceVerified: false,
          error: message,
          lastRefusalReason: message,
        });
        return status;
      }
    })();
    return initPromise;
  }

  function dispatchRawWasm(requestJson: string): Promise<string> {
    const w = ensureWorker();
    const id = `wasm-call-${++seq}`;
    return new Promise<string>((resolve, reject) => {
      pending.set(id, { resolve, reject });
      w.postMessage({ type: 'dispatch', id, requestJson });
    });
  }

  function dispatchRawWasmBinary(requestJson: string): Promise<ArrayBuffer> {
    const w = ensureWorker();
    const id = `wasm-bin-${++seq}`;
    return new Promise<ArrayBuffer>((resolve, reject) => {
      pendingBin.set(id, { resolve, reject });
      w.postMessage({ type: 'dispatchBinary', id, requestJson });
    });
  }

  async function dispatchMixedBinary(
    workspaceId: string,
    payload: Extract<LivePayload, { kind: 'mixedSignalRun' }>,
  ): Promise<EpwfDecoded> {
    const cur = await init();
    if (cur.backend === 'wasm') {
      const buf = await dispatchRawWasmBinary(JSON.stringify({ payload }));
      return decodeEpwf(buf);
    }
    const resp = await dispatch(workspaceId, payload);
    if (!resp.admitted || !resp.data) {
      throw new Error(resp.reason ?? 'mixedSignalRun refused');
    }
    const samples = (resp.data.samples as Array<{
      time_ps: number;
      node_voltages: number[];
      dac_currents_a: number[];
    }>) ?? [];
    const nSamples = samples.length;
    const nNodes = nSamples > 0 ? samples[0].node_voltages.length : 0;
    const nDacs = nSamples > 0 ? samples[0].dac_currents_a.length : 0;
    const numChannels = nNodes + nDacs;
    const timestampsPs = new Float64Array(nSamples);
    const channels: Float32Array[] = Array.from({ length: numChannels }, () => new Float32Array(nSamples));
    for (let i = 0; i < nSamples; i += 1) {
      timestampsPs[i] = samples[i].time_ps;
      for (let n = 0; n < nNodes; n += 1) channels[n][i] = samples[i].node_voltages[n];
      for (let d = 0; d < nDacs; d += 1) channels[nNodes + d][i] = samples[i].dac_currents_a[d];
    }
    return { version: EPWF_VERSION, numChannels, numSamples: nSamples, timestampsPs, channels };
  }

  async function dispatch(workspaceId: string, payload: LivePayload): Promise<LiveResponse> {
    const cur = await init();
    const mySeq = ++seq;
    latestWorkspaceSeq.set(workspaceId, mySeq);
    const req: LiveRequest = {
      version: KERNEL_PROTOCOL_VERSION,
      requestId: `${workspaceId}-${mySeq}`,
      workspaceId,
      payload,
    };

    if (cur.backend === 'error' || cur.backend === 'starting') {
      return makeFailedResponse(req, cur.backend, cur.error ?? 'Kernel not ready');
    }

    try {
      const raw =
        cur.backend === 'native-rust'
          ? await bridge.dispatch(JSON.stringify(req))
          : await dispatchRawWasm(JSON.stringify(req));
      const resp = JSON.parse(raw) as LiveResponse;

      // Drop stale responses for the same workspace so out-of-order frames never regress live UI.
      if ((latestWorkspaceSeq.get(workspaceId) ?? 0) > mySeq) {
        return resp;
      }

      if (resp.admitted) {
        emit({
          state: 'ready',
          referenceVerified: resp.referenceVerified,
          lastRequestId: resp.requestId,
          lastWorkspaceId: resp.workspaceId,
          lastFrame: resp.frame ?? status.lastFrame,
          lastResponse: resp,
          lastRefusalReason: null,
        });
      } else {
        emit({
          state: 'refused',
          lastRequestId: resp.requestId,
          lastWorkspaceId: resp.workspaceId,
          lastRefusalReason: resp.reason ?? 'Request refused by kernel admission',
          lastResponse: resp,
        });
      }
      return resp;
    } catch (err) {
      const reason = err instanceof Error ? err.message : String(err);
      const failed = makeFailedResponse(req, cur.backend, reason);
      emit({
        state: 'error',
        error: reason,
        lastRefusalReason: reason,
        lastResponse: failed,
      });
      return failed;
    }
  }

  return {
    init,
    dispatch,
    checkAdmission(workspaceId, request) {
      return dispatch(workspaceId, { kind: 'admissionCheck', request });
    },
    solveDivider(workspaceId, vdd, r1 = 1000, r2 = 1000) {
      return dispatch(workspaceId, {
        kind: 'circuitDc',
        nodes: ['gnd', 'vdd', 'mid'],
        elements: [
          { kind: 'vSource', a: 'vdd', b: 'gnd', v: vdd, label: 'VDD' },
          { kind: 'resistor', a: 'vdd', b: 'mid', r: r1, label: 'R1' },
          { kind: 'resistor', a: 'mid', b: 'gnd', r: r2, label: 'R2' },
        ],
      });
    },
    dispatchMixedBinary,
    cancelWorkspace(workspaceId: string) {
      latestWorkspaceSeq.set(workspaceId, ++seq);
    },
    cancelJob(jobId: string) {
      if (worker) {
        worker.postMessage({ type: 'cancelJob', jobId });
      }
    },
    subscribeJobProgress(fn: ProgressListener) {
      progressListeners.add(fn);
      return () => { progressListeners.delete(fn); };
    },
    getStatus: () => status,
    subscribe(fn: Listener) {
      listeners.add(fn);
      return () => { listeners.delete(fn); };
    },
  };
}

export const kernelClient: KernelClient = createKernelClient();
