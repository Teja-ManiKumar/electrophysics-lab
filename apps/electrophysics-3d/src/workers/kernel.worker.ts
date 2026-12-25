// WP-8.1 + v6.0 Phase 3B — Browser WASM kernel worker (runs ep-kernel-wasm off the UI thread).

interface WasmKernelExports {
  memory: WebAssembly.Memory;
  ep_wasm_alloc(len: number): number;
  ep_wasm_free(ptr: number, len: number): void;
  ep_wasm_dispatch(ptr: number, len: number): number;
  ep_wasm_out_ptr(): number;
  ep_wasm_out_len(): number;
  ep_wasm_dispatch_binary?: (ptr: number, len: number) => number;
  ep_wasm_bin_ptr?: () => number;
  ep_wasm_bin_len?: () => number;
}

const encoder = new TextEncoder();
const decoder = new TextDecoder();

let exportsRef: WasmKernelExports | null = null;
let initError: string | null = null;
const canceledJobs = new Set<string>();

function buildDynamicImports(mod: WebAssembly.Module, getMem: () => WebAssembly.Memory | null): WebAssembly.Imports {
  const imports: Record<string, Record<string, WebAssembly.ImportValue>> = {};
  for (const imp of WebAssembly.Module.imports(mod)) {
    if (!imports[imp.module]) imports[imp.module] = {};
    if (imp.kind !== 'function') continue;
    if (imp.name.includes('wbindgen_throw')) {
      imports[imp.module][imp.name] = (ptr: number, len: number) => {
        const mem = getMem();
        const msg = mem ? decoder.decode(new Uint8Array(mem.buffer, ptr, len)) : 'wasm panic';
        throw new Error(msg);
      };
    } else {
      imports[imp.module][imp.name] = () => 0;
    }
  }
  return imports;
}

async function initWasm(wasmUrl: string): Promise<void> {
  if (exportsRef) return;
  const resp = await fetch(wasmUrl);
  if (!resp.ok) {
    throw new Error(`Failed to fetch ep_kernel_wasm.wasm (${resp.status} ${resp.statusText})`);
  }
  const bytes = await resp.arrayBuffer();
  const mod = await WebAssembly.compile(bytes);
  let instanceMem: WebAssembly.Memory | null = null;
  const imports = buildDynamicImports(mod, () => instanceMem);
  const instance = await WebAssembly.instantiate(mod, imports);
  const exp = instance.exports as unknown as WasmKernelExports;
  if (
    !exp.memory ||
    typeof exp.ep_wasm_alloc !== 'function' ||
    typeof exp.ep_wasm_dispatch !== 'function' ||
    typeof exp.ep_wasm_out_ptr !== 'function' ||
    typeof exp.ep_wasm_out_len !== 'function' ||
    typeof exp.ep_wasm_free !== 'function'
  ) {
    throw new Error('ep_kernel_wasm.wasm missing required WP-8.1 C-ABI exports');
  }
  instanceMem = exp.memory;
  exportsRef = exp;
  initError = null;
}

function dispatchSync(requestJson: string): string {
  if (!exportsRef) {
    throw new Error(initError ?? 'ep-kernel-wasm is not initialized');
  }
  const reqBytes = encoder.encode(requestJson);
  const ptr = exportsRef.ep_wasm_alloc(reqBytes.length);
  try {
    new Uint8Array(exportsRef.memory.buffer, ptr, reqBytes.length).set(reqBytes);
    const outLen = exportsRef.ep_wasm_dispatch(ptr, reqBytes.length);
    const outPtr = exportsRef.ep_wasm_out_ptr();
    const actualLen = exportsRef.ep_wasm_out_len();
    const len = Math.min(outLen, actualLen);
    return decoder.decode(new Uint8Array(exportsRef.memory.buffer, outPtr, len));
  } finally {
    exportsRef.ep_wasm_free(ptr, reqBytes.length);
  }
}

function dispatchBinarySync(requestJson: string): ArrayBuffer {
  if (!exportsRef) {
    throw new Error(initError ?? 'ep-kernel-wasm is not initialized');
  }
  if (
    typeof exportsRef.ep_wasm_dispatch_binary !== 'function' ||
    typeof exportsRef.ep_wasm_bin_ptr !== 'function' ||
    typeof exportsRef.ep_wasm_bin_len !== 'function'
  ) {
    throw new Error('ep_kernel_wasm.wasm missing Phase 3A EPWF binary exports');
  }
  const reqBytes = encoder.encode(requestJson);
  const ptr = exportsRef.ep_wasm_alloc(reqBytes.length);
  try {
    new Uint8Array(exportsRef.memory.buffer, ptr, reqBytes.length).set(reqBytes);
    const outLen = exportsRef.ep_wasm_dispatch_binary(ptr, reqBytes.length);
    const outPtr = exportsRef.ep_wasm_bin_ptr();
    const actualLen = exportsRef.ep_wasm_bin_len();
    const len = Math.min(outLen, actualLen);
    if (len === 0) {
      throw new Error('Binary mixed-signal dispatch refused or produced empty EPWF frame');
    }
    const copy = new Uint8Array(len);
    copy.set(new Uint8Array(exportsRef.memory.buffer, outPtr, len));
    return copy.buffer;
  } finally {
    exportsRef.ep_wasm_free(ptr, reqBytes.length);
  }
}

self.onmessage = async (event: MessageEvent) => {
  const msg = event.data as
    | { type: 'init'; id: string; wasmUrl: string }
    | { type: 'dispatch'; id: string; requestJson: string }
    | { type: 'dispatchBinary'; id: string; requestJson: string }
    | { type: 'cancelJob'; jobId: string };

  if (msg.type === 'cancelJob') {
    canceledJobs.add(msg.jobId);
    (self as unknown as Worker).postMessage({
      type: 'jobProgress',
      jobId: msg.jobId,
      progress01: 0,
      status: 'canceled',
    });
    return;
  }

  if (msg.type === 'init') {
    try {
      await initWasm(msg.wasmUrl);
      (self as unknown as Worker).postMessage({ type: 'initResult', id: msg.id, ok: true });
    } catch (err) {
      initError = err instanceof Error ? err.message : String(err);
      (self as unknown as Worker).postMessage({ type: 'initResult', id: msg.id, ok: false, error: initError });
    }
    return;
  }

  if (msg.type === 'dispatch') {
    if (canceledJobs.delete(msg.id)) {
      const canceledJson = JSON.stringify({
        admitted: false,
        status: 'canceled',
        reason: `job ${msg.id} canceled before execution`,
      });
      (self as unknown as Worker).postMessage({ type: 'dispatchResult', id: msg.id, ok: true, responseJson: canceledJson });
      return;
    }
    try {
      (self as unknown as Worker).postMessage({ type: 'jobProgress', jobId: msg.id, progress01: 0.1, status: 'running' });
      const responseJson = dispatchSync(msg.requestJson);
      (self as unknown as Worker).postMessage({ type: 'jobProgress', jobId: msg.id, progress01: 1.0, status: 'completed' });
      (self as unknown as Worker).postMessage({ type: 'dispatchResult', id: msg.id, ok: true, responseJson });
    } catch (err) {
      const error = err instanceof Error ? err.message : String(err);
      (self as unknown as Worker).postMessage({ type: 'dispatchResult', id: msg.id, ok: false, error });
    }
    return;
  }

  if (msg.type === 'dispatchBinary') {
    try {
      const buffer = dispatchBinarySync(msg.requestJson);
      (self as unknown as Worker).postMessage(
        { type: 'dispatchBinaryResult', id: msg.id, ok: true, buffer },
        [buffer],
      );
    } catch (err) {
      const error = err instanceof Error ? err.message : String(err);
      (self as unknown as Worker).postMessage({ type: 'dispatchBinaryResult', id: msg.id, ok: false, error });
    }
  }
};