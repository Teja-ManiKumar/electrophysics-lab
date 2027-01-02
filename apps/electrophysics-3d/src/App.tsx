import { CadMenuBar } from './ui/cad/CadMenuBar.js';
import { CommandPalette } from './ui/cad/CommandPalette.js';
import { CadToolRail } from './ui/cad/CadToolRail.js';
import { FreeformScratchpadPanel } from './ui/cad/FreeformScratchpadPanel.js';
import { MultiScaleBreadcrumbBar } from './ui/cad/MultiScaleBreadcrumbBar.js';
import { transitionScaleLevel, stepScaleDown, stepScaleUp, getScaleDescriptor, type ScaleLevel, type ScaleBranch, type DeviceTrack } from './bays/cad/multiScaleDrilldownModel.mjs';
import { isScratchpadWorkspace, createScratchpadComponent, placeScratchpadComponent, connectScratchpadWire, deleteScratchpadComponent, updateScratchpadComponent, createEmptyScratchpadMap, getCatalogForWorkspace } from './bays/cad/freeformScratchpadModel.mjs';
import { BundleExporter } from './ui/cad/BundleExporter.js';
import { ThermalLegend } from './ui/cad/ThermalLegend.js';
import { boardToolBridge } from './bays/board/boardToolBridge.js';
import { LiveStatusTelemetry } from './engine/liveTelemetry.js';
import React, { Suspense, lazy, useEffect, useRef, useState, useSyncExternalStore } from 'react';
import * as THREE from 'three';
import { createRenderer, createQualityGovernor, type QualityLevel, type RendererBundle } from './engine/renderer.js';
import { CameraRig } from './engine/cameraRig.js';
import { LabWorld, WORKSPACES, type WorkspaceId } from './world.js';
import { worldRef } from './worldRef.js';
import { store, flashToast, commitWithToast, type LabState } from './state/store.js';
import { kernelClient, type KernelStatus } from './desktop/kernelClient.js';
import {
  buildEplabProject,
  validateEplabProject,
  snapshotFromState,
  wiresFromSandboxGroup,
  downloadProjectFile,
  readProjectFileViaInput,
  saveProjectViaDesktop,
  openProjectViaDesktop,
  saveAutosave,
  restoreAutosave,
  loadAutosaveRaw,
  clearAutosave,
  defaultProjectName,
} from './state/project.js';
import { desktopBridge } from './desktop/index.js';
import { verifyReferenceIntegrity, REFERENCE } from './data/reference.js';
import { physicsClient, type PhysicsSnapshot, type ForensicReport, type ProposedFix, type FaultFx } from './physics/physicsClient.js';
import { quantumClient, type BlochState, type BreakthroughBundle } from './physics/quantumClient.js';
import { createAcademyProgress } from './academy/progress.js';
import { getRadixSpec, simulateLogicCircuit } from './ui/logic/logicEngine.js';
import { historyManager, makePlaceComponent, makeDeleteComponent, makeRouteWire, makeSetParam, committedHeadSnapshot } from './state/history.js';

const AcademyDrawer = lazy(() => import('./ui/academy/AcademyDrawer.js').then((m) => ({ default: m.AcademyDrawer })));
const LibraryOverlay = lazy(() => import('./ui/LibraryOverlay.js').then((m) => ({ default: m.LibraryOverlay })));
const LogicStudio = lazy(() => import('./ui/logic/LogicStudio.js').then((m) => ({ default: m.LogicStudio })));
const BoardStudio = lazy(() => import('./ui/board/BoardStudio.js').then((m) => ({ default: m.BoardStudio })));
const InspectorPanels = lazy(() => import('./ui/InspectorPanels.js').then((m) => ({ default: m.InspectorPanels })));
const BottomDock = lazy(() => import('./ui/cad/BottomDock.js').then((m) => ({ default: m.BottomDock })));
import { ViewCube } from './ui/cad/ViewCube.js';
import { RecorderControl, type RecorderRenderHook } from './ui/cad/RecorderControl.js';
import { AdmissionBanner } from './ui/cad/AdmissionBanner.js';
import { admitAndSurface, ADMISSION_BUDGETS, admissionSurfaceApi } from './ui/cad/admissionSurface.mjs';
import { createTelemetryHistory, sampleFrameStore, TELEMETRY_SAMPLE_MS } from './ui/cad/telemetryScope.mjs';
import { logicSurfaceApi } from './ui/cad/logicStream.mjs';

function useLabState() {
  return useSyncExternalStore(
    (fn) => store.subscribe(fn),
    () => store.get()
  );
}

const TOOLBAR_H = 40;

/**
 * WP-1.6 — instrument-dock mount hook: starts the zero-allocation
 * solver-frame telemetry sampler, routes real over-budget workloads to the
 * admission-refusal surface (frame boundary + quantum stream), and exposes
 * the typed WP-1.6 surfaces on `window.__lab` for the e2e suite (same
 * pattern as `window.__lab.physicsClient`).
 */
function useWP16Instruments(): void {
  useEffect(() => {
    const telemetry = createTelemetryHistory();
    const sampler = setInterval(() => sampleFrameStore(telemetry), TELEMETRY_SAMPLE_MS);
    // Frame-boundary admission checks: a snapshot whose node/voltage-source
    // tables exceed the §2.3 interactive budgets is being refused at the
    // frame boundary — surface it honestly (never silently dropped).
    const unsubSnap = physicsClient.onSnapshot((s) => {
      const nodes = Object.keys(s.nodes ?? {}).length;
      if (nodes > ADMISSION_BUDGETS.mnaMaxNodes) {
        admitAndSurface({ domain: 'mna', nodes });
      }
    });
    const unsubQuantum = quantumClient.onState(({ bloch }) => {
      if (Array.isArray(bloch) && bloch.length > ADMISSION_BUDGETS.quantumMaxQubits) {
        admitAndSurface({ domain: 'quantum', qubits: bloch.length });
      }
    });
    const lab = (window as unknown as { __lab?: Record<string, unknown> }).__lab;
    if (lab) {
      lab.telemetry = telemetry;
      lab.admission = admissionSurfaceApi;
      lab.logic = logicSurfaceApi;
      lab.scratchpad = {
        getState: () => store.get().scratchpad,
        place: (ws: 'silicon' | 'logic' | 'soc' | 'board' | 'quantum', kind: string, opts?: Record<string, unknown>) => {
          const cur = ws === 'silicon'
            ? { components: store.get().sandboxComponents, wires: store.get().wires ?? [] }
            : store.get().scratchpad[ws];
          const comp = createScratchpadComponent(ws, kind, { ...(opts ?? {}), existingComponents: cur.components });
          const next = placeScratchpadComponent(cur, comp);
          store.set(ws === 'silicon'
            ? { sandboxComponents: next.components, wires: next.wires, scratchpad: { ...store.get().scratchpad, silicon: next } }
            : { scratchpad: { ...store.get().scratchpad, [ws]: next } });
          return comp;
        },
        wire: (ws: 'silicon' | 'logic' | 'soc' | 'board' | 'quantum', fromId: string, toId: string) => {
          const cur = ws === 'silicon'
            ? { components: store.get().sandboxComponents, wires: store.get().wires ?? [] }
            : store.get().scratchpad[ws];
          const next = connectScratchpadWire(cur, fromId, toId);
          store.set(ws === 'silicon'
            ? { sandboxComponents: next.components, wires: next.wires, scratchpad: { ...store.get().scratchpad, silicon: next } }
            : { scratchpad: { ...store.get().scratchpad, [ws]: next } });
        },
        edit: (ws: 'silicon' | 'logic' | 'soc' | 'board' | 'quantum', id: string, patch: Record<string, unknown>) => {
          const cur = ws === 'silicon'
            ? { components: store.get().sandboxComponents, wires: store.get().wires ?? [] }
            : store.get().scratchpad[ws];
          const next = updateScratchpadComponent(cur, id, patch);
          store.set(ws === 'silicon'
            ? { sandboxComponents: next.components, wires: next.wires, scratchpad: { ...store.get().scratchpad, silicon: next } }
            : { scratchpad: { ...store.get().scratchpad, [ws]: next } });
        },
        remove: (ws: 'silicon' | 'logic' | 'soc' | 'board' | 'quantum', id: string) => {
          const cur = ws === 'silicon'
            ? { components: store.get().sandboxComponents, wires: store.get().wires ?? [] }
            : store.get().scratchpad[ws];
          const next = deleteScratchpadComponent(cur, id);
          store.set(ws === 'silicon'
            ? { sandboxComponents: next.components, wires: next.wires, scratchpad: { ...store.get().scratchpad, silicon: next } }
            : { scratchpad: { ...store.get().scratchpad, [ws]: next } });
        },
      };
    }
    return () => {
      clearInterval(sampler);
      unsubSnap();
      unsubQuantum();
    };
  }, []);
}

export function App() {
  const [kernelStatus, setKernelStatus] = useState<KernelStatus>(() => kernelClient.getStatus());

  useEffect(() => {
    const unsub = kernelClient.subscribe(setKernelStatus);
    if (window.__lab) {
      (window.__lab as unknown as Record<string, unknown>).kernel = kernelClient;
    }
    void kernelClient.init().then((st) => setKernelStatus(st));
    return unsub;
  }, []);

  useWP16Instruments();
  const mountRef = useRef<HTMLDivElement>(null);
  const bundleRef = useRef<{ renderer: RendererBundle; rig: CameraRig; world: LabWorld } | null>(null);
  const recorderRender = useRef<RecorderRenderHook | null>(null);
  const [academyProgress] = useState(createAcademyProgress);
  const state = useLabState();
  const pointerNdc = useRef({ x: -2, y: -2, clientX: 0, clientY: 0 });
  const suppressHistoryRef = useRef(false);
  const renderPausedRef = useRef(false);
  const renderLoopCtlRef = useRef<{ start: () => void; stop: () => void } | null>(null);

  // ---- WP-1.3 — .eplab project persistence (Save / Open / Auto-save) ----
  // Reference-library snapshot every seal is bound to (MANIFEST generatedAt).
  const libraryLockedAt = REFERENCE.manifest.generatedAt;
  // Committed-state snapshot only (transient tool state is never serialized).
  const applyMultiScaleTransition = (
    targetLevel: ScaleLevel,
    opts?: { branch?: ScaleBranch; deviceTrack?: DeviceTrack; activeNetId?: string }
  ) => {
    const cur = store.get();
    const { state: nextDrilldown, descriptor, solverHandoff } = transitionScaleLevel(cur.drilldown, targetLevel, {
      branch: opts?.branch ?? cur.drilldown.branch,
      deviceTrack: opts?.deviceTrack ?? cur.drilldown.deviceTrack,
      activeNetId: opts?.activeNetId ?? cur.drilldown.activeNetId,
      railVoltageV: cur.vddSlider,
      junctionTempC: cur.physics?.junctionC ?? cur.drilldown.junctionTempC,
      scratchpad: cur.scratchpad,
    });

    const patch: Partial<LabState> = {
      workspace: descriptor.workspace,
      drilldown: nextDrilldown,
    };
    if (descriptor.boardViewMode && cur.board.viewMode !== descriptor.boardViewMode) {
      patch.board = { ...cur.board, viewMode: descriptor.boardViewMode };
    }
    if (descriptor.bay1Mode && cur.bay1Mode !== descriptor.bay1Mode) {
      patch.bay1Mode = descriptor.bay1Mode;
    }
    store.set(patch);

    const b = bundleRef.current;
    if (b) {
      if (descriptor.siliconViewMode) b.world.bay2.setViewMode(descriptor.siliconViewMode);
      if (descriptor.packageViewMode) b.world.bay3.setPackageViewMode(descriptor.packageViewMode);
      b.rig.goalTarget.set(descriptor.cameraTarget[0], descriptor.cameraTarget[1], descriptor.cameraTarget[2]);
      b.rig.goalRadius = descriptor.cameraRadius;
    }

    // Automatic solver handoff with preserved voltage & netlist continuity
    physicsClient.setParams({ vdd: solverHandoff.boundaryConditions.vddV });
    flashToast(
      `Scale -> ${descriptor.label} (${descriptor.scaleLabel}) · net ${solverHandoff.boundaryConditions.activeNet} · ${solverHandoff.solver}`
    );
    return { state: nextDrilldown, descriptor, solverHandoff };
  };

  const persistSnapshot = () =>
    academyProgress.withProject(snapshotFromState(store.get(), wiresFromSandboxGroup(worldRef.current?.bay2.group ?? null)));
  const applyLoadedProject = (loaded: { state: Record<string, unknown>; wires: Array<{ from: string; to: string }>; name: string; payloadSHA256: string }) => {
    const shaShort = loaded.payloadSHA256.slice(0, 8);
    const msg = `Opened ${loaded.name} — SHA-256 seal verified (${shaShort}…), ${loaded.wires.length} traces restored`;
    const nextComponents = (loaded.state.sandboxComponents ?? []) as Array<{ id: string; kind: string; position: [number, number] }>;
    const restoredScratchpad =
      (loaded.state.scratchpad as LabState['scratchpad'] | undefined) ?? {
        ...createEmptyScratchpadMap(),
        silicon: { components: nextComponents as LabState['sandboxComponents'], wires: loaded.wires },
      };
    if (worldRef.current) {
      worldRef.current.setSandboxComponents(nextComponents, loaded.wires);
      for (const wsId of ['quantum', 'logic', 'soc', 'board'] as const) {
        const sp = restoredScratchpad[wsId];
        if (sp) worldRef.current.setWorkspaceScratchpad(wsId, sp.components, sp.wires, null);
      }
    }
    const prevSeq = Number(store.get().projectStatus?.seq ?? 0);
    const loadedBoard = loaded.state.board as Record<string, unknown> | undefined;
    const hasPcbAssembly = Boolean(loadedBoard && loadedBoard.pcbAssembly);
    const loadedWs = (loaded.state.workspace as string | undefined) ?? store.get().workspace;
    const wsDefaultLevel: Record<string, { level: ScaleLevel; branch: ScaleBranch; net: string }> = {
      quantum: { level: 'die', branch: 'quantum', net: 'xy_drive' },
      silicon: { level: 'die', branch: 'silicon', net: 'sky130_nmos' },
      logic: { level: 'device', branch: 'silicon', net: 'q4_bus' },
      soc: { level: 'package', branch: 'silicon', net: 'rv32_noc' },
      board: { level: 'pcb', branch: 'silicon', net: 'buck_sw' },
      multiphysics: { level: 'system', branch: 'silicon', net: 'dae_bus' },
    };
    const wsMeta = wsDefaultLevel[loadedWs] ?? wsDefaultLevel.quantum;
    const curDrill = store.get().drilldown;
    const nextDrilldown = transitionScaleLevel(curDrill, wsMeta.level, {
      branch: wsMeta.branch,
      deviceTrack: curDrill.deviceTrack,
      activeNetId: wsMeta.net,
      railVoltageV: Number(loaded.state.vddSlider ?? store.get().vddSlider),
      junctionTempC: store.get().physics?.junctionC ?? curDrill.junctionTempC,
      scratchpad: restoredScratchpad,
    }).state;
    const statusRecord = {
      seq: prevSeq + 1,
      kind: 'opened' as const,
      name: loaded.name,
      sha: shaShort,
      wires: loaded.wires.length,
      hasPcbAssembly,
      message: msg,
      at: new Date().toISOString(),
    };
    const lab = window.__lab as unknown as Record<string, unknown> | undefined;
    if (lab) {
      lab.projectLastOpen = { ...statusRecord, status: 'opened' };
    }
    const nextBoard = loadedBoard ? { ...loadedBoard, pcbAssembly: hasPcbAssembly ? loadedBoard.pcbAssembly : null } : undefined;
    // Single atomic state + durable projectStatus + toast + drilldown sync commit.
    commitWithToast(
      {
        ...(loaded.state as Partial<LabState>),
        ...(nextBoard ? { board: nextBoard as unknown as LabState['board'] } : {}),
        wires: loaded.wires,
        scratchpad: restoredScratchpad,
        drilldown: nextDrilldown,
        projectStatus: statusRecord,
      },
      msg,
      12000,
    );
  };
  const saveProjectAction = async () => {
    try {
      const filename = defaultProjectName();
      const sealed = await buildEplabProject(persistSnapshot(), { name: filename, referenceLibraryLockedAt: libraryLockedAt });
      let status: string | null = null;
      if (desktopBridge.isDesktop()) {
        const res = await saveProjectViaDesktop(sealed, desktopBridge, filename);
        if (res.ok) status = `Saved ${res.path} — seal ${sealed.payloadSHA256.slice(0, 8)}…`;
        else if (res.reason === 'cancelled') {
          flashToast('Save cancelled');
          return;
        } else {
          // Native dialog/acceptance problem — surface it, fall back to web.
          flashToast('Native save unavailable (' + res.reason + ') — using browser download');
        }
      }
      if (!status) {
        const dl = downloadProjectFile(sealed, filename);
        status = dl.ok
          ? `Saved ${filename} — seal ${sealed.payloadSHA256.slice(0, 8)}… (browser download)`
          : 'Save failed: ' + dl.reason;
      }
      const prevSeq = Number(store.get().projectStatus?.seq ?? 0);
      const saveRecord = {
        seq: prevSeq + 1,
        kind: status.startsWith('Saved ') ? ('saved' as const) : ('refused' as const),
        name: filename,
        sha: sealed.payloadSHA256.slice(0, 8),
        wires: persistSnapshot().wires.length,
        message: status,
        at: new Date().toISOString(),
      };
      commitWithToast({ projectStatus: saveRecord }, status, 12000);
    } catch (err) {
      flashToast('Save failed: ' + (err instanceof Error ? err.message : String(err)), 6000);
    }
  };
  const openProjectAction = async () => {
    let picked: { name: string; text: string } | null = null;
    if (desktopBridge.isDesktop()) {
      const res = await openProjectViaDesktop(desktopBridge);
      if (res.ok) picked = { name: res.name, text: res.text };
      else if (res.reason === 'cancelled') {
        flashToast('Open cancelled');
        return;
      } else {
        flashToast('Native open unavailable (' + res.reason + ') — using the browser file picker');
      }
    }
    if (!picked) picked = (await readProjectFileViaInput()) as { name: string; text: string } | null;
    if (!picked) {
      flashToast('Open cancelled');
      return;
    }
    try {
      const project = JSON.parse(picked.text);
      const loaded = await validateEplabProject(project, { referenceLibraryLockedAt: libraryLockedAt });
      applyLoadedProject(loaded);
      void academyProgress.restore(project).catch(() => {});
    } catch (err) {
      // Fail-closed: corrupt/tampered file — store untouched, reason shown.
      // Validation messages already carry the precise "Open refused:" reason.
      const reason = err instanceof Error ? err.message : String(err);
      const prevSeq = Number(store.get().projectStatus?.seq ?? 0);
      const refusalRecord = {
        seq: prevSeq + 1,
        kind: 'refused' as const,
        name: picked.name,
        sha: null,
        wires: 0,
        message: reason,
        at: new Date().toISOString(),
      };
      const lab = window.__lab as unknown as Record<string, unknown> | undefined;
      if (lab) {
        lab.projectLastOpen = { ...refusalRecord, status: 'refused' };
      }
      commitWithToast({ projectStatus: refusalRecord }, reason, 12000);
    }
  };
  // -----------------------------------------------------------------------

  useEffect(() => {
    const container = mountRef.current;
    if (!container) return;
    const renderer = createRenderer(container);
    const world = new LabWorld(renderer.scene);
    const rig = new CameraRig(renderer, renderer.renderer.domElement);
    bundleRef.current = { renderer, rig, world };
    worldRef.current = world;
    if (typeof window !== 'undefined' && window.__lab) {
      window.__lab.worldRef.current = world;
      (window.__lab as unknown as Record<string, unknown>).cameraRig = rig;
      window.__lab.physicsClient = physicsClient;
      // WP-1.4 — history manager + mutation surface for the command pattern.
      window.__lab.history = historyManager;
      window.__lab.historyCtx = {
        workspace: () => store.get().workspace,
        getComponents: () => store.get().sandboxComponents,
        setComponents: (components: Array<Record<string, unknown>>) => {
          store.set({ sandboxComponents: components as unknown as LabState['sandboxComponents'] });
          world.setSandboxComponents(components as Array<{ id: string; kind: string; position: [number, number] }>);
        },
        getWires: () => store.get().wires ?? [],
        setWires: () => {
          /* wires are mesh-tracked: cadTraces registry + snapshotFromState reads the group */
        },
        addTraceMesh: (fromId: string, toId: string) => world.addManhattanTrace(fromId, toId),
        removeTraceMesh: (fromId: string, toId: string) => {
          const group = world.bay2.group.getObjectByName('sandbox-group');
          if (!group) return;
          const prefix = 'trace-' + fromId + '-' + toId;
          for (const child of [...group.children]) {
            if (child.name.startsWith(prefix)) group.remove(child);
          }
        },
        addTraceMeshDual: (f: string, t: string) => {
          world.addManhattanTrace(f, t);
          cadTraces.push({ from: f, to: t });
        },
        setParam: (key: string, value: unknown) => {
          store.set({ [key]: value } as unknown as Partial<LabState>);
          if (key === 'vddSlider') physicsClient.setParams({ vdd: value as number });
        },
        snapshot: () => snapshotFromState(store.get(), wiresFromSandboxGroup(worldRef.current?.bay2.group ?? null)),
      };
      window.__lab.projectToScreen = (obj: unknown) => {
        const cam = renderer.activeCamera;
        const v = new THREE.Vector3();
        (obj as THREE.Object3D).getWorldPosition(v);
        v.project(cam);
        const rect = container.getBoundingClientRect();
        return { x: rect.left + ((v.x + 1) / 2) * rect.width, y: rect.top + ((1 - v.y) / 2) * rect.height };
      };
    }

    // WP-1.4 — history recording + committed-head contract. Palette edits
    // route through the store (InspectorPanels is file-isolated), so a store
    // subscription diffs component/param changes into commands. Undo/redo
    // suppress the recorder (the command's own revert mutates the store).
    const cadTraces: Array<{ from: string; to: string }> = [];
    let prevComponents = store.get().sandboxComponents.map((c) => ({ ...c }));
    let prevVddSlider = store.get().vddSlider;
    store.subscribe(() => {
      const s = store.get();
      const next = s.sandboxComponents.map((c) => ({ ...c }));
      if (suppressHistoryRef.current || !(historyManager as unknown as { recording?: boolean }).recording) {
        prevComponents = next;
        prevVddSlider = s.vddSlider;
        return;
      }
      const workspace = s.workspace;
      for (const c of next) {
        if (!prevComponents.some((p) => p.id === c.id)) {
          historyManager.stackFor(workspace).record(makePlaceComponent(workspace, c));
        }
      }
      for (const c of prevComponents) {
        if (!next.some((p) => p.id === c.id)) {
          historyManager.stackFor(workspace).record(makeDeleteComponent(workspace, c));
        }
      }
      if (s.vddSlider !== prevVddSlider) {
        historyManager.stackFor(workspace).record(makeSetParam(workspace, 'vddSlider', prevVddSlider, s.vddSlider));
        prevVddSlider = s.vddSlider;
      }
      const componentsChanged = next !== prevComponents;
      prevComponents = next;
      // Component re-renders wipe trace meshes — restore them from the
      // committed registry ONLY when sandboxComponents actually changed
      // (never on 100 ms physics HUD ticks).
      if (componentsChanged && cadTraces.length > 0) {
        setTimeout(() => {
          for (const t of cadTraces) world.addManhattanTrace(t.from, t.to);
        }, 0);
      }
    });

    physicsClient.ensure();
    const probeNodes = new Map<number, string>();
    const probeSamples = new Map<number, Array<{ t: number; value: number }>>();
    (window as unknown as { __probeNodes?: Map<number, string> }).__probeNodes = probeNodes;
    (window as unknown as { __probeSamples?: Map<number, Array<{ t: number; value: number }>> }).__probeSamples = probeSamples;
    physicsClient.onSnapshot((s: PhysicsSnapshot) => {
      world.applyPhysicsSnapshot(s);
      const now = performance.now();
      if (now - lastHudPush > 100) {
        lastHudPush = now;
        for (const [pid, node] of probeNodes) {
          const value = s.nodes[node] ?? 0;
          const arr = probeSamples.get(pid) ?? [];
          arr.push({ t: s.t, value });
          if (arr.length > 240) arr.shift();
          probeSamples.set(pid, arr);
        }
        store.set({
          physics: {
            vdd: s.vdd,
            voutQ4: s.nodes.vout_q4 ?? 0,
            voutBin: s.nodes.vout_bin ?? 0,
            iRail: s.currents.RAIL ?? 0,
            traceC: s.temps.traceC ?? 27,
            pcbC: s.temps.pcbC ?? 27,
            junctionC: s.temps.junctionC ?? 27,
            cryoK: s.temps.cryoK ?? 0.015,
            driveW: store.get().drivePowerMW / 1000,
            melted: (s.temps.traceC ?? 0) >= 1085,
            shorted: (s.vgsMax ?? 0) >= 1.95,
            paused: false,
          },
        });
      }
    });
    physicsClient.onFx((fx: FaultFx) => world.handleFaultFx(fx));
    physicsClient.onFailure((report: ForensicReport, replay, fix: ProposedFix | null) => {
      // Forensic dock slides up (max 32 % height) — viewport stays wide.
      store.set({ forensic: { report, replay, fix }, dockOpen: true, dockTab: 'autopsy', replayIndex: null });
      flashToast(`FAILURE: ${report.failure.type} — forensic dock opened`);
    });
    physicsClient.setParams({ vdd: store.get().vddSlider, drivePowerW: store.get().drivePowerMW / 1000 });

    quantumClient.ensure();
    quantumClient.onState(({ bloch, gateFidelity }: { bloch: BlochState[]; gateFidelity: number | null }) => {
      bloch.forEach((b, i) => world.bay1.setBlochState(i, b.x, b.y, b.z, b.purity));
      store.set({ quantum: { bloch, gateFidelity } });
    });
    quantumClient.onProgress((k, total, error) => {
      const exp = store.get().quantumExp;
      store.set({ quantumExp: { ...exp, running: k < total, k, total, history: [...exp.history, { k, error }] } });
    });
    quantumClient.onDone((bundle: BreakthroughBundle) => {
      store.set({ quantumExp: { ...store.get().quantumExp, running: false, bundle, finalError: 1 - bundle.optimizedFidelity } });
      flashToast(`Discovery complete: fidelity ${(bundle.optimizedFidelity * 100).toFixed(1)}% (SIMULATED_NOISY_MODEL)`);
    });

    verifyReferenceIntegrity().then((res) => {
      store.set({ integrity: { verified: res.verified, total: res.total, allVerified: res.allVerified, done: true } });
    });

    const governor = createQualityGovernor(renderer, (next) => {
      if (store.get().graphicsPreset !== next) {
        store.set({ graphicsPreset: next });
      }
    });
    let frameId = 0;
    let loopRunning = false;
    let lastHudPush = 0;
    let frames = 0;
    let fpsTimer = performance.now();
    const clock = new THREE.Clock();

    function hitPointOf(ndcX: number, ndcY: number, camera: THREE.PerspectiveCamera | THREE.OrthographicCamera): THREE.Vector3 | null {
      const ray = new THREE.Raycaster();
      ray.setFromCamera(new THREE.Vector2(ndcX, ndcY), camera);
      const plane = new THREE.Plane(new THREE.Vector3(0, 1, 0), 0);
      const out = new THREE.Vector3();
      return ray.ray.intersectPlane(plane, out) ? out : null;
    }

    function loop(): void {
      if (!loopRunning || renderPausedRef.current) {
        loopRunning = false;
        return;
      }
      frameId = requestAnimationFrame(loop);
      const dt = Math.min(clock.getDelta(), 0.05);
      rig.update(dt);
      world.update(dt); world.bayBoard.tick(dt);
      world.bay1.setPulseLevel(world.bay1.pulseBeamLevel * Math.exp(-dt * 6));
      governor(dt);
      const capture = recorderRender.current;
      if (capture) capture(renderer, rig, dt);
      else renderer.render(dt);
      const p = pointerNdc.current;
      if (p.x > -1.5) {
        const hit = world.pickHover(p.x, p.y, renderer.activeCamera);
        const hitPoint = hit ? hitPointOf(p.x, p.y, renderer.activeCamera) : null;
        store.set({ hover: hit ? { ...hit, x: p.clientX, y: p.clientY } : null });
        if (hitPoint) store.set({ cursor: { x: hitPoint.x, y: hitPoint.y, z: hitPoint.z } });
        // Place-tool ghost preview across all 5 hardware workspaces (grid-snapped).
        const curWs = store.get().workspace;
        const canGhost =
          store.get().activeTool === 'place' &&
          isScratchpadWorkspace(curWs) &&
          (curWs !== 'silicon' || world.bay2.getViewMode() === 'wafer') &&
          Boolean(hitPoint);
        if (canGhost && hitPoint) {
          const benchX = (hitPoint.x + 2) / 1.4;
          const benchZ = (hitPoint.z + 1.4) / 1.2;
          world.setGhost(store.get().placingKind, [benchX, benchZ], curWs);
        } else {
          world.setGhost(null, null);
        }
      }
      frames++;
      const now = performance.now();
      if (now - fpsTimer > 1000) {
        store.set({ fps: Math.round((frames * 1000) / (now - fpsTimer)) });
        frames = 0;
        fpsTimer = now;
      }
    }

    const startLoop = () => {
      if (loopRunning || renderPausedRef.current) return;
      loopRunning = true;
      clock.getDelta();
      frames = 0;
      fpsTimer = performance.now();
      frameId = requestAnimationFrame(loop);
    };
    const stopLoop = () => {
      loopRunning = false;
      cancelAnimationFrame(frameId);
    };
    renderLoopCtlRef.current = { start: startLoop, stop: stopLoop };
    if (typeof window !== 'undefined' && window.__lab) {
      (window.__lab as unknown as Record<string, unknown>).isRenderLoopPaused = () => renderPausedRef.current;
    }
    startLoop();

    // Direct 3D CAD interaction: place (C) / route wire (W) / probe (P).
    function benchHitOf(e: PointerEvent): { bench: [number, number]; meshName: string | null } | null {
      if (!container) return null;
      const rect = container.getBoundingClientRect();
      const nx = ((e.clientX - rect.left) / rect.width) * 2 - 1;
      const ny = -(((e.clientY - rect.top) / rect.height) * 2 - 1);
      const ray = new THREE.Raycaster();
      ray.setFromCamera(new THREE.Vector2(nx, ny), renderer.activeCamera);
      const plane = new THREE.Plane(new THREE.Vector3(0, 1, 0), 0);
      const out = new THREE.Vector3();
      if (!ray.ray.intersectPlane(plane, out)) return null;
      const bench: [number, number] = [(out.x + 2) / 1.4, (out.z + 1.4) / 1.2];
      // Component pick: active workspace scratchpad meshes + traces.
      const curWs = store.get().workspace;
      const sandboxGroup = world.getScratchpadGroup(curWs) ?? world.bay2.group.getObjectByName('sandbox-group');
      let meshName: string | null = null;
      if (sandboxGroup) {
        const hits = ray.intersectObjects(sandboxGroup.children, true);
        if (hits.length > 0) {
          let o: THREE.Object3D | null = hits[0].object;
          while (o && !o.name.startsWith('sandbox-') && !o.name.startsWith('trace-')) o = o.parent;
          if (o) meshName = o.name;
        }
      }
      return { bench, meshName };
    }
    function compileSandboxSpec(components: Array<{ id: string; kind: string; params?: Record<string, unknown>; nodes: string[]; position: [number, number] }>) {
      return { components, wires: [], rails: { vdd: store.get().vddSlider } };
    }
    async function sendNetlist(components: Array<{ id: string; kind: string; params?: Record<string, unknown>; nodes: string[]; position: [number, number] }>) {
      const { compileSandbox } = await import('@physics/index.mjs');
      compileSandbox(compileSandboxSpec(components)); // compile-check (throws on invalid)
      physicsClient.setNetlist(compileSandboxSpec(components));
    }
    const onViewportClick = (e: PointerEvent) => {
      const tool = store.get().activeTool;
      if (tool !== 'place' && tool !== 'wire' && tool !== 'probe') return;
      const curWs = store.get().workspace;
      if (!isScratchpadWorkspace(curWs)) return;
      if (curWs === 'silicon' && world.bay2.getViewMode() !== 'wafer') return;
      if (curWs !== 'silicon') {
        const hit = benchHitOf(e);
        if (!hit) return;
        const wsState = store.get().scratchpad[curWs] ?? { components: [], wires: [] };
        if (tool === 'place') {
          if (curWs === 'board' && !getCatalogForWorkspace('board').some((c) => c.kind === store.get().placingKind)) return;
          const comp = createScratchpadComponent(curWs, store.get().placingKind, {
            position: hit.bench,
            existingComponents: wsState.components,
          });
          const nextWs = placeScratchpadComponent(wsState, comp);
          store.set({
            scratchpad: { ...store.get().scratchpad, [curWs]: nextWs },
            selectedScratchpadId: comp.id,
          });
          flashToast(`Placed ${comp.label ?? comp.id} (${comp.id}) on 3D ${curWs} bench`);
        } else if (tool === 'wire') {
          const target = hit.meshName?.startsWith('sandbox-') ? hit.meshName.slice('sandbox-'.length) : null;
          if (!target) {
            if (curWs !== 'board') flashToast('Wire tool: click a placed 3D scratchpad component');
            return;
          }
          const pending = store.get().pendingWireFrom;
          if (!pending) {
            store.set({ pendingWireFrom: target });
            flashToast(`Wire from ${target} — click destination`);
          } else if (pending !== target) {
            const nextWs = connectScratchpadWire(wsState, pending, target);
            store.set({
              scratchpad: { ...store.get().scratchpad, [curWs]: nextWs },
              pendingWireFrom: null,
            });
            flashToast(`Wired ${pending} -> ${target} in ${curWs}`);
          }
        }
        return;
      }
      const hit = benchHitOf(e);
      if (!hit) return;
      const comps = store.get().sandboxComponents;
      if (tool === 'place') {
        const id = store.get().placingKind + '_' + comps.length;
        const nodes = store.get().placingKind === 'nmos' ? ['gate', 'drain', 'gnd']
          : store.get().placingKind === 'pmos' ? ['gate', 'drain', 'vdd']
          : store.get().placingKind === 'rail' ? ['vdd']
          : store.get().placingKind === 'resistor' ? ['drain', 'gnd']
          : ['in', 'drain', 'vdd'];
        const next = [
          ...comps,
          { id, kind: store.get().placingKind, params: {}, nodes, position: [hit.bench[0], hit.bench[1]] as [number, number] },
        ];
        store.set({ sandboxComponents: next });
        void sendNetlist(next);
        flashToast('Placed ' + id + ' — netlist recompiled');
      } else if (tool === 'wire') {
        const target = hit.meshName?.replace('sandbox-', '') ?? null;
        if (!target) {
          flashToast('Wire tool: click a placed component');
          return;
        }
        const pending = store.get().pendingWireFrom;
        if (!pending) {
          store.set({ pendingWireFrom: target });
          flashToast('Wire from ' + target + ' — click destination');
        } else if (pending !== target) {
          historyManager.push(
            makeRouteWire('silicon', { from: pending, to: target }),
            {
              getWires: () => store.get().wires ?? [],
              setWires: (wires: Array<{ from: string; to: string }>) => store.set({ wires }),
              addTraceMesh: (f: string, t: string) => {
                world.addManhattanTrace(f, t);
                cadTraces.push({ from: f, to: t });
              },
              removeTraceMesh: (f: string, t: string) => {
                const group = world.bay2.group.getObjectByName('sandbox-group');
                if (group) {
                  const prefix = 'trace-' + f + '-' + t;
                  for (const child of [...group.children]) {
                    if (child.name.startsWith(prefix)) group.remove(child);
                  }
                }
                const i = cadTraces.findIndex((w) => w.from === f && w.to === t);
                if (i >= 0) cadTraces.splice(i, 1);
              },
            },
          );
          store.set({ pendingWireFrom: null });
          void sendNetlist(comps);
          flashToast('Copper trace routed ' + pending + ' → ' + target + ' — netlist recompiled');
        }
      } else if (tool === 'probe') {
        const target = hit.meshName?.replace('sandbox-', '') ?? null;
        if (!target) {
          flashToast('Probe tool: click a placed component');
          return;
        }
        const comp = comps.find((c) => c.id === target);
        const node = comp?.nodes?.[1] ?? 'drain';
        const colors = ['#62d0ff', '#ffd98a', '#ff9d7a', '#8ef0b2'];
        const probeId = Date.now() % 100000;
        store.set({ probes: [...store.get().probes, { id: probeId, targetId: target, color: colors[store.get().probes.length % 4], samples: [] }].slice(-4) });
        probeNodes.set(probeId, node);
        store.set({ dockOpen: true, dockTab: 'scope' });
        flashToast('Probe pinned on ' + target + ' (node ' + node + ') — live waveform in dock');
      }
    };
    container.addEventListener('pointerdown', onViewportClick);

    const onPointerMove = (e: PointerEvent) => {
      const rect = container.getBoundingClientRect();
      pointerNdc.current = {
        x: ((e.clientX - rect.left) / rect.width) * 2 - 1,
        y: -(((e.clientY - rect.top) / rect.height) * 2 - 1),
        clientX: e.clientX,
        clientY: e.clientY,
      };
    };
    window.addEventListener('pointermove', onPointerMove);

    let boardDownPos: { x: number; y: number; button: number } | null = null;
    const castBoardHole = (e: PointerEvent) => {
      const rect = container.getBoundingClientRect();
      const nx = ((e.clientX - rect.left) / rect.width) * 2 - 1;
      const ny = -(((e.clientY - rect.top) / rect.height) * 2 - 1);
      const ray = new THREE.Raycaster();
      ray.setFromCamera(new THREE.Vector2(nx, ny), renderer.activeCamera);
      return world.bayBoard.pickHoleFromRay(ray.ray);
    };

    const onBoardPointerMove = (e: PointerEvent) => {
      const s = store.get();
      if (s.workspace !== 'board' || (s.activeTool !== 'place' && s.activeTool !== 'wire' && s.activeTool !== 'probe')) {
        world.bayBoard.setInteractionPreview({ hovered: null, pending: null, mode: null });
        boardToolBridge.setHovered(null);
        return;
      }
      const hit = castBoardHole(e);
      boardToolBridge.setHovered(hit);
      const cur = boardToolBridge.get();
      world.bayBoard.setInteractionPreview({
        hovered: hit,
        pending: cur.pending,
        mode: s.activeTool,
        colorHex: cur.activeColor,
      });
    };

    const onBoardPointerDown = (e: PointerEvent) => {
      boardDownPos = { x: e.clientX, y: e.clientY, button: e.button };
    };

    const onBoardPointerUp = (e: PointerEvent) => {
      if (!boardDownPos || boardDownPos.button !== 0) return;
      const moved = Math.hypot(e.clientX - boardDownPos.x, e.clientY - boardDownPos.y);
      boardDownPos = null;
      if (moved > 5) return; // Ignore camera orbit drags
      const s = store.get();
      if (s.workspace !== 'board') return;
      const tool = s.activeTool;
      if (tool !== 'place' && tool !== 'wire' && tool !== 'probe') return;

      const hit = castBoardHole(e);
      if (!hit) return;

      if (tool === 'probe') {
        boardToolBridge.setPending(null);
        boardToolBridge.commitProbe(hit.holeId);
        world.bayBoard.setInteractionPreview({ hovered: hit, pending: null, mode: 'probe' });
        return;
      }

      const pending = boardToolBridge.get().pending;
      if (!pending) {
        boardToolBridge.setPending(hit);
        world.bayBoard.setInteractionPreview({
          hovered: hit,
          pending: hit,
          mode: tool,
          colorHex: boardToolBridge.get().activeColor,
        });
        flashToast(`${tool === 'place' ? 'Pin A' : 'Wire start'} locked at ${hit.holeId} — click destination socket`);
      } else if (pending.holeId !== hit.holeId) {
        if (tool === 'place') {
          boardToolBridge.commitPlace(pending.holeId, hit.holeId);
        } else {
          boardToolBridge.commitWire(pending.holeId, hit.holeId);
        }
        boardToolBridge.setPending(null);
        world.bayBoard.setInteractionPreview({ hovered: hit, pending: null, mode: tool, colorHex: boardToolBridge.get().activeColor });
      }
    };

    container.addEventListener('pointermove', onBoardPointerMove);
    container.addEventListener('pointerdown', onBoardPointerDown);
    container.addEventListener('pointerup', onBoardPointerUp);
    const onArduinoPinState = (ev: Event) => {
      const d = (ev as CustomEvent<{ pb5High?: boolean }>).detail;
      world.bayBoard.setArduinoLedState(Boolean(d?.pb5High));
    };
    window.addEventListener('ep:arduino-pin-state', onArduinoPinState);
    const onCrossProbe = (ev: Event) => {
      const d = (ev as CustomEvent<{ componentId?: string | null }>).detail;
      world.bayBoard.highlightComponent(d?.componentId ?? null);
    };
    window.addEventListener('ep:board-cross-probe', onCrossProbe);

    // WP-1.3 — auto-save: 30 s interval + window blur, sealed committed state
    // only. Boot: fail-closed restore of the auto-save slot (refused slots
    // are cleared, never partially applied).
    const autosaveNow = () => {
      void buildEplabProject(persistSnapshot(), { name: 'autosave', referenceLibraryLockedAt: libraryLockedAt })
        .then((sealed) => {
          saveAutosave(sealed.project);
          const lab = window.__lab as unknown as Record<string, unknown>;
          if (lab) lab.projectAutosaveAt = sealed.project.modifiedAt;
        })
        .catch(() => { /* best-effort: explicit saves report failures honestly */ });
    };
    const autosaveBytes = loadAutosaveRaw();
    void restoreAutosave({ referenceLibraryLockedAt: libraryLockedAt })
      .then((restored) => {
        if (!restored) return;
        applyLoadedProject(restored);
        if (autosaveBytes && autosaveBytes === loadAutosaveRaw()) {
          void academyProgress.restore(JSON.parse(autosaveBytes)).catch(() => {});
        }
      })
      .catch((err: unknown) => {
        clearAutosave();
        flashToast(err instanceof Error ? err.message : String(err));
      });
    const autosaveTimer = window.setInterval(autosaveNow, 30_000);
    window.addEventListener('blur', autosaveNow);
    const lab = window.__lab as unknown as Record<string, unknown>;
    if (lab) {
      lab.project = { mode: desktopBridge.mode, autosaveNow, saveNow: saveProjectAction, openPicker: openProjectAction };
      lab.drilldown = {
        getState: () => store.get().drilldown,
        goTo: (level: ScaleLevel, opts?: { branch?: ScaleBranch; deviceTrack?: DeviceTrack; activeNetId?: string }) =>
          applyMultiScaleTransition(level, opts),
        stepUp: () => {
          const up = stepScaleUp(store.get().drilldown, { railVoltageV: store.get().vddSlider, scratchpad: store.get().scratchpad });
          return applyMultiScaleTransition(up.state.level, { branch: up.state.branch, deviceTrack: up.state.deviceTrack });
        },
        stepDown: () => {
          const dn = stepScaleDown(store.get().drilldown, { railVoltageV: store.get().vddSlider, scratchpad: store.get().scratchpad });
          return applyMultiScaleTransition(dn.state.level, { branch: dn.state.branch, deviceTrack: dn.state.deviceTrack });
        },
      };
    }

    return () => {
      stopLoop();
      renderLoopCtlRef.current = null;
      container.removeEventListener('pointerdown', onViewportClick);
      window.removeEventListener('pointermove', onPointerMove);
      container.removeEventListener('pointermove', onBoardPointerMove);
      container.removeEventListener('pointerdown', onBoardPointerDown);
      container.removeEventListener('pointerup', onBoardPointerUp);
      window.removeEventListener('ep:arduino-pin-state', onArduinoPinState);
      window.removeEventListener('ep:board-cross-probe', onCrossProbe);
      window.clearInterval(autosaveTimer);
      window.removeEventListener('blur', autosaveNow);
      world.dispose();
      renderer.dispose();
      rig.dispose();
      bundleRef.current = null;
      worldRef.current = null;
    };
  }, []);

  // React → world parameter bridge.
  useEffect(() => {
    const b = bundleRef.current;
    if (!b) return;
    b.world.setBay1Mode(state.bay1Mode);
    if (state.workspace === 'quantum' && b.rig) {
      if (state.bay1Mode === 'mzi') {
        b.rig.goalTarget.set(0, 1.05, 0);
        b.rig.goalRadius = 7.2;
      } else if (state.bay1Mode === 'tweezer') {
        b.rig.goalTarget.set(0, 1.15, 0);
        b.rig.goalRadius = 9.8;
      } else {
        b.rig.goalTarget.set(0, 1.25, 0);
        b.rig.goalRadius = 11.5;
      }
    }
    b.world.setLayerPeel(state.peelMode === 'exploded', state.peelDepth);
    b.world.setNpuAttached(state.npuAttached);
    b.world.setSandboxComponents(state.sandboxComponents, state.wires ?? []);
    for (const wsId of ['quantum', 'logic', 'soc', 'board'] as const) {
      const sp = state.scratchpad?.[wsId];
      if (sp) b.world.setWorkspaceScratchpad(wsId, sp.components, sp.wires, state.selectedScratchpadId);
    }
    b.world.bay1.setBlochOverlay(state.blochOverlay);
    const lSpec = getRadixSpec(state.logic.family, state.logic.customRadix);
    const lSim = simulateLogicCircuit(state.logic);
    const pinRadix = (lSpec.domain === 'mixed' ? 'custom' : lSpec.domain) as 'binary' | 'ternary' | 'quaternary' | 'custom';
    b.world.bayLogic.rebuildActivePackage(
      state.logic.selectedIcId ?? `${state.logic.family}_active`,
      pinRadix,
      [
        { name: 'A', direction: 'input', radix: pinRadix, digit: state.logic.inputs.a, voltageV: lSpec.levelsV[state.logic.inputs.a] ?? 0 },
        { name: 'B', direction: 'input', radix: pinRadix, digit: state.logic.inputs.b, voltageV: lSpec.levelsV[state.logic.inputs.b] ?? 0 },
        { name: 'Y', direction: 'output', radix: pinRadix, digit: lSim.ok ? (lSim.outputDigit ?? 0) : 0, voltageV: lSim.ok ? (lSim.outputV ?? 0) : 0 },
      ]
    );
    b.world.bayLogic.syncInstantiatedIcs(state.logic.instantiatedIcs);
    b.world.bayBoard.sync({
      viewMode: state.board.viewMode,
      components: state.board.components,
      jumpers: state.board.jumpers,
    });
  }, [state.bay1Mode, state.peelMode, state.peelDepth, state.npuAttached, state.sandboxComponents, state.wires, state.scratchpad, state.selectedScratchpadId, state.blochOverlay, state.logic, state.board]);

  // Workspace switching → single-workspace mounting.
  useEffect(() => {
    bundleRef.current?.world.setWorkspace(state.workspace);
    const rig = bundleRef.current?.rig;
    if (rig) {
      const dd = store.get().drilldown;
      const desc = getScaleDescriptor(dd.level, { branch: dd.branch, deviceTrack: dd.deviceTrack });
      if (desc.workspace === state.workspace) {
        rig.goalTarget.set(desc.cameraTarget[0], desc.cameraTarget[1], desc.cameraTarget[2]);
        rig.goalRadius = desc.cameraRadius;
      } else {
        rig.goalTarget.set(0, 1.15, 0);
        rig.goalRadius = state.workspace === 'soc' ? 15.5 : state.workspace === 'multiphysics' ? 11.5 : state.workspace === 'library' ? 8 : 11.5;
      }
      rig.upHint.set(0, 1, 0);
    }
  }, [state.workspace]);

  useEffect(() => {
    const b = bundleRef.current;
    if (!b) return;
    b.renderer.useOrtho = state.ortho;
  }, [state.ortho]);

  useEffect(() => {
    const b = bundleRef.current;
    if (!b) return;
    if (b.renderer.quality !== state.graphicsPreset) {
      b.renderer.setQuality(state.graphicsPreset);
    }
  }, [state.graphicsPreset]);

  const selectWorkspaceWithSync = (id: WorkspaceId) => {
    const autoInspect = id === 'quantum' || id === 'silicon' || id === 'soc' || id === 'multiphysics';
    const nextPatch: Partial<LabState> = {
      workspace: id,
      inspectorOpen: autoInspect,
      libraryOpen: false,
    };
    const cur = store.get();
    const scaleSync: Record<string, { level: ScaleLevel; branch?: ScaleBranch; deviceTrack?: DeviceTrack }> = {
      quantum: { level: 'die', branch: 'quantum' },
      silicon: { level: 'die', branch: 'silicon' },
      logic: { level: 'device', deviceTrack: 'gate' },
      soc: { level: 'package' },
      board: { level: 'pcb' },
    };
    const mapped = scaleSync[id];
    if (mapped) {
      const { state: syncedDrilldown } = transitionScaleLevel(cur.drilldown, mapped.level, {
        branch: mapped.branch ?? cur.drilldown.branch,
        deviceTrack: mapped.deviceTrack ?? cur.drilldown.deviceTrack,
        railVoltageV: cur.vddSlider,
        junctionTempC: cur.physics?.junctionC ?? cur.drilldown.junctionTempC,
        scratchpad: cur.scratchpad,
      });
      nextPatch.drilldown = syncedDrilldown;
    }
    store.set(nextPatch);
  };

  // Keyboard: V/C/W/P tools · L peel · T thermal · O ortho · Space run/pause ·
  // Step · 1–7 workspaces · Tab inspector · Esc topmost-close.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement) return;
      // WP-1.4 — Undo/Redo chords (guarded before tool hotkeys: Ctrl+Z must
      // never double-fire the 'z' tool path, and tool hotkeys stay Ctrl-free).
      if ((e.ctrlKey || e.metaKey) && !e.altKey) {
        const k = e.key.toLowerCase();
        if (k === 'z' && !e.shiftKey) {
          e.preventDefault();
          suppressHistoryRef.current = true;
          const workspace = store.get().workspace;
          const undone = historyManager.undo(workspace, (window as unknown as { __lab: { historyCtx: unknown } }).__lab.historyCtx as never);
          suppressHistoryRef.current = false;
          flashToast(undone ? 'Undo: ' + undone.label : 'Nothing to undo');
          return;
        }
        if (k === 'y' || (k === 'z' && e.shiftKey)) {
          e.preventDefault();
          suppressHistoryRef.current = true;
          const workspace = store.get().workspace;
          const redone = historyManager.redo(workspace, (window as unknown as { __lab: { historyCtx: unknown } }).__lab.historyCtx as never);
          suppressHistoryRef.current = false;
          flashToast(redone ? 'Redo: ' + redone.label : 'Nothing to redo');
          return;
        }
        return; // other chords are not tool hotkeys
      }
      const num = parseInt(e.key);
      if (num >= 1 && num <= 7) {
        const ids: WorkspaceId[] = ['quantum', 'silicon', 'logic', 'soc', 'board', 'multiphysics', 'library'];
        selectWorkspaceWithSync(ids[num - 1]);
        return;
      }
      const k = e.key.toLowerCase();
      if (k === 'v') store.set({ activeTool: 'select' });
      if (k === 'c') store.set({ activeTool: 'place' });
      if (k === 'w') store.set({ activeTool: 'wire' });
      if (k === 'p') store.set({ activeTool: 'probe' });
      if (e.key === '[') {
        const up = stepScaleUp(store.get().drilldown, { railVoltageV: store.get().vddSlider, scratchpad: store.get().scratchpad });
        applyMultiScaleTransition(up.state.level, { branch: up.state.branch, deviceTrack: up.state.deviceTrack });
      }
      if (e.key === ']') {
        const dn = stepScaleDown(store.get().drilldown, { railVoltageV: store.get().vddSlider, scratchpad: store.get().scratchpad });
        applyMultiScaleTransition(dn.state.level, { branch: dn.state.branch, deviceTrack: dn.state.deviceTrack });
      }
      if (k === 'l') {
        const next = store.get().peelMode === 'assembled' ? 'exploded' : 'assembled';
        store.set({ peelMode: next });
        flashToast(next === 'exploded' ? 'Layer peel: exploded' : 'Layer peel: assembled');
      }
      if (k === 't') {
        const on = !store.get().thermalView;
        store.set({ thermalView: on });
        bundleRef.current?.world.setThermalView(on);
        flashToast(on ? 'Thermal camera ON' : 'Thermal camera OFF');
      }
      if (k === 'o') {
        const next = !store.get().ortho;
        store.set({ ortho: next });
        flashToast(next ? 'Orthographic camera' : 'Perspective camera');
      }
      if (e.key === ' ') {
        e.preventDefault();
        const next = !store.get().playing;
        store.set({ playing: next });
        if (next) physicsClient.resume();
        else physicsClient.pauseSimulation();
        flashToast(next ? 'Simulation running' : 'Simulation paused');
      }
      if (e.key === '.') physicsClient.stepOnce();
      if (e.key === 'Escape') {
        const s = store.get();
        if (s.libraryOpen) store.set({ libraryOpen: false });
        else if (boardToolBridge.get().pending) { boardToolBridge.setPending(null); bundleRef.current?.world.bayBoard.setInteractionPreview({ hovered: null, pending: null, mode: null }); flashToast('Cancelled board pin selection'); }
        else if (s.inspectorOpen) store.set({ inspectorOpen: false });
        else if (s.dockOpen) store.set({ dockOpen: false });
      }
      if (e.key === 'Tab') {
        e.preventDefault();
        store.set({ inspectorOpen: !store.get().inspectorOpen });
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  const [inspectorWidth, setInspectorWidth] = useState(364);
  const [resizingInspector, setResizingInspector] = useState(false);
  const [boardStage, setBoardStage] = useState<{ visible: boolean; layout: 'split' | 'full' }>({
    visible: false,
    layout: 'split',
  });

  useEffect(() => {
    const onBoardStage = (ev: Event) => {
      const detail = (ev as CustomEvent<{ visible?: boolean; layout?: 'split' | 'full' }>).detail;
      if (!detail) return;
      setBoardStage({
        visible: Boolean(detail.visible),
        layout: detail.layout === 'full' ? 'full' : 'split',
      });
    };
    window.addEventListener('ep:board-stage-layout', onBoardStage);
    return () => window.removeEventListener('ep:board-stage-layout', onBoardStage);
  }, []);

  const startInspectorResize = (e: React.PointerEvent) => {
    e.preventDefault();
    const startX = e.clientX;
    const startW = inspectorWidth;
    setResizingInspector(true);
    const onMove = (ev: PointerEvent) => {
      const next = Math.max(300, Math.min(580, startW + (startX - ev.clientX)));
      setInspectorWidth(next);
    };
    const onUp = () => {
      setResizingInspector(false);
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
  };

  const unit = WORKSPACES.find((w) => w.id === state.workspace)?.unit ?? '—';
  const ph = state.physics;
  const isOverlayPaused = state.workspace === 'library' || state.libraryOpen;
  const activeRightPanelWidth =
    state.workspace === 'library'
      ? 0
      : state.workspace === 'logic'
        ? 404
        : state.workspace === 'board'
          ? 348
          : state.inspectorOpen
            ? inspectorWidth
            : 0;

  // Pause the Three.js render loop whenever an opaque full-screen 2D overlay is active.
  useEffect(() => {
    renderPausedRef.current = isOverlayPaused;
    if (isOverlayPaused) renderLoopCtlRef.current?.stop();
    else renderLoopCtlRef.current?.start();
  }, [isOverlayPaused]);

  return (
    <div style={{ width: '100%', height: '100vh', boxSizing: 'border-box', position: 'relative', overflow: 'hidden',
      display: 'flex', flexDirection: 'column', paddingTop: 0, background: 'var(--ep-bg-void)' }}>
      {/* CAD toolbar */}
            <CadMenuBar
        workspaces={WORKSPACES}
        activeWorkspace={state.workspace}
        onSelectWorkspace={(id) => selectWorkspaceWithSync(id as WorkspaceId)}
        playing={state.playing}
        onTogglePlay={() => {
          const next = !store.get().playing;
          store.set({ playing: next });
          if (next) physicsClient.resume();
          else physicsClient.pauseSimulation();
        }}
        onStep={() => physicsClient.stepOnce()}
        onReset={() => {
          physicsClient.reset();
          worldRef.current?.clearFailureVisuals();
        }}
        onSave={() => { void saveProjectAction(); }}
        onOpen={() => { void openProjectAction(); }}
        peelMode={state.peelMode}
        onTogglePeel={() => {
          const next = store.get().peelMode === 'assembled' ? 'exploded' : 'assembled';
          store.set({ peelMode: next });
        }}
        thermalView={state.thermalView}
        onToggleThermal={() => {
          const on = !store.get().thermalView;
          store.set({ thermalView: on });
          bundleRef.current?.world.setThermalView(on);
        }}
        ortho={state.ortho}
        onToggleOrtho={() => store.set({ ortho: !state.ortho })}
        inspectorOpen={state.inspectorOpen}
        onToggleInspector={() => store.set({ inspectorOpen: !store.get().inspectorOpen })}
        dockOpen={state.dockOpen}
        onOpenDockTab={(tab) => {
          if (tab === 'v6studio') window.dispatchEvent(new CustomEvent('ep:open-v6-studio'));
          else if (tab === 'confidence') window.dispatchEvent(new CustomEvent('ep:open-confidence-dock'));
          else if (tab === 'logic') window.dispatchEvent(new CustomEvent('ep:open-logic-analyzer'));
          else window.dispatchEvent(new CustomEvent('ep:open-oscilloscope'));
        }}
        graphicsPreset={state.graphicsPreset}
        onChangePreset={(next) => {
          store.set({ graphicsPreset: next });
          flashToast(`Graphics preset: ${next.toUpperCase()}`);
        }}
        fps={state.fps}
        kernelLabel={kernelStatus.label}
        kernelTone={
          kernelStatus.state === 'error'
            ? 'err'
            : kernelStatus.state === 'refused'
              ? 'warn'
              : kernelStatus.backend === 'native-rust' || kernelStatus.backend === 'wasm'
                ? 'ok'
                : 'muted'
        }
        kernelTitle={kernelStatus.lastRefusalReason ?? kernelStatus.error ?? kernelStatus.label}
        integrityText={
          state.integrity.done
            ? `SHA-256 ${state.integrity.verified}/${state.integrity.total}${state.integrity.allVerified ? ' ✓' : ' ✗'}`
            : 'SHA-256 …'
        }
        integrityOk={state.integrity.allVerified}
        bannerText={state.toast ?? (state.projectStatus?.kind === 'refused' ? state.projectStatus.message : null)}
        activeProjectName={state.projectStatus && state.projectStatus.kind !== 'refused' ? state.projectStatus.name : null}
        activeProjectSha={state.projectStatus && state.projectStatus.kind !== 'refused' ? state.projectStatus.sha : null}
        recorderSlot={<RecorderControl viewport={bundleRef} renderHook={recorderRender} />}
        academySlot={<Suspense fallback={null}><AcademyDrawer progress={academyProgress} buttonStyle={{ ...toolBtn, height: 24, padding: '2px 8px', fontSize: 11.5 }} /></Suspense>}
      />

      <div style={{ display: 'flex', flex: '1 1 0', minHeight: 0, overflow: 'hidden' }}>
        <CadToolRail
          activeTool={state.activeTool}
          onSelectTool={(tool) => store.set({ activeTool: tool })}
          peelActive={state.peelMode === 'exploded'}
          onTogglePeel={() => {
            const next = store.get().peelMode === 'assembled' ? 'exploded' : 'assembled';
            store.set({ peelMode: next });
          }}
          thermalActive={state.thermalView}
          onToggleThermal={() => {
            const on = !store.get().thermalView;
            store.set({ thermalView: on });
            bundleRef.current?.world.setThermalView(on);
          }}
          orthoActive={state.ortho}
          onToggleOrtho={() => store.set({ ortho: !state.ortho })}
          inspectorOpen={state.inspectorOpen}
          onToggleInspector={() => store.set({ inspectorOpen: !store.get().inspectorOpen })}
          dockOpen={state.dockOpen}
          onToggleInstruments={() => {
            if (store.get().dockOpen) store.set({ dockOpen: false });
            else window.dispatchEvent(new CustomEvent('ep:open-v6-studio'));
          }}
        />

      <div data-inspector-open={state.inspectorOpen ? 'true' : 'false'} style={{ position: 'relative', flex: '1 1 0', minWidth: 0, minHeight: 0, overflow: 'hidden', ['--cad-inspector-w' as string]: activeRightPanelWidth > 0 ? `${activeRightPanelWidth}px` : '0px' }}>
        <div ref={mountRef} data-testid="cad-viewport" style={{ position: 'absolute', inset: 0, overflow: 'hidden' }} />
        <div id="ep-center-stage-host" style={{ position: 'absolute', inset: 0, pointerEvents: 'none', zIndex: 88 }} />

        {state.workspace !== 'library' && !(state.workspace === 'board' && boardStage.visible && boardStage.layout === 'full') && (
          <MultiScaleBreadcrumbBar
            activeWorkspace={state.workspace}
            drilldown={state.drilldown}
            leftOffsetCss={
              state.workspace === 'board' && boardStage.visible && boardStage.layout === 'split'
                ? 'calc(100% - 348px - 34% + 8px)'
                : '12px'
            }
            rightOffsetPx={activeRightPanelWidth}
            compact={state.workspace === 'board' && boardStage.visible && boardStage.layout === 'split'}
            onNavigateLevel={(level, opts) => applyMultiScaleTransition(level, opts)}
            onStepUp={() => {
              const up = stepScaleUp(store.get().drilldown, { railVoltageV: store.get().vddSlider, scratchpad: store.get().scratchpad });
              applyMultiScaleTransition(up.state.level, { branch: up.state.branch, deviceTrack: up.state.deviceTrack });
            }}
            onStepDown={() => {
              const dn = stepScaleDown(store.get().drilldown, { railVoltageV: store.get().vddSlider, scratchpad: store.get().scratchpad });
              applyMultiScaleTransition(dn.state.level, { branch: dn.state.branch, deviceTrack: dn.state.deviceTrack });
            }}
          />
        )}

        {/* Axis units are displayed in the unified bottom status bar */}

        {/* Hover callout — replaces all permanent floating labels */}
        {state.hover && (
          <div
            style={{
              position: 'fixed',
              left: state.hover.x + 14,
              top: state.hover.y + 14,
              background: 'rgba(20,23,28,0.95)',
              border: '1px solid #3a4250',
              color: '#eceff4',
              padding: '5px 9px',
              borderRadius: 6,
              fontSize: 11.5,
              fontFamily: 'monospace',
              zIndex: 140,
              pointerEvents: 'none',
            }}
          >
            <b>{state.hover.name}</b>
            {state.hover.meta && <div style={{ color: '#8fa0b4' }}>{state.hover.meta}</div>}
          </div>
        )}

        {/* Right property inspector (starts collapsed) */}
        <div
          className="ep-scroll"
          style={{
            position: 'absolute', top: 0, right: 0, width: inspectorWidth, bottom: 0,
            background: 'var(--ep-bg-panel)', borderLeft: '1px solid var(--ep-border-hairline)',
            boxShadow: state.inspectorOpen ? 'var(--ep-shadow-panel)' : 'none',
            transform: state.inspectorOpen ? 'translateX(0)' : 'translateX(100%)',
            transition: resizingInspector ? 'none' : 'transform 0.22s cubic-bezier(0.25, 0.46, 0.45, 0.94)',
            padding: '10px 12px', zIndex: 90, overflowY: 'auto', boxSizing: 'border-box',
          }}
        >
          <div
            className="cad-splitter-v"
            data-dragging={resizingInspector ? 'true' : 'false'}
            onPointerDown={startInspectorResize}
            onDoubleClick={() => setInspectorWidth(364)}
            title="Drag to resize inspector (double-click to reset)"
          />
          <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 10, paddingBottom: 8, borderBottom: '1px solid var(--ep-border-hairline)' }}>
            <h3 style={{ color: 'var(--ep-text-primary)', margin: 0, fontSize: 12, fontWeight: 600, letterSpacing: '0.04em', textTransform: 'uppercase' }}>
              {WORKSPACES.find((w) => w.id === state.workspace)?.name ?? 'Inspector'}
            </h3>
            <button
              onClick={() => store.set({ inspectorOpen: false })}
              style={{ background: 'var(--ep-bg-elevated)', border: '1px solid var(--ep-border-hairline)', color: 'var(--ep-text-secondary)', cursor: 'pointer', fontSize: 12, borderRadius: 4, padding: '1px 7px' }}
              title="Close (Esc)"
            >
              ✕
            </button>
          </div>
          <Suspense fallback={<div style={{ color: 'var(--ep-text-secondary)', fontSize: 12, padding: 10 }}>Loading studio...</div>}>
            {(state.workspace === 'logic' || state.workspace === 'board') && (
              <FreeformScratchpadPanel workspace={state.workspace} state={state} onSaveProject={() => void saveProjectAction()} />
            )}
            <InspectorPanels bay={state.workspace === 'quantum' ? 1 : state.workspace === 'silicon' ? 2 : state.workspace === 'soc' ? 3 : state.workspace === 'multiphysics' ? 4 : 5} state={state} dispatch={(patch) => store.set(patch)} />
          </Suspense>
        </div>

        {/* Logic & Custom ICs workspace (WP-8.2) */}
        {state.workspace === 'logic' && (
          <Suspense fallback={null}>
            <LogicStudio onClose={() => store.set({ workspace: 'quantum' })} />
          </Suspense>
        )}

        {/* Embedded & Board Lab workspace (WP-10.1) */}
        {state.workspace === 'board' && (
          <Suspense fallback={null}>
            <BoardStudio onClose={() => store.set({ workspace: 'quantum' })} />
          </Suspense>
        )}

        {/* Reference Library workspace: mounted engineering specification browser (WP-7.5) */}
        {state.workspace === 'library' && (
          <Suspense fallback={null}>
            <LibraryOverlay mode="workspace" onClose={() => store.set({ workspace: 'quantum' })} />
          </Suspense>
        )}

        {/* Docked right-edge Properties handle when inspector is collapsed */}
        {!state.inspectorOpen && (state.workspace === 'quantum' || state.workspace === 'silicon' || state.workspace === 'soc' || state.workspace === 'multiphysics') && (
          <button
            data-testid="expand-properties-handle"
            className="ep-glass-hud"
            onClick={() => store.set({ inspectorOpen: true })}
            style={{
              position: 'absolute',
              top: '50%',
              right: 0,
              transform: 'translateY(-50%)',
              writingMode: 'vertical-rl',
              textOrientation: 'mixed',
              display: 'flex',
              alignItems: 'center',
              justifyContent: 'center',
              width: 24,
              lineHeight: 1,
              color: 'var(--ep-text-primary)',
              borderRight: 'none',
              borderRadius: '6px 0 0 6px',
              padding: '10px 0',
              fontSize: 11,
              fontWeight: 600,
              letterSpacing: '0.04em',
              cursor: 'pointer',
              zIndex: 85,
            }}
            title="Expand Properties Inspector"
          >
            ◀ Properties
          </button>
        )}

        {/* Calibrated Thermal Legend (when Thermal T is active) */}
        {state.thermalView && state.workspace !== 'library' && (
          <ThermalLegend fallbackTempC={state.physics?.traceC} dockOpen={state.dockOpen} />
        )}

        {/* Bottom instrument dock */}
        <Suspense fallback={null}><BottomDock /></Suspense>
      </div>
      </div>

      {/* Desktop Command Palette (Ctrl+K) */}
      <CommandPalette />

      {/* ViewCube gizmo (top-right of visible viewport, clear of right studio inspector) */}
      <ViewCube
        paused={isOverlayPaused}
        rightOffsetPx={activeRightPanelWidth > 0 ? activeRightPanelWidth + 18 : 18}
        getCameraQuaternion={() => {
          const cam = bundleRef.current?.renderer.activeCamera;
          const q = new THREE.Quaternion();
          if (cam) {
            const m = new THREE.Matrix4().lookAt(cam.position, new THREE.Vector3(0, 0, 0), cam.up);
            q.setFromRotationMatrix(m);
          }
          return q;
        }}
        onView={(dir, up) => {
          bundleRef.current?.rig.setPresetView(dir, up);
        }}
      />

      {/* Bay 5 library overlay (modal when opened outside Reference Library workspace) */}
      {state.libraryOpen && state.workspace !== 'library' && (
        <Suspense fallback={null}>
          <LibraryOverlay mode="modal" onClose={() => store.set({ libraryOpen: false })} />
        </Suspense>
      )}

      <footer
        data-testid="cad-status-bar"
        style={{
          flexShrink: 0, minHeight: 30, boxSizing: 'border-box',
          background: 'var(--ep-bg-panel)', borderTop: '1px solid var(--ep-border-hairline)',
          display: 'flex', alignItems: 'center', flexWrap: 'wrap', gap: '4px 12px', padding: '4px 12px', zIndex: 130,
          color: 'var(--ep-text-secondary)', fontSize: 11, fontFamily: 'var(--ep-font-sans)',
        }}
      >
        <span className="ep-mono-num">
          X {state.cursor ? state.cursor.x.toFixed(3) : '—'} · Y {state.cursor ? state.cursor.y.toFixed(3) : '—'} · Z{' '}
          {state.cursor ? state.cursor.z.toFixed(3) : '—'} {unit}
        </span>
        <span style={{ color: 'var(--ep-text-muted)' }}>
          tool: <span className="ep-mono-num" style={{ color: 'var(--ep-text-secondary)' }}>{state.activeTool}</span>
        </span>
        <span style={{ color: 'var(--ep-border-strong)' }}>|</span>
        <LiveStatusTelemetry fallback={ph} />
        <div style={{ flex: 1 }} />
        {/* WP-1.6 — admission refusals surface in the status bar too. */}
        {kernelStatus.lastRefusalReason && (
          <span
            data-testid="kernel-refusal-badge"
            title={kernelStatus.lastRefusalReason}
            className="ep-mono-num"
            style={{
              flexShrink: 0,
              color: 'var(--ep-err)',
              fontSize: 10.5,
              fontWeight: 600,
              padding: '1px 6px',
              borderRadius: 'var(--ep-radius-sm)',
              border: '1px solid var(--ep-err-border)',
              background: 'var(--ep-err-soft)',
            }}
          >
            REFUSED: {kernelStatus.lastRefusalReason}
          </span>
        )}
        <AdmissionBanner compact />
        <span style={{ color: 'var(--ep-text-muted)', fontSize: 11 }}>
          {WORKSPACES.find((w) => w.id === state.workspace)?.name}
        </span>
        <div style={{ display: 'flex', alignItems: 'center', gap: 6, marginLeft: 4, flexShrink: 0 }}>
          <label
            style={{
              display: 'inline-flex',
              alignItems: 'center',
              gap: 5,
              fontSize: 10.5,
              color: 'var(--ep-text-secondary)',
              whiteSpace: 'nowrap',
            }}
            title="Graphics Quality (Ultra / High / Medium / Low)"
          >
            <span>Quality:</span>
            <select
              data-testid="graphics-preset-select"
              aria-label="Graphics quality preset"
              value={state.graphicsPreset}
              onChange={(e) => {
                const next = e.target.value as QualityLevel;
                store.set({ graphicsPreset: next });
                flashToast(`Graphics preset: ${next.toUpperCase()}`);
              }}
              style={{
                height: 20,
                fontSize: 10.5,
                fontWeight: 500,
                background: 'var(--ep-bg-elevated)',
                color: 'var(--ep-text-primary)',
                border: '1px solid var(--ep-border-strong)',
                borderRadius: 'var(--ep-radius-sm)',
                padding: '0 6px',
                cursor: 'pointer',
              }}
            >
              <option value="ultra">Ultra</option>
              <option value="high">High</option>
              <option value="medium">Medium</option>
              <option value="low">Low</option>
            </select>
          </label>
          <button
            data-testid="wp94-open-dock-btn"
            onClick={() => window.dispatchEvent(new CustomEvent('ep:open-confidence-dock'))}
            style={{
              background: 'var(--ep-accent-soft)',
              color: 'var(--ep-accent-text)',
              border: '1px solid var(--ep-accent-border)',
              borderRadius: 'var(--ep-radius-sm)',
              padding: '1px 8px',
              fontSize: 10.5,
              fontWeight: 600,
              cursor: 'pointer',
              height: 20,
              whiteSpace: 'nowrap',
            }}
            title="Open Build Confidence & Monte Carlo Yield Dashboard"
          >
            Build Confidence %
          </button>
          {!state.dockOpen && <BundleExporter state={state} />}
        </div>
      </footer>
    </div>
  );
}

const toolBtn: React.CSSProperties = {
  flexShrink: 0,
  whiteSpace: 'nowrap',
  background: 'var(--ep-bg-elevated)',
  color: 'var(--ep-text-primary)',
  border: '1px solid var(--ep-border-strong)',
  borderRadius: 'var(--ep-radius-sm)',
  padding: '3px 9px',
  cursor: 'pointer',
  fontSize: 11.5,
};
