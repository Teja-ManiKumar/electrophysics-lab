export { createDesktopBridge, desktopBridge, type DesktopBridge } from './bridge.js';
export { createKernelClient, kernelClient, type KernelClient } from './kernelClient.js';
export {
  KERNEL_PROTOCOL_VERSION,
  type AdmissionBudgets,
  type AdmissionStatus,
  type CircuitElementInput,
  type DesktopRuntime,
  type FileDialogOptions,
  type FileDialogResult,
  type KernelAdmissionRequest,
  type KernelBackendKind,
  type KernelStatus,
  type LivePayload,
  type LiveRequest,
  type LiveResponse,
  type PingResponse,
  type SolveOutcome,
  type SolveRequest,
  type SolverFrame,
  type SolverFrameCircuit,
  type SolveWorkload,
  type VersionInfo,
} from './contracts.js';
