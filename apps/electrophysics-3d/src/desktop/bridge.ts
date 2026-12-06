import {
  KERNEL_PROTOCOL_VERSION,
  type AdmissionStatus,
  type DesktopRuntime,
  type ArduinoCompileResult,
  type FileDialogOptions,
  type FileDialogResult,
  type PingResponse,
  type ProjectFileReadResult,
  type ProjectFileWriteResult,
  type SolveOutcome,
  type SolveRequest,
  type VersionInfo,
} from './contracts.js';

export * from './contracts.js';

interface TauriGlobalApi {
  core?: { invoke?: (cmd: string, args?: Record<string, unknown>) => Promise<unknown> };
}

interface ScopeWithTauri {
  __TAURI_INTERNALS__?: { invoke?: (cmd: string, args?: Record<string, unknown>) => Promise<unknown> };
  __TAURI__?: TauriGlobalApi;
}

function invokeFn(scope: unknown): ((cmd: string, args?: Record<string, unknown>) => Promise<unknown>) | null {
  if (!scope || typeof scope !== 'object') return null;
  const s = scope as ScopeWithTauri;
  if (s.__TAURI_INTERNALS__ && typeof s.__TAURI_INTERNALS__.invoke === 'function') {
    return (cmd, args) => s.__TAURI_INTERNALS__!.invoke!(cmd, args);
  }
  if (s.__TAURI__?.core && typeof s.__TAURI__!.core!.invoke === 'function') {
    return (cmd, args) => s.__TAURI__!.core!.invoke!(cmd, args);
  }
  return null;
}

export interface DesktopBridge {
  readonly mode: DesktopRuntime;
  isDesktop(): boolean;
  ping(echo?: string): Promise<PingResponse>;
  version(): Promise<VersionInfo>;
  admissionStatus(): Promise<AdmissionStatus>;
  solve(request: SolveRequest): Promise<SolveOutcome>;
  dispatch(requestJson: string): Promise<string>;
  openNativeFileDialog(options?: FileDialogOptions): Promise<FileDialogResult>;
  writeProjectFile(path: string, contents: string): Promise<ProjectFileWriteResult>;
  readProjectFile(path: string): Promise<ProjectFileReadResult>;
  compileArduinoSketch(source: string): Promise<ArduinoCompileResult>;
}

const BROWSER_DEGRADATION_REASON =
  'browser mode: native desktop shell not detected — IPC surface unavailable (browser path uses ep-kernel-wasm)';

export function createDesktopBridge(scope: unknown = globalThis): DesktopBridge {
  const invoke = invokeFn(scope);
  const mode: DesktopRuntime = invoke ? 'tauri-desktop' : 'browser';

  const call = <T>(cmd: string, args?: Record<string, unknown>): Promise<T> => {
    if (!invoke) return Promise.reject(new Error(BROWSER_DEGRADATION_REASON));
    return invoke(cmd, args) as Promise<T>;
  };

  return {
    mode,
    isDesktop: () => mode === 'tauri-desktop',

    async ping(echo?: string): Promise<PingResponse> {
      if (!invoke) {
        return { pong: false, echo: echo ?? null, tsUnixMs: Date.now(), runtime: 'browser' };
      }
      try {
        const res = await call<PingResponse>('ping', { echo: echo ?? null });
        return { ...res, runtime: 'tauri-desktop' };
      } catch (err) {
        return {
          pong: false,
          echo: echo ?? null,
          tsUnixMs: Date.now(),
          runtime: 'tauri-desktop',
          error: err instanceof Error ? err.message : String(err),
        };
      }
    },

    async version(): Promise<VersionInfo> {
      if (!invoke) {
        return {
          appName: null,
          appVersion: null,
          tauriVersion: null,
          os: null,
          arch: null,
          family: null,
          webviewRuntime: null,
          kernelAttached: false,
          kernelProtocol: null,
          mode: 'browser',
        };
      }
      const res = await call<Omit<VersionInfo, 'mode'>>('version');
      return { ...res, mode: 'tauri-desktop' };
    },

    async admissionStatus(): Promise<AdmissionStatus> {
      if (!invoke) {
        return {
          admitted: false,
          mode: 'browser',
          reason: BROWSER_DEGRADATION_REASON,
          budgets: null,
          budgetSource: null,
          available: false,
        };
      }
      const res = await call<Omit<AdmissionStatus, 'available'>>('admission_status');
      return { ...res, available: true };
    },

    async solve(request: SolveRequest): Promise<SolveOutcome> {
      if (!invoke) {
        return {
          admitted: false,
          reason:
            'browser mode: kernel IPC unavailable — use kernelClient (ep-kernel-wasm); the native IPC channel exists only in the desktop shell',
          frame: null,
        };
      }
      return call<SolveOutcome>('kernel_solve', { request });
    },

    async dispatch(requestJson: string): Promise<string> {
      if (!invoke) {
        return JSON.stringify({
          version: KERNEL_PROTOCOL_VERSION,
          requestId: '',
          workspaceId: '',
          backend: 'browser',
          admitted: false,
          reason: BROWSER_DEGRADATION_REASON,
          referenceVerified: false,
          provenance: { badge: 'SIMULATED_PHYSICS_MODEL', solver: 'browser-unavailable' },
          frame: null,
          data: null,
        });
      }
      return call<string>('kernel_dispatch', { requestJson });
    },

    async openNativeFileDialog(options?: FileDialogOptions): Promise<FileDialogResult> {
      if (!invoke) {
        return {
          available: false,
          accepted: false,
          path: null,
          cancelled: true,
          reason: BROWSER_DEGRADATION_REASON,
        };
      }
      const res = await call<Omit<FileDialogResult, 'available'>>('native_file_dialog', {
        options: options ?? {},
      });
      return { ...res, available: true };
    },

    async writeProjectFile(filePath: string, contents: string): Promise<ProjectFileWriteResult> {
      if (!invoke) {
        return {
          available: false,
          ok: false,
          path: null,
          bytes: 0,
          reason: BROWSER_DEGRADATION_REASON,
        };
      }
      const res = await call<Omit<ProjectFileWriteResult, 'available'>>('write_project_file', {
        path: filePath,
        contents,
      });
      return { ...res, available: true };
    },

    async readProjectFile(filePath: string): Promise<ProjectFileReadResult> {
      if (!invoke) {
        return {
          available: false,
          ok: false,
          name: '',
          text: '',
          bytes: 0,
          reason: BROWSER_DEGRADATION_REASON,
        };
      }
      const res = await call<Omit<ProjectFileReadResult, 'available'>>('read_project_file', {
        path: filePath,
      });
      return { ...res, available: true };
    },

    async compileArduinoSketch(source: string): Promise<ArduinoCompileResult> {
      if (!invoke) {
        return {
          available: false,
          ok: false,
          toolchain: 'none',
          intelHex: null,
          reason: BROWSER_DEGRADATION_REASON,
          diagnostics: [],
        };
      }
      const res = await call<Omit<ArduinoCompileResult, 'available'>>('compile_arduino_sketch', {
        source,
      });
      return { ...res, available: true };
    },
  };
}

export const desktopBridge: DesktopBridge = createDesktopBridge();
