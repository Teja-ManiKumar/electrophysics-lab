import React, { useEffect, useMemo, useRef, useState } from 'react';
import { kernelClient } from '../../desktop/kernelClient.js';
import { desktopBridge } from '../../desktop/bridge.js';
import { flashToast, setCrossProbe, store } from '../../state/store.js';
import { applyForwardAnnotation, diffSchematicAndPcb } from '../../bays/board/schematicSync.js';
import {
  PCB_NET_CLASSES,
  PCB_PACKAGE_CATALOG,
  buildPcbFromSchematicNetlist,
  computePcbRevisionHash,
  createPlacedFootprint,
  deriveNetMaxVoltageV,
  nextUniqueRefdes,
  ensurePcbUuids,
  createCadUuid,
  createUsbMcu4LayerPreset,
  getAbsolutePads,
  makeGroundPour,
  makeStackup,
  type CopperLayerId,
  type PcbAssembly,
} from '../../bays/board/pcbLayoutModel.mjs';

interface RatsnestAirwire {
  net: string;
  fromId: string;
  toId: string;
  x1Mm: number;
  y1Mm: number;
  x2Mm: number;
  y2Mm: number;
  lengthMm: number;
}

interface DrcViolation {
  kind: string;
  message: string;
  xMm: number;
  yMm: number;
  measuredMm: number;
  limitMm: number;
}

interface FabState {
  boardRevision: string;
  signoffPass: boolean;
  unroutedCount: number;
  ratsnest: RatsnestAirwire[];
  violations: DrcViolation[];
  bundleSha256: string;
  zipBytes: number;
  zipBase64: string | null;
  gerberFCu: string;
  gerberFPaste: string;
  excellonDrl: string;
  bomCsv: string;
  cplCsv: string;
  pourSummary: Array<{ id: string; net: string; layer: string; planeCapacitancePf: number }>;
}

interface SipiDiffPairItem {
  name: string;
  zDiffOhm: number;
  targetZDiffOhm: number;
  skewPs: number;
  maxSkewPs: number;
  pass: boolean;
}

interface SipiReportState {
  boardRevision?: string;
  drcClean: boolean;
  drcViolationCount: number;
  gerberValid: boolean;
  excellonValid: boolean;
  siPass: boolean;
  piPass: boolean;
  thermalPass: boolean;
  overallSignoffPass: boolean;
  blockingReasons: string[];
  worstCrosstalkKb: number;
  worstTempC: number;
  worstIrDropV: number;
  channel: {
    net: string;
    z0Ohm: number;
    tPdPs: number;
    s21At1ghzDb: number;
    s11At1ghzDb: number;
    sParams: Array<{ freqMhz: number; s21Db: number; s11Db: number }>;
  };
  diffPairs: SipiDiffPairItem[];
  pdn: {
    railNet: string;
    zTargetOhm: number;
    zPeakOhm: number;
    zPeakFreqMhz: number;
    sweep: Array<{ freqKhz: number; zMagOhm: number; zTargetOhm: number }>;
  };
}

interface Props {
  schematicNetlist: unknown;
}

type PcbTool = 'select' | 'route' | 'via' | 'place';

const LAYER_COLORS: Record<CopperLayerId, string> = {
  FCu: '#ef4444',
  In1Cu: '#22c55e',
  In2Cu: '#f59e0b',
  BCu: '#3b82f6',
};

function snapMm(val: number, grid: number): number {
  return Math.round(val / grid) * grid;
}

export function PcbEditorPanel({ schematicNetlist }: Props): React.ReactElement {
  const [pcbEmptyForProject, setPcbEmptyForProject] = useState<string | null>(() => {
    const cur = store.get();
    if (!cur.board.pcbAssembly && cur.projectStatus?.kind === 'opened' && cur.projectStatus.hasPcbAssembly === false) {
      return cur.projectStatus.name;
    }
    return null;
  });
  const [assembly, setAssemblyState] = useState<PcbAssembly>(() => {
    const saved = store.get().board.pcbAssembly as PcbAssembly | null | undefined;
    return ensurePcbUuids(
      saved && saved.board && Array.isArray(saved.footprints)
        ? saved
        : createUsbMcu4LayerPreset()
    );
  });
  const assemblyRef = useRef<PcbAssembly>(assembly);
  assemblyRef.current = assembly;
  const boardRevision = useMemo(() => computePcbRevisionHash(assembly), [assembly]);
  const boardRevisionRef = useRef<string>(boardRevision);
  boardRevisionRef.current = boardRevision;
  const manufactureReqRef = useRef<number>(0);

  const setAssembly = (nextOrUpdater: PcbAssembly | ((prev: PcbAssembly) => PcbAssembly)) => {
    const rawNext = typeof nextOrUpdater === 'function'
      ? (nextOrUpdater as (p: PcbAssembly) => PcbAssembly)(assemblyRef.current)
      : nextOrUpdater;
    const next = ensurePcbUuids(rawNext);
    const nextRev = computePcbRevisionHash(next);
    assemblyRef.current = next;
    boardRevisionRef.current = nextRev;
    setPcbEmptyForProject(null);
    setAssemblyState(next);
    setFab((f) => (f && f.boardRevision === nextRev ? f : null));
    setSipi((s) => (s && s.boardRevision === nextRev ? s : null));
    const curBoard = store.get().board;
    const nextRecord = next as unknown as Record<string, unknown>;
    if (curBoard.pcbAssembly !== nextRecord) {
      store.set({ board: { ...curBoard, pcbAssembly: nextRecord } });
    }
  };
  const [kicadPreview, setKicadPreview] = useState<string | null>(null);
  const liveSyncDiff = useMemo(() => diffSchematicAndPcb(schematicNetlist, assembly), [schematicNetlist, assembly]);
  const kicadInputRef = useRef<HTMLInputElement | null>(null);
  const vnaInputRef = useRef<HTMLInputElement | null>(null);
  const [vnaResult, setVnaResult] = useState<{
    name: string;
    ports: number;
    pointCount: number;
    fMinGhz: number;
    fMaxGhz: number;
    passivePass: boolean;
    maxSingularValue: number;
    overlapPoints: number;
    s21RmseDb: number | null;
    s11RmseDb: number | null;
    validationTier: string;
    notes: string;
  } | null>(null);
  const [vnaError, setVnaError] = useState<string | null>(null);

  const importVnaTouchstoneText = async (text: string, filename: string) => {
    setVnaError(null);
    const ports = /\.s1p$/i.test(filename) ? 1 : 2;
    const simPoints = sipi?.channel.sParams.map((p) => ({
      freqMhz: p.freqMhz,
      s11Mag: Math.pow(10, p.s11Db / 20),
      s11Db: p.s11Db,
      s21Mag: Math.pow(10, p.s21Db / 20),
      s21Db: p.s21Db,
      passiveSum: Math.pow(10, p.s11Db / 10) + Math.pow(10, p.s21Db / 10),
    }));
    const resp = await kernelClient.dispatch('board', {
      kind: 'pcbTouchstoneCompare',
      touchstoneText: text,
      ports,
      simPoints: simPoints && simPoints.length >= 2 ? simPoints : undefined,
    });
    if (!resp.admitted || !resp.data) {
      setVnaResult(null);
      setVnaError(resp.reason ?? 'Touchstone import refused');
      flashToast(`VNA import refused: ${resp.reason ?? 'invalid file'}`);
      return;
    }
    const d = resp.data as {
      parsed: { ports: number; pointCount: number; fMinGhz: number; fMaxGhz: number; passivePass: boolean; maxSingularValue: number };
      overlapPoints: number;
      s21RmseDb: number | null;
      s11RmseDb: number | null;
      validationTier: string;
      notes: string;
    };
    setVnaResult({
      name: filename,
      ports: d.parsed.ports,
      pointCount: d.parsed.pointCount,
      fMinGhz: d.parsed.fMinGhz,
      fMaxGhz: d.parsed.fMaxGhz,
      passivePass: d.parsed.passivePass,
      maxSingularValue: d.parsed.maxSingularValue,
      overlapPoints: d.overlapPoints,
      s21RmseDb: d.s21RmseDb,
      s11RmseDb: d.s11RmseDb,
      validationTier: d.validationTier,
      notes: d.notes,
    });
    setPreviewTab('sipi');
    flashToast(`Loaded VNA ${filename} (${d.parsed.pointCount} pts, passive=${d.parsed.passivePass})`);
  };

  const openKicadWithNativeFallback = async () => {
    const dlg = await desktopBridge.openNativeFileDialog({
      title: 'Import .kicad_pcb Board',
      filters: [{ name: 'PCB Layout', extensions: ['kicad_pcb', 'txt'] }],
    });
    if (dlg.available) {
      if (dlg.cancelled || !dlg.accepted || !dlg.path) return;
      const rf = await desktopBridge.readProjectFile(dlg.path);
      if (rf.ok) {
        await importKicadPcbText(rf.text, rf.name.replace(/\.kicad_pcb$/i, ''));
      } else {
        flashToast(`PCB read failed: ${rf.reason ?? 'unknown error'}`);
      }
      return;
    }
    kicadInputRef.current?.click();
  };

  const openVnaWithNativeFallback = async () => {
    const dlg = await desktopBridge.openNativeFileDialog({
      title: 'Import Touchstone VNA Sweep (.s1p / .s2p)',
      filters: [{ name: 'Touchstone S-Parameters', extensions: ['s2p', 's1p'] }],
    });
    if (dlg.available) {
      if (dlg.cancelled || !dlg.accepted || !dlg.path) return;
      const rf = await desktopBridge.readProjectFile(dlg.path);
      if (rf.ok) {
        await importVnaTouchstoneText(rf.text, rf.name);
      } else {
        setVnaError(rf.reason ?? 'VNA read failed');
      }
      return;
    }
    vnaInputRef.current?.click();
  };
  const [tool, setTool] = useState<PcbTool>('select');
  const [activeLayer, setActiveLayer] = useState<CopperLayerId>('FCu');
  const [gridMm, setGridMm] = useState<number>(1.0);
  const [netClassId, setNetClassId] = useState<string>('Default');
  const [activeNet, setActiveNet] = useState<string>('3V3');
  const [horizFirst, setHorizFirst] = useState<boolean>(true);
  const [placePkg, setPlacePkg] = useState<string>('Smd0805');
  const [selectedRef, setSelectedRef] = useState<string | null>('U2');
  const [selectedSegId, setSelectedSegId] = useState<string | null>(null);
  const [selectedViolationIdx, setSelectedViolationIdx] = useState<number | null>(null);
  const [draggingRef, setDraggingRef] = useState<string | null>(null);
  const [routeStart, setRouteStart] = useState<{ xMm: number; yMm: number; net: string } | null>(null);
  const [visibleLayers, setVisibleLayers] = useState({
    FCu: true,
    In1Cu: true,
    In2Cu: true,
    BCu: true,
    Silk: true,
    Ratsnest: true,
    Courtyard: false,
  });
  const [fab, setFab] = useState<FabState | null>(null);
  const [sipi, setSipi] = useState<SipiReportState | null>(null);
  const [busy, setBusy] = useState<boolean>(false);
  const [previewTab, setPreviewTab] = useState<'drc' | 'sipi' | 'fcu' | 'paste' | 'drl' | 'bom' | 'cpl'>('drc');
  const svgRef = useRef<SVGSVGElement | null>(null);

  const netClass = useMemo(
    () => PCB_NET_CLASSES.find((n) => n.id === netClassId) ?? PCB_NET_CLASSES[0],
    [netClassId]
  );

  // Sync live PCB layout + DRC violations into the 3D BayBoard viewport
  useEffect(() => {
    window.dispatchEvent(
      new CustomEvent('ep:pcb-layout-sync', {
        detail: {
          assembly,
          violations: fab?.violations ?? [],
          activeLayer,
        },
      })
    );
  }, [assembly, fab, activeLayer]);

  // Track 5C: Closed-Loop SI/PI (S-Params, Diff Pair, PDN Z(f)) + Fab Signoff
  const runSipiSignoff = async (targetAsm: PcbAssembly = assemblyRef.current, notify = true) => {
    const targetRev = computePcbRevisionHash(targetAsm);
    setBusy(true);
    try {
      await kernelClient.init();
      const resp = await kernelClient.dispatch('board', {
        kind: 'pcbSipiSignoff',
        assembly: targetAsm as unknown as Record<string, unknown>,
      });
      if (boardRevisionRef.current !== targetRev) return;
      if (!resp.admitted || !resp.data) {
        flashToast(resp.reason ?? 'SI/PI signoff refused');
        return;
      }
      const data = { ...(resp.data as unknown as SipiReportState), boardRevision: targetRev };
      setSipi(data);
      setPreviewTab('sipi');
      if (notify) {
        flashToast(
          data.overallSignoffPass
            ? 'SI/PI + Fab Signoff: PASS'
            : `SI/PI Signoff Blocked (${data.blockingReasons.length} issue)`
        );
      }
    } finally {
      setBusy(false);
    }
  };

  // Run WASM DRC + Ratsnest + Manufacturing bundle
  const runManufacture = async (targetAsm: PcbAssembly = assemblyRef.current, notify = true) => {
    const targetRev = computePcbRevisionHash(targetAsm);
    const reqId = ++manufactureReqRef.current;
    setBusy(true);
    try {
      await kernelClient.init();
      const resp = await kernelClient.dispatch('board', {
        kind: 'pcbManufacture',
        assembly: targetAsm as unknown as Record<string, unknown>,
        includeZipBase64: true,
      });
      if (reqId !== manufactureReqRef.current || boardRevisionRef.current !== targetRev) return;
      if (!resp.admitted || !resp.data) {
        flashToast(resp.reason ?? 'PCB manufacture refused');
        return;
      }
      const d = resp.data as Record<string, any>;
      const b = d.bundle ?? {};
      const drc = b.drc ?? {};
      const coreViolations: DrcViolation[] = (drc.coreViolations ?? []).map((v: any) => ({
        kind: String(v.kind ?? 'CoreBoardRule'),
        message: String(v.message ?? 'Board DRC error'),
        xMm: Number(v.x_mm ?? v.xMm ?? targetAsm.board.width_mm / 2),
        yMm: Number(v.y_mm ?? v.yMm ?? targetAsm.board.height_mm / 2),
        measuredMm: Number(v.measured_mm ?? v.measuredMm ?? 0),
        limitMm: Number(v.limit_mm ?? v.limitMm ?? 0),
      }));
      const asmViolations: DrcViolation[] = (drc.violations ?? []).map((v: any) => ({
        kind: String(v.kind ?? 'AssemblyDrc'),
        message: String(v.message ?? 'Assembly DRC error'),
        xMm: Number(v.xMm ?? v.x_mm ?? 0),
        yMm: Number(v.yMm ?? v.y_mm ?? 0),
        measuredMm: Number(v.measuredMm ?? v.measured_mm ?? 0),
        limitMm: Number(v.limitMm ?? v.limit_mm ?? 0),
      }));

      const nextFab: FabState = {
        boardRevision: targetRev,
        signoffPass: Boolean(b.signoffPass),
        unroutedCount: Number(d.unroutedCount ?? 0),
        ratsnest: (d.ratsnest ?? []) as RatsnestAirwire[],
        violations: [...coreViolations, ...asmViolations],
        bundleSha256: String(b.bundleSha256 ?? ''),
        zipBytes: Number(d.zipBytes ?? 0),
        zipBase64: typeof d.zipBase64 === 'string' ? d.zipBase64 : null,
        gerberFCu: String(b.gerberFCu ?? ''),
        gerberFPaste: String(b.gerberFPaste ?? ''),
        excellonDrl: String(b.excellonDrl ?? ''),
        bomCsv: String(b.bomCsv ?? ''),
        cplCsv: String(b.cplCsv ?? ''),
        pourSummary: (b.pours ?? []).map((p: any) => ({
          id: String(p.id),
          net: String(p.net),
          layer: String(p.layer),
          planeCapacitancePf: Number(p.planeCapacitancePf ?? 0),
        })),
      };
      setFab(nextFab);
      if (notify) {
        flashToast(
          nextFab.signoffPass
            ? `PCB Signoff PASS · ${nextFab.unroutedCount} airwires · ${(nextFab.zipBytes / 1024).toFixed(1)} KB .zip ready`
            : `PCB DRC: ${nextFab.violations.length} violation(s) flagged`
        );
      }
    } catch (err) {
      flashToast(err instanceof Error ? err.message : 'WASM pcbManufacture failed');
    } finally {
      setBusy(false);
    }
  };

  // Auto-evaluate initial layout once mounted and sync with persisted store snapshots
  useEffect(() => {
    const initState = store.get();
    const curBoard = initState.board;
    const openedWithoutPcb =
      !curBoard.pcbAssembly &&
      initState.projectStatus?.kind === 'opened' &&
      initState.projectStatus.hasPcbAssembly === false;
    if (openedWithoutPcb) {
      setPcbEmptyForProject(initState.projectStatus?.name ?? 'loaded project');
    } else {
      if (!curBoard.pcbAssembly) {
        store.set({ board: { ...curBoard, pcbAssembly: assemblyRef.current as unknown as Record<string, unknown> } });
      }
      void runManufacture(assemblyRef.current, false);
    }
    return store.subscribe(() => {
      const snap = store.get();
      const saved = snap.board.pcbAssembly as PcbAssembly | null | undefined;
      if (!saved || !saved.board || !Array.isArray(saved.footprints)) {
        if (snap.projectStatus?.kind === 'opened' && snap.projectStatus.hasPcbAssembly === false) {
          setPcbEmptyForProject(snap.projectStatus.name);
        }
        return;
      }
      const savedRev = computePcbRevisionHash(saved);
      if (savedRev !== boardRevisionRef.current) {
        assemblyRef.current = saved;
        boardRevisionRef.current = savedRev;
        setPcbEmptyForProject(null);
        setAssemblyState(saved);
        setFab(null);
        setSipi(null);
        void runManufacture(saved, false);
      }
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const toBoardMm = (ev: React.MouseEvent<SVGSVGElement>): { xMm: number; yMm: number } => {
    const svg = svgRef.current;
    if (!svg) return { xMm: 0, yMm: 0 };
    const rect = svg.getBoundingClientRect();
    const pad = 4;
    const vbW = assembly.board.width_mm + pad * 2;
    const vbH = assembly.board.height_mm + pad * 2;
    const nx = ((ev.clientX - rect.left) / Math.max(1, rect.width)) * vbW - pad;
    const ny = ((ev.clientY - rect.top) / Math.max(1, rect.height)) * vbH - pad;
    return {
      xMm: Math.max(1, Math.min(assembly.board.width_mm - 1, snapMm(nx, gridMm))),
      yMm: Math.max(1, Math.min(assembly.board.height_mm - 1, snapMm(ny, gridMm))),
    };
  };

  const handleCanvasClick = async (ev: React.MouseEvent<SVGSVGElement>) => {
    const pt = toBoardMm(ev);

    if (tool === 'place') {
      const spec = PCB_PACKAGE_CATALOG.find((p) => p.id === placePkg) ?? PCB_PACKAGE_CATALOG[0];
      const nextRef = nextUniqueRefdes(assembly.footprints, spec.prefix);
      const fp = createPlacedFootprint({
        refdes: nextRef,
        value: spec.defaultVal,
        mpn: spec.defaultMpn,
        pkg: spec.id,
        xMm: pt.xMm,
        yMm: pt.yMm,
        pinNets: { '1': activeNet, '2': 'GND' },
      });
      const next = { ...assembly, footprints: [...assembly.footprints, fp] };
      setAssembly(next);
      setSelectedRef(fp.refdes);
      setTool('select');
      void runManufacture(next, false);
      return;
    }

    if (tool === 'via') {
      const via = {
        uuid: createCadUuid('via'),
        id: `V_${assembly.board.vias.length + 1}`,
        net: activeNet,
        x_mm: pt.xMm,
        y_mm: pt.yMm,
        drill_mm: netClass.viaDrillMm,
        pad_diameter_mm: netClass.viaDiamMm,
      };
      const next: PcbAssembly = {
        ...assembly,
        board: { ...assembly.board, vias: [...assembly.board.vias, via] },
      };
      setAssembly(next);
      setActiveLayer((prev) => (prev === 'FCu' ? 'BCu' : 'FCu'));
      flashToast(`Dropped via ${via.id} (${activeNet}) → switched layer`);
      void runManufacture(next, false);
      return;
    }

    if (tool === 'route') {
      if (!routeStart) {
        setRouteStart({ xMm: pt.xMm, yMm: pt.yMm, net: activeNet });
        return;
      }
      try {
        await kernelClient.init();
        const resp = await kernelClient.dispatch('board', {
          kind: 'pcbRoute45',
          idPrefix: `T_${assembly.board.segments.length + 1}`,
          net: routeStart.net,
          layer: activeLayer,
          widthMm: netClass.widthMm,
          isPowerNet: netClass.isPower,
          maxVoltageV: deriveNetMaxVoltageV(routeStart.net, assembly, store.get().board.supplyV, store.get().board.simulatedNetVoltages),
          x1Mm: routeStart.xMm,
          y1Mm: routeStart.yMm,
          x2Mm: pt.xMm,
          y2Mm: pt.yMm,
          horizFirst,
        });
        if (resp.admitted && resp.data && Array.isArray((resp.data as any).segments)) {
          const newSegs = (resp.data as any).segments;
          const next: PcbAssembly = {
            ...assembly,
            board: { ...assembly.board, segments: [...assembly.board.segments, ...newSegs] },
          };
          setAssembly(next);
          void runManufacture(next, false);
        }
      } finally {
        setRouteStart(null);
      }
    }
  };

  const handlePadClick = async (ev: React.MouseEvent, xMm: number, yMm: number, net: string) => {
    ev.stopPropagation();
    if (tool !== 'route') return;
    if (!routeStart) {
      setActiveNet(net);
      setRouteStart({ xMm, yMm, net });
      return;
    }
    try {
      await kernelClient.init();
      const resp = await kernelClient.dispatch('board', {
        kind: 'pcbRoute45',
        idPrefix: `T_${assembly.board.segments.length + 1}`,
        net: routeStart.net,
        layer: activeLayer,
        widthMm: netClass.widthMm,
        isPowerNet: netClass.isPower,
        maxVoltageV: deriveNetMaxVoltageV(routeStart.net, assembly, store.get().board.supplyV, store.get().board.simulatedNetVoltages),
        x1Mm: routeStart.xMm,
        y1Mm: routeStart.yMm,
        x2Mm: xMm,
        y2Mm: yMm,
        horizFirst,
      });
      if (resp.admitted && resp.data && Array.isArray((resp.data as any).segments)) {
        const next: PcbAssembly = {
          ...assembly,
          board: {
            ...assembly.board,
            segments: [...assembly.board.segments, ...(resp.data as any).segments],
          },
        };
        setAssembly(next);
        void runManufacture(next, false);
      }
    } finally {
      setRouteStart(null);
    }
  };

  const handleCanvasMove = (ev: React.MouseEvent<SVGSVGElement>) => {
    if (!draggingRef || tool !== 'select') return;
    const pt = toBoardMm(ev);
    setAssembly((prev) => ({
      ...prev,
      footprints: prev.footprints.map((fp) =>
        fp.refdes === draggingRef ? { ...fp, x_mm: pt.xMm, y_mm: pt.yMm } : fp
      ),
    }));
  };

  const handleCanvasUp = () => {
    if (draggingRef) {
      setDraggingRef(null);
      void runManufacture(assemblyRef.current, false);
    }
  };

  const rotateSelected = () => {
    if (!selectedRef) return;
    const next: PcbAssembly = {
      ...assembly,
      footprints: assembly.footprints.map((fp) =>
        fp.refdes === selectedRef ? { ...fp, rotation_deg: (fp.rotation_deg + 90) % 360 } : fp
      ),
    };
    setAssembly(next);
    void runManufacture(next, false);
  };

  const flipSelected = () => {
    if (!selectedRef) return;
    const next: PcbAssembly = {
      ...assembly,
      footprints: assembly.footprints.map((fp) =>
        fp.refdes === selectedRef ? { ...fp, bottom_side: !fp.bottom_side } : fp
      ),
    };
    setAssembly(next);
    void runManufacture(next, false);
  };

  const deleteSelected = () => {
    if (!selectedRef) return;
    const next: PcbAssembly = {
      ...assembly,
      footprints: assembly.footprints.filter((fp) => fp.refdes !== selectedRef),
    };
    setSelectedRef(null);
    setAssembly(next);
    void runManufacture(next, false);
  };

  const toggleLayerCount = () => {
    const nextCount = assembly.board.stackup.layer_count === 4 ? 2 : 4;
    const pours =
      nextCount === 4
        ? [
            makeGroundPour('POUR_GND_IN1', 'GND', 'In1Cu', assembly.board.width_mm, assembly.board.height_mm),
            makeGroundPour('POUR_3V3_IN2', '3V3', 'In2Cu', assembly.board.width_mm, assembly.board.height_mm),
          ]
        : [makeGroundPour('POUR_GND_BOT', 'GND', 'BCu', assembly.board.width_mm, assembly.board.height_mm)];
    const next: PcbAssembly = {
      ...assembly,
      board: { ...assembly.board, stackup: makeStackup(nextCount) },
      pours,
    };
    setAssembly(next);
    void runManufacture(next, true);
  };

  const fabIsCurrent = Boolean(fab && fab.boardRevision === boardRevision);

  const downloadJlcpcbZip = () => {
    if (!fab || !fab.zipBase64 || fab.boardRevision !== boardRevision) {
      flashToast('Board edited since last DRC & Fab — re-run DRC & Build Fab for current revision');
      return;
    }
    const raw = atob(fab.zipBase64);
    const bytes = new Uint8Array(raw.length);
    for (let i = 0; i < raw.length; i++) bytes[i] = raw.charCodeAt(i);
    const blob = new Blob([bytes], { type: 'application/zip' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `${assembly.board.name}-JLCPCB.zip`;
    a.click();
    URL.revokeObjectURL(url);
    flashToast(`Downloaded ${assembly.board.name}-JLCPCB.zip (${(bytes.length / 1024).toFixed(1)} KB)`);
  };

  const exportKicadPcb = async () => {
    setBusy(true);
    try {
      await kernelClient.init();
      const resp = await kernelClient.dispatch('board', {
        kind: 'pcbKicadRoundtrip',
        mode: 'export',
        assembly: assembly as unknown as Record<string, unknown>,
      });
      if (!resp.admitted || !resp.data || typeof (resp.data as Record<string, unknown>).kicadPcb !== 'string') {
        flashToast(resp.reason ?? 'PCB layout (.kicad_pcb) export refused');
        return;
      }
      const sexp = (resp.data as { kicadPcb: string }).kicadPcb;
      setKicadPreview(sexp);
      const blob = new Blob([sexp], { type: 'text/plain;charset=utf-8' });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = `${assembly.board.name}.kicad_pcb`;
      a.click();
      URL.revokeObjectURL(url);
      flashToast(`Exported ${assembly.board.name}.kicad_pcb (${sexp.length} bytes)`);
    } finally {
      setBusy(false);
    }
  };

  const importKicadPcbText = async (kicadPcb: string, boardName = 'imported_kicad_pcb') => {
    setBusy(true);
    try {
      await kernelClient.init();
      const resp = await kernelClient.dispatch('board', {
        kind: 'pcbKicadRoundtrip',
        mode: 'import',
        kicadPcb,
        boardName,
      });
      if (!resp.admitted || !resp.data || !(resp.data as Record<string, unknown>).assembly) {
        flashToast(resp.reason ?? 'PCB layout (.kicad_pcb) import failed');
        return;
      }
      const imported = (resp.data as { assembly: PcbAssembly }).assembly;
      setAssembly(imported);
      setSelectedRef(imported.footprints[0]?.refdes ?? null);
      setKicadPreview(kicadPcb);
      flashToast(`Imported PCB layout (${imported.footprints.length} parts, ${imported.board.segments.length} traces)`);
      void runManufacture(imported, false);
    } finally {
      setBusy(false);
    }
  };

  const padMargin = 4;
  const vb = `${-padMargin} ${-padMargin} ${assembly.board.width_mm + padMargin * 2} ${assembly.board.height_mm + padMargin * 2}`;
  const selectedFp = assembly.footprints.find((f) => f.refdes === selectedRef) ?? null;

  if (pcbEmptyForProject) {
    return (
      <div
        data-testid="pcb-empty-project-state"
        style={{
          background: 'var(--ep-bg-elevated)',
          border: '1px solid var(--ep-border-strong)',
          borderRadius: 8,
          padding: 16,
          color: 'var(--ep-text-primary)',
          display: 'flex',
          flexDirection: 'column',
          gap: 10,
        }}
      >
        <div style={{ fontSize: 12, fontWeight: 600, color: 'var(--ep-accent-text)' }}>
          No PCB Layout Synced Yet
        </div>
        <div style={{ fontSize: 11.5, color: 'var(--ep-text-secondary)', lineHeight: 1.45 }}>
          Opened <span className="ep-mono-num" style={{ color: 'var(--ep-text-primary)' }}>{pcbEmptyForProject}</span> without a saved <span className="ep-mono-num">pcbAssembly</span>. Sync from its schematic netlist or explicitly load a starter layout.
        </div>
        <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
          <button
            data-testid="pcb-empty-sync-schematic"
            onClick={() => {
              const next = buildPcbFromSchematicNetlist(schematicNetlist);
              setAssembly(next);
              setSelectedRef(next.footprints[0]?.refdes ?? null);
              void runManufacture(next, true);
            }}
            style={{
              background: 'var(--ep-accent)',
              color: '#081018',
              border: 'none',
              borderRadius: 4,
              fontSize: 11,
              fontWeight: 600,
              padding: '5px 10px',
              cursor: 'pointer',
            }}
          >
            Sync Schematic
          </button>
          <button
            data-testid="pcb-empty-load-preset"
            onClick={() => {
              const preset = createUsbMcu4LayerPreset();
              setAssembly(preset);
              setSelectedRef(preset.footprints[0]?.refdes ?? null);
              void runManufacture(preset, true);
            }}
            style={{
              background: 'var(--ep-bg-panel)',
              color: 'var(--ep-text-primary)',
              border: '1px solid var(--ep-border-strong)',
              borderRadius: 4,
              fontSize: 11,
              padding: '5px 10px',
              cursor: 'pointer',
            }}
          >
            Load 4L USB Preset
          </button>
        </div>
      </div>
    );
  }

  return (
    <div
      data-testid="v9-pcb-studio-panel"
      style={{
        background: '#0c1320',
        border: '1px solid #26354d',
        borderRadius: 8,
        padding: 8,
        marginBottom: 8,
        color: '#e2e8f0',
      }}
    >
      {/* Header & Presets */}
      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 6, gap: 4 }}>
        <span style={{ fontSize: 11, fontWeight: 700, letterSpacing: '0.05em', color: '#93c5fd' }}>
          PCB CAD STUDIO ({assembly.board.stackup.layer_count}L FR-4 · {assembly.board.width_mm}×{assembly.board.height_mm}mm · rev {boardRevision.slice(0, 8)})
        </span>
        <div style={{ display: 'flex', gap: 4 }}>
          <button
            data-testid="pcb-stackup-toggle"
            onClick={toggleLayerCount}
            style={{ background: '#162235', border: '1px solid #334155', color: '#cbd5e1', borderRadius: 4, fontSize: 10, padding: '2px 6px', cursor: 'pointer' }}
          >
            {assembly.board.stackup.layer_count === 4 ? 'Switch 2L' : 'Switch 4L'}
          </button>
          <button
            data-testid="pcb-sync-schematic"
            onClick={() => {
              const next = buildPcbFromSchematicNetlist(schematicNetlist);
              setAssembly(next);
              setSelectedRef(next.footprints[0]?.refdes ?? null);
              void runManufacture(next, true);
            }}
            style={{ background: '#22242b', border: '1px solid rgba(255,255,255,0.12)', color: '#d1d5db', borderRadius: 4, fontSize: 10, padding: '2px 6px', cursor: 'pointer' }}
          >
            Sync Schematic
          </button>
          <button
            onClick={() => {
              const next = createUsbMcu4LayerPreset();
              setAssembly(next);
              setSelectedRef('U2');
              void runManufacture(next, true);
            }}
            style={{ background: '#22242b', border: '1px solid rgba(255,255,255,0.12)', color: '#d1d5db', borderRadius: 4, fontSize: 10, padding: '2px 6px', cursor: 'pointer' }}
          >
            4L USB Preset
          </button>
        </div>
      </div>

      {/* Tool Strip */}
      <div style={{ display: 'flex', gap: 4, marginBottom: 6, flexWrap: 'wrap' }}>
        {([
          ['select', 'Select/Drag'],
          ['route', 'Route 45° (X)'],
          ['via', 'Drop Via (V)'],
          ['place', 'Place Part'],
        ] as const).map(([id, label]) => (
          <button
            key={id}
            data-testid={`pcb-tool-${id}`}
            onClick={() => {
              setTool(id);
              setRouteStart(null);
            }}
            style={{
              flex: 1,
              padding: '3px 5px',
              borderRadius: 4,
              border: tool === id ? '1px solid rgba(56, 189, 248, 0.55)' : '1px solid var(--ep-border-hairline)',
              background: tool === id ? 'rgba(56, 189, 248, 0.14)' : 'var(--ep-bg-elevated)',
              color: tool === id ? '#e0f2fe' : 'var(--ep-text-secondary)',
              fontSize: 10.5,
              fontWeight: tool === id ? 600 : 500,
              cursor: 'pointer',
            }}
          >
            {label}
          </button>
        ))}
      </div>

      {/* Active Layer, Net Class & Grid Bar */}
      <div style={{ display: 'flex', gap: 5, alignItems: 'center', marginBottom: 6, flexWrap: 'wrap', fontSize: 10 }}>
        <select
          value={activeLayer}
          onChange={(e) => setActiveLayer(e.target.value as CopperLayerId)}
          style={{ background: '#101114', color: LAYER_COLORS[activeLayer], border: '1px solid #334155', borderRadius: 4, padding: '2px 4px', fontSize: 10 }}
        >
          <option value="FCu">Active: F.Cu</option>
          <option value="BCu">Active: B.Cu</option>
          {assembly.board.stackup.layer_count >= 4 && <option value="In1Cu">Active: In1.Cu</option>}
          {assembly.board.stackup.layer_count >= 4 && <option value="In2Cu">Active: In2.Cu</option>}
        </select>
        <select
          value={netClassId}
          onChange={(e) => setNetClassId(e.target.value)}
          style={{ background: '#101114', color: '#cbd5e1', border: '1px solid #334155', borderRadius: 4, padding: '2px 4px', fontSize: 10 }}
        >
          {PCB_NET_CLASSES.map((nc) => (
            <option key={nc.id} value={nc.id}>{nc.label}</option>
          ))}
        </select>
        <select
          value={String(gridMm)}
          onChange={(e) => setGridMm(Number(e.target.value))}
          style={{ background: '#101114', color: '#cbd5e1', border: '1px solid #334155', borderRadius: 4, padding: '2px 4px', fontSize: 10 }}
        >
          <option value="0.5">Grid 0.5mm</option>
          <option value="1">Grid 1.0mm</option>
          <option value="2.54">Grid 2.54mm</option>
        </select>
        {tool === 'place' && (
          <select
            value={placePkg}
            onChange={(e) => setPlacePkg(e.target.value)}
            style={{ background: '#101114', color: '#fcd34d', border: '1px solid #475569', borderRadius: 4, padding: '2px 4px', fontSize: 10 }}
          >
            {PCB_PACKAGE_CATALOG.map((p) => (
              <option key={p.id} value={p.id}>{p.label}</option>
            ))}
          </select>
        )}
        {tool === 'route' && (
          <button
            onClick={() => setHorizFirst((h) => !h)}
            style={{ background: '#162235', color: '#7dd3fc', border: '1px solid #334155', borderRadius: 4, padding: '2px 5px', fontSize: 10, cursor: 'pointer' }}
          >
            {horizFirst ? '45°: H-First' : '45°: Diag-First'}
          </button>
        )}
      </div>

      {/* Interactive 2D PCB Layout Canvas */}
      <svg
        ref={svgRef}
        data-testid="v9-pcb-2d-canvas"
        viewBox={vb}
        onClick={(e) => void handleCanvasClick(e)}
        onMouseMove={handleCanvasMove}
        onMouseUp={handleCanvasUp}
        onMouseLeave={handleCanvasUp}
        style={{
          width: '100%',
          height: 215,
          background: '#070c14',
          borderRadius: 6,
          border: '1px solid #2b3c54',
          cursor: tool === 'select' ? 'default' : 'crosshair',
          userSelect: 'none',
          display: 'block',
        }}
      >
        {/* Board Edge.Cuts Outline & Substrate */}
        <rect
          x={0}
          y={0}
          width={assembly.board.width_mm}
          height={assembly.board.height_mm}
          fill="#0b2419"
          stroke="#facc15"
          strokeWidth={0.35}
        />

        {/* Copper Pour Zones */}
        {assembly.pours.map((p) =>
          visibleLayers[p.layer] ? (
            <rect
              key={p.id}
              x={p.x0_mm}
              y={p.y0_mm}
              width={p.x1_mm - p.x0_mm}
              height={p.y1_mm - p.y0_mm}
              fill={LAYER_COLORS[p.layer]}
              fillOpacity={0.11}
              stroke={LAYER_COLORS[p.layer]}
              strokeDasharray="1.2 0.8"
              strokeWidth={0.2}
            />
          ) : null
        )}

        {/* Copper Traces (click in Select mode to highlight/delete) */}
        {assembly.board.segments.map((seg) =>
          visibleLayers[seg.layer] ? (
            <line
              key={seg.id}
              data-testid={`pcb-seg-${seg.id}`}
              x1={seg.x1_mm}
              y1={seg.y1_mm}
              x2={seg.x2_mm}
              y2={seg.y2_mm}
              stroke={selectedSegId === seg.id ? '#facc15' : LAYER_COLORS[seg.layer]}
              strokeWidth={selectedSegId === seg.id ? Math.max(0.45, seg.width_mm * 1.4) : Math.max(0.25, seg.width_mm)}
              strokeLinecap="round"
              opacity={seg.layer === activeLayer || selectedSegId === seg.id ? 0.98 : 0.45}
              style={{ cursor: tool === 'select' ? 'pointer' : 'crosshair' }}
              onClick={(ev) => {
                if (tool === 'select') {
                  ev.stopPropagation();
                  setSelectedSegId((cur) => (cur === seg.id ? null : seg.id));
                }
              }}
            />
          ) : null
        )}

        {/* Plated Through-Hole Vias */}
        {assembly.board.vias.map((v) => (
          <g key={v.id}>
            <circle cx={v.x_mm} cy={v.y_mm} r={v.pad_diameter_mm / 2} fill="#eab308" stroke="#fef08a" strokeWidth={0.08} />
            <circle cx={v.x_mm} cy={v.y_mm} r={v.drill_mm / 2} fill="#05080f" />
          </g>
        ))}

        {/* Footprints (Pads, Silkscreen, Courtyard, RefDes) */}
        {assembly.footprints.map((fp) => {
          const pads = getAbsolutePads(fp);
          const isSel = selectedRef === fp.refdes;
          return (
            <g
              key={fp.refdes}
              onMouseDown={(e) => {
                if (tool === 'select') {
                  e.stopPropagation();
                  setSelectedRef(fp.refdes);
                  setDraggingRef(fp.refdes);
                }
              }}
              style={{ cursor: tool === 'select' ? 'grab' : 'crosshair' }}
            >
              {(visibleLayers.Courtyard || isSel) && (
                <rect
                  x={fp.x_mm - fp.courtyard_w_mm / 2}
                  y={fp.y_mm - fp.courtyard_h_mm / 2}
                  width={fp.courtyard_w_mm}
                  height={fp.courtyard_h_mm}
                  fill="none"
                  stroke={isSel ? '#38bdf8' : '#64748b'}
                  strokeWidth={isSel ? 0.35 : 0.16}
                  strokeDasharray="0.7 0.5"
                />
              )}
              {visibleLayers.Silk &&
                fp.local_silk.map((ln, i) => {
                  const rad = (fp.rotation_deg * Math.PI) / 180;
                  const c = Math.cos(rad);
                  const s = Math.sin(rad);
                  const tx = (x: number, y: number) => fp.x_mm + (fp.bottom_side ? -x : x) * c - y * s;
                  const ty = (x: number, y: number) => fp.y_mm + (fp.bottom_side ? -x : x) * s + y * c;
                  return (
                    <line
                      key={i}
                      x1={tx(ln.x1_mm, ln.y1_mm)}
                      y1={ty(ln.x1_mm, ln.y1_mm)}
                      x2={tx(ln.x2_mm, ln.y2_mm)}
                      y2={ty(ln.x2_mm, ln.y2_mm)}
                      stroke={fp.bottom_side ? '#60a5fa' : '#e2e8f0'}
                      strokeWidth={0.18}
                    />
                  );
                })}
              {pads.map((p) => (
                <g
                  key={`${fp.refdes}.${p.pin}`}
                  onClick={(e) => void handlePadClick(e, p.x_mm, p.y_mm, p.net)}
                >
                  {p.shape === 'Circle' ? (
                    <circle
                      cx={p.x_mm}
                      cy={p.y_mm}
                      r={p.width_mm / 2}
                      fill={p.kind === 'ThroughHole' ? '#eab308' : p.bottom_side ? '#3b82f6' : '#ef4444'}
                    />
                  ) : (
                    <rect
                      x={p.x_mm - p.width_mm / 2}
                      y={p.y_mm - p.height_mm / 2}
                      width={p.width_mm}
                      height={p.height_mm}
                      rx={p.shape === 'Oval' ? Math.min(p.width_mm, p.height_mm) / 2 : 0.08}
                      fill={p.kind === 'ThroughHole' ? '#eab308' : p.bottom_side ? '#3b82f6' : '#ef4444'}
                    />
                  )}
                  {p.drill_mm > 0 && <circle cx={p.x_mm} cy={p.y_mm} r={p.drill_mm / 2} fill="#05080f" />}
                </g>
              ))}
              <text
                x={fp.x_mm}
                y={fp.y_mm + 0.8}
                textAnchor="middle"
                fill="#f8fafc"
                fontSize={2.1}
                fontFamily="monospace"
                pointerEvents="none"
              >
                {fp.refdes}
              </text>
            </g>
          );
        })}

        {/* MST Ratsnest Airwires from WASM */}
        {visibleLayers.Ratsnest &&
          (fab?.ratsnest ?? []).map((aw, idx) => (
            <line
              key={`${aw.net}-${idx}`}
              x1={aw.x1Mm}
              y1={aw.y1Mm}
              x2={aw.x2Mm}
              y2={aw.y2Mm}
              stroke="#38bdf8"
              strokeWidth={0.22}
              strokeDasharray="0.9 0.7"
              pointerEvents="none"
            />
          ))}

        {/* Active Route Anchor */}
        {routeStart && (
          <circle cx={routeStart.xMm} cy={routeStart.yMm} r={1.1} fill="none" stroke="#22c55e" strokeWidth={0.35} />
        )}

        {/* DRC Violation Markers (click row in DRC table to highlight crosshair) */}
        {(fab?.violations ?? []).map((v, idx) => {
          const isFocus = selectedViolationIdx === idx;
          return (
            <g
              key={idx}
              style={{ cursor: 'pointer' }}
              onClick={(ev) => {
                ev.stopPropagation();
                setSelectedViolationIdx((cur) => (cur === idx ? null : idx));
                setPreviewTab('drc');
              }}
            >
              {isFocus && (
                <>
                  <circle cx={v.xMm} cy={v.yMm} r={3.6} fill="rgba(239,68,68,0.12)" stroke="#facc15" strokeWidth={0.35} strokeDasharray="1 0.6" />
                  <line x1={v.xMm - 4.8} y1={v.yMm} x2={v.xMm + 4.8} y2={v.yMm} stroke="#facc15" strokeWidth={0.22} />
                  <line x1={v.xMm} y1={v.yMm - 4.8} x2={v.xMm} y2={v.yMm + 4.8} stroke="#facc15" strokeWidth={0.22} />
                </>
              )}
              <circle
                cx={v.xMm}
                cy={v.yMm}
                r={isFocus ? 2.0 : 1.6}
                fill={isFocus ? 'rgba(239,68,68,0.45)' : 'rgba(239,68,68,0.28)'}
                stroke={isFocus ? '#facc15' : '#ef4444'}
                strokeWidth={isFocus ? 0.45 : 0.35}
              />
              <text x={v.xMm} y={v.yMm + 0.7} textAnchor="middle" fill="#fecaca" fontSize={2.1} fontWeight="bold">!</text>
            </g>
          );
        })}
      </svg>

      {/* Selected Footprint / Trace Controls + Layer Visibility */}
      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginTop: 6, gap: 4, flexWrap: 'wrap' }}>
        <div style={{ display: 'flex', gap: 4, alignItems: 'center', flexWrap: 'wrap' }}>
          {selectedSegId && (
            <button
              data-testid="pcb-delete-seg-btn"
              onClick={() => {
                const next: PcbAssembly = {
                  ...assembly,
                  board: {
                    ...assembly.board,
                    segments: assembly.board.segments.filter((s) => s.id !== selectedSegId),
                  },
                };
                setSelectedSegId(null);
                setAssembly(next);
                void runManufacture(next, false);
              }}
              style={{ background: '#450a0a', border: '1px solid #ef4444', color: '#fecaca', borderRadius: 4, fontSize: 10, padding: '2px 6px', cursor: 'pointer' }}
            >
              Delete Trace ({selectedSegId})
            </button>
          )}
          {selectedFp ? (
            <>
              <span style={{ fontSize: 10, fontFamily: 'monospace', color: '#7dd3fc' }}>
                {selectedFp.refdes} ({selectedFp.x_mm.toFixed(1)}, {selectedFp.y_mm.toFixed(1)}mm · {selectedFp.rotation_deg}°)
              </span>
              <button onClick={rotateSelected} style={{ background: '#162235', border: '1px solid #334155', color: '#e2e8f0', borderRadius: 4, fontSize: 10, padding: '2px 5px', cursor: 'pointer' }}>Rot 90°</button>
              <button onClick={flipSelected} style={{ background: '#162235', border: '1px solid #334155', color: '#e2e8f0', borderRadius: 4, fontSize: 10, padding: '2px 5px', cursor: 'pointer' }}>Flip</button>
              <button onClick={deleteSelected} style={{ background: '#2b1318', border: '1px solid #7f1d1d', color: '#fca5a5', borderRadius: 4, fontSize: 10, padding: '2px 5px', cursor: 'pointer' }}>Del</button>
            </>
          ) : (
            <span style={{ fontSize: 10, color: '#64748b' }}>Click a footprint to drag, rotate, or flip</span>
          )}
        </div>
        <div style={{ display: 'flex', gap: 3 }}>
          {(['FCu', 'BCu', 'In1Cu', 'Ratsnest', 'Silk'] as const).map((k) => (
            <button
              key={k}
              onClick={() => setVisibleLayers((v) => ({ ...v, [k]: !v[k] }))}
              style={{
                background: visibleLayers[k] ? '#1e293b' : '#0a0f17',
                border: '1px solid #334155',
                color: visibleLayers[k] ? '#e2e8f0' : '#475569',
                borderRadius: 3,
                fontSize: 9.5,
                padding: '1px 4px',
                cursor: 'pointer',
              }}
            >
              {k}
            </button>
          ))}
        </div>
      </div>

      {/* Manufacturing Actions & Signoff Status */}
      <div style={{ display: 'flex', gap: 5, marginTop: 7 }}>
        <button
          data-testid="pcb-run-drc-fab"
          disabled={busy}
          onClick={() => void runManufacture(assembly, true)}
          style={{
            flex: 1,
            background: 'var(--ep-accent)',
            border: '1px solid var(--ep-accent)',
            color: '#081018',
            borderRadius: 5,
            padding: '5px 6px',
            fontSize: 11,
            fontWeight: 700,
            cursor: busy ? 'wait' : 'pointer',
          }}
        >
          {busy ? 'Running WASM DRC...' : 'Run DRC & Build Fab'}
        </button>
        <button
          data-testid="pcb-download-jlcpcb-zip"
          disabled={!fabIsCurrent || !fab?.zipBase64}
          onClick={downloadJlcpcbZip}
          style={{
            flex: 1,
            background: fab?.signoffPass ? '#15803d' : '#334155',
            border: fab?.signoffPass ? '1px solid #22c55e' : '1px solid #475569',
            color: '#f8fafc',
            borderRadius: 5,
            padding: '5px 6px',
            fontSize: 11,
            fontWeight: 600,
            cursor: fabIsCurrent && fab?.zipBase64 ? 'pointer' : 'not-allowed',
          }}
        >
          Download JLCPCB .zip {fab ? `(${(fab.zipBytes / 1024).toFixed(1)} KB)` : ''}
        </button>
      </div>

      {/* v10.0 Track 3: Bidirectional S-Expression PCB (.kicad_pcb) Round-Trip */}
      <div style={{ display: 'flex', gap: 5, marginTop: 5 }}>
        <button
          data-testid="pcb-export-kicad-btn"
          disabled={busy}
          onClick={() => void exportKicadPcb()}
          style={{
            flex: 1,
            background: '#22242b',
            border: '1px solid rgba(255,255,255,0.12)',
            color: '#e4e6eb',
            borderRadius: 5,
            padding: '4px 6px',
            fontSize: 10.5,
            fontWeight: 600,
            cursor: 'pointer',
          }}
        >
          Export .kicad_pcb
        </button>
        <button
          data-testid="pcb-import-kicad-btn"
          disabled={busy}
          onClick={() => void openKicadWithNativeFallback()}
          style={{
            flex: 1,
            background: '#22242b',
            border: '1px solid rgba(255,255,255,0.12)',
            color: '#e4e6eb',
            borderRadius: 5,
            padding: '4px 6px',
            fontSize: 10.5,
            fontWeight: 600,
            cursor: 'pointer',
          }}
        >
          Import .kicad_pcb
        </button>
        <button
          data-testid="pcb-import-vna-btn"
          disabled={busy}
          onClick={() => void openVnaWithNativeFallback()}
          style={{
            flex: 1,
            background: '#22242b',
            border: '1px solid rgba(56, 189, 248, 0.35)',
            color: '#e0f2fe',
            borderRadius: 5,
            padding: '4px 6px',
            fontSize: 10.5,
            fontWeight: 600,
            cursor: 'pointer',
          }}
        >
          Import VNA .s2p
        </button>
        <input
          ref={vnaInputRef}
          data-testid="pcb-import-vna-input"
          type="file"
          accept=".s1p,.s2p"
          style={{ display: 'none' }}
          onChange={(ev) => {
            const file = ev.target.files?.[0];
            if (!file) return;
            void file.text().then((txt) => importVnaTouchstoneText(txt, file.name));
            ev.target.value = '';
          }}
        />
        <input
          ref={kicadInputRef}
          data-testid="pcb-import-kicad-input"
          type="file"
          accept=".kicad_pcb,.txt"
          style={{ display: 'none' }}
          onChange={(ev) => {
            const file = ev.target.files?.[0];
            if (!file) return;
            const bname = file.name.replace(/\.kicad_pcb$/i, '');
            void file.text().then((txt) => importKicadPcbText(txt, bname));
            ev.target.value = '';
          }}
        />
      </div>
      {kicadPreview && (
        <pre
          data-testid="pcb-kicad-preview"
          style={{
            margin: '5px 0 0 0',
            padding: 5,
            maxHeight: 82,
            overflow: 'auto',
            background: '#060b14',
            border: '1px solid #2b3a4e',
            borderRadius: 4,
            fontSize: 9,
            fontFamily: 'monospace',
            color: '#7dd3fc',
            whiteSpace: 'pre',
          }}
        >
          {kicadPreview.slice(0, 900)}
        </pre>
      )}

      {/* Signoff Summary & Gerber/BOM/CPL Inspector */}
      {fab && (
        <div style={{ marginTop: 8, background: '#141518', border: '1px solid rgba(255,255,255,0.09)', borderRadius: 4, padding: 7 }}>
          <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 10.5, fontFamily: 'monospace', marginBottom: 5 }}>
            <span
              style={{
                color: !fab.signoffPass ? '#f87171' : fab.unroutedCount > 0 ? '#fbbf24' : '#4ade80',
                fontWeight: 700,
              }}
            >
              {!fab.signoffPass
                ? `SIGNOFF: ${fab.violations.length} DRC ERR`
                : fab.unroutedCount > 0
                  ? `DRC PASS (${fab.unroutedCount} UNROUTED)`
                  : 'SIGNOFF: PASS'}
            </span>
            <span style={{ color: '#93c5fd' }}>
              Airwires: {fab.unroutedCount} · SHA: {fab.bundleSha256.slice(0, 10)}
            </span>
          </div>
          <div style={{ display: 'flex', gap: 4, marginBottom: 5 }}>
            <button
              data-testid="pcb-sipi-signoff-btn"
              disabled={busy}
              onClick={() => void runSipiSignoff()}
              style={{
                flex: 1,
                background: '#22242b',
                border: '1px solid rgba(255,255,255,0.14)',
                color: '#e4e6eb',
                borderRadius: 4,
                padding: '3px 6px',
                fontSize: 10,
                fontWeight: 700,
                cursor: 'pointer',
              }}
            >
              {busy ? 'Running SI/PI...' : 'Run SI/PI + Fab Signoff (S-Param / PDN)'}
            </button>
          </div>
          <div style={{ display: 'flex', gap: 3, marginBottom: 4 }}>
            {([
              ['drc', `DRC (${fab.violations.length})`],
              ['sipi', 'SI/PI'],
              ['fcu', 'F.Cu'],
              ['paste', 'F.Paste'],
              ['drl', 'Excellon'],
              ['bom', 'BOM'],
              ['cpl', 'CPL'],
            ] as const).map(([tid, lbl]) => (
              <button
                key={tid}
                data-testid={`pcb-tab-${tid}`}
                onClick={() => {
                  setPreviewTab(tid);
                  if (tid === 'sipi' && !sipi) void runSipiSignoff(assembly, false);
                }}
                style={{
                  flex: 1,
                  background: previewTab === tid ? 'rgba(56, 189, 248, 0.14)' : 'var(--ep-bg-elevated)',
                  border: previewTab === tid ? '1px solid rgba(56, 189, 248, 0.55)' : '1px solid var(--ep-border-hairline)',
                  color: previewTab === tid ? '#e0f2fe' : 'var(--ep-text-secondary)',
                  borderRadius: 3,
                  fontSize: 9.5,
                  padding: '2px 2px',
                  cursor: 'pointer',
                }}
              >
                {lbl}
              </button>
            ))}
          </div>
          {previewTab === 'sipi' ? (
            <div data-testid="track5c-sipi-charts" style={{ fontFamily: 'monospace', fontSize: 9.5, color: '#cbd5e1', lineHeight: 1.4 }}>
              {sipi ? (
                <>
                  <div style={{ display: 'flex', justifyContent: 'space-between', fontWeight: 700, marginBottom: 3 }}>
                    <span style={{ color: sipi.overallSignoffPass ? '#4ade80' : '#fca5a5' }}>
                      {sipi.overallSignoffPass ? 'CLOSED-LOOP SI/PI + FAB: PASS' : 'CLOSED-LOOP SIGN-OFF BLOCKED'}
                    </span>
                    <span style={{ color: '#93c5fd' }}>
                      DRC:{sipi.drcClean ? 'OK' : 'ERR'} SI:{sipi.siPass ? 'OK' : 'ERR'} PI:{sipi.piPass ? 'OK' : 'ERR'} TH:{sipi.thermalPass ? 'OK' : 'ERR'}
                    </span>
                  </div>
                  <div>
                    Ch {sipi.channel.net}: Z0={sipi.channel.z0Ohm.toFixed(1)}Ω | S21(1GHz)={sipi.channel.s21At1ghzDb.toFixed(2)}dB | S11(1GHz)={sipi.channel.s11At1ghzDb.toFixed(1)}dB | Kb={sipi.worstCrosstalkKb.toFixed(3)}
                  </div>
                  <div>
                    PDN ({sipi.pdn.railNet}): Z_peak={sipi.pdn.zPeakOhm.toFixed(3)}Ω @ {sipi.pdn.zPeakFreqMhz.toFixed(1)}MHz vs Z_tgt={sipi.pdn.zTargetOhm.toFixed(3)}Ω | Tmax={sipi.worstTempC.toFixed(1)}°C
                  </div>
                  {sipi.diffPairs.map((dp) => (
                    <div key={dp.name} style={{ color: dp.pass ? '#86efac' : '#fca5a5' }}>
                      Diff {dp.name}: Z_diff={dp.zDiffOhm.toFixed(1)}Ω (tgt {dp.targetZDiffOhm}Ω) | Skew={dp.skewPs.toFixed(2)}ps
                    </div>
                  ))}
                  {sipi.blockingReasons.length > 0 && (
                    <div style={{ color: '#fca5a5', marginTop: 2 }}>
                      Blocked: {sipi.blockingReasons.join(' ; ')}
                    </div>
                  )}
                </>
              ) : (
                <div>Click &quot;Run SI/PI + Fab Signoff&quot; to sweep S-parameters &amp; PDN Z(f).</div>
              )}
              {vnaError && (
                <div data-testid="pcb-vna-error" style={{ color: '#fca5a5', marginTop: 4 }}>
                  VNA Refused: {vnaError}
                </div>
              )}
              {vnaResult && (
                <div
                  data-testid="pcb-vna-report"
                  style={{
                    marginTop: 5,
                    padding: '4px 6px',
                    borderRadius: 4,
                    background: '#0b0d11',
                    border: vnaResult.passivePass ? '1px solid rgba(52, 211, 153, 0.35)' : '1px solid rgba(248, 113, 113, 0.45)',
                    color: '#cbd5e1',
                  }}
                >
                  <div style={{ fontWeight: 700, color: vnaResult.passivePass ? '#6ee7b7' : '#fca5a5' }}>
                    VNA {vnaResult.name} · {vnaResult.pointCount} pts ({vnaResult.fMinGhz.toFixed(2)}–{vnaResult.fMaxGhz.toFixed(2)} GHz) · σ_max={vnaResult.maxSingularValue.toFixed(4)}
                  </div>
                  <div>
                    {vnaResult.overlapPoints > 0
                      ? `Overlap=${vnaResult.overlapPoints} pts · S21 RMSE=${vnaResult.s21RmseDb?.toFixed(2) ?? '—'} dB · S11 RMSE=${vnaResult.s11RmseDb?.toFixed(2) ?? '—'} dB`
                      : vnaResult.notes}
                  </div>
                  <div style={{ color: '#fcd34d', fontSize: 8.8 }}>Tier: {vnaResult.validationTier}</div>
                </div>
              )}
            </div>
          ) : previewTab === 'drc' && fab.violations.length > 0 ? (
            <div
              data-testid="pcb-drc-table"
              style={{
                maxHeight: 132,
                overflowY: 'auto',
                background: '#101114',
                border: '1px solid rgba(255,255,255,0.08)',
                borderRadius: 4,
              }}
            >
              <div
                style={{
                  display: 'grid',
                  gridTemplateColumns: '112px 76px 1fr',
                  gap: 6,
                  padding: '4px 7px',
                  fontSize: 9,
                  fontFamily: 'var(--cad-font-mono)',
                  color: '#6b7280',
                  textTransform: 'uppercase',
                  background: '#191a1f',
                  borderBottom: '1px solid rgba(255,255,255,0.06)',
                  position: 'sticky',
                  top: 0,
                }}
              >
                <span>Rule</span>
                <span>Pos (mm)</span>
                <span>Violation (click to locate)</span>
              </div>
              {fab.violations.map((v, idx) => {
                const active = selectedViolationIdx === idx;
                return (
                  <button
                    key={idx}
                    data-testid={`pcb-drc-row-${idx}`}
                    onClick={() => setSelectedViolationIdx((cur) => (cur === idx ? null : idx))}
                    style={{
                      width: '100%',
                      display: 'grid',
                      gridTemplateColumns: '112px 76px 1fr',
                      gap: 6,
                      padding: '4px 7px',
                      border: 'none',
                      borderBottom: '1px solid rgba(255,255,255,0.04)',
                      borderRadius: 0,
                      background: active ? 'rgba(239,68,68,0.18)' : 'transparent',
                      color: active ? '#fef2f2' : '#d1d5db',
                      fontSize: 9.5,
                      fontFamily: 'var(--cad-font-mono)',
                      textAlign: 'left',
                      cursor: 'pointer',
                    }}
                  >
                    <span style={{ color: '#f87171', fontWeight: 600, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                      {v.kind}
                    </span>
                    <span style={{ color: '#9ca3af', whiteSpace: 'nowrap' }}>
                      {v.xMm.toFixed(1)}, {v.yMm.toFixed(1)}
                    </span>
                    <span style={{ color: active ? '#ffffff' : '#cbd5e1', lineHeight: 1.35 }}>
                      {v.message}
                    </span>
                  </button>
                );
              })}
            </div>
          ) : (
          <pre
            style={{
              margin: 0,
              maxHeight: 112,
              overflow: 'auto',
              fontSize: 9.5,
              lineHeight: 1.35,
              color: '#cbd5e1',
              fontFamily: 'var(--cad-font-mono)',
              whiteSpace: 'pre-wrap',
            }}
          >
            {previewTab === 'drc'
              ? `All IPC-2221 / Assembly DRC checks passed.\n${fab.pourSummary.map((p) => `Pour ${p.id} (${p.net} on ${p.layer}): C_plane = ${p.planeCapacitancePf.toFixed(1)} pF`).join('\n')}`
              : previewTab === 'fcu'
                ? fab.gerberFCu.slice(0, 900)
                : previewTab === 'paste'
                  ? fab.gerberFPaste.slice(0, 900)
                  : previewTab === 'drl'
                    ? fab.excellonDrl.slice(0, 900)
                    : previewTab === 'bom'
                      ? fab.bomCsv
                      : fab.cplCsv}
          </pre>
          )}
        </div>
      )}

      {/* TODO V3-011: Live Bidirectional Schematic <-> PCB <-> 3D Sync, MST Ratsnest & Cross-Probe */}
      <div
        data-testid="pcb-live-sync-bar"
        style={{
          marginTop: 8,
          padding: 6,
          borderRadius: 5,
          background: 'rgba(15, 23, 42, 0.72)',
          border: `1px solid ${liveSyncDiff.ercClean ? 'rgba(16,185,129,0.4)' : 'rgba(245,158,11,0.45)'}`,
          fontSize: 10,
          fontFamily: 'monospace',
        }}
      >
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 4 }}>
          <span
            data-testid="pcb-live-erc-status"
            style={{ color: liveSyncDiff.ercClean ? '#6ee7b7' : '#fcd34d', fontWeight: 700 }}
          >
            SYNC ERC: {liveSyncDiff.ercClean ? '0 (CLEAN)' : `${liveSyncDiff.ercErrorCount} ISSUES`} · MST airwires:{liveSyncDiff.ratsnest.unroutedCount}
          </span>
          <button
            data-testid="pcb-forward-sync-btn"
            onClick={() => {
              const res = applyForwardAnnotation(schematicNetlist, assembly);
              setAssembly(res.assembly);
              flashToast(`Forward sync: +${res.meshOperations.addedIds.length} parts, ~${res.meshOperations.updatedIds.length} net updates`);
            }}
            style={{
              background: 'rgba(56, 189, 248, 0.14)',
              color: '#e0f2fe',
              border: '1px solid rgba(56, 189, 248, 0.55)',
              borderRadius: 4,
              padding: '2px 6px',
              fontSize: 9.5,
              fontWeight: 600,
              cursor: 'pointer',
            }}
          >
            Sync Sch → PCB
          </button>
        </div>
        {(liveSyncDiff.orphanedFootprints.length > 0 ||
          liveSyncDiff.renamedNets.length > 0 ||
          liveSyncDiff.shortCircuits.length > 0) && (
          <div data-testid="pcb-sync-diagnostics" style={{ color: '#fca5a5', marginBottom: 4 }}>
            {liveSyncDiff.orphanedFootprints.length > 0 && `ORPHANED_FOOTPRINT(${liveSyncDiff.orphanedFootprints.length}) `}
            {liveSyncDiff.renamedNets.length > 0 && `RENAMED_NET(${liveSyncDiff.renamedNets.length}) `}
            {liveSyncDiff.shortCircuits.length > 0 && `SHORT_CIRCUIT_OVERLAP(${liveSyncDiff.shortCircuits.length})`}
          </div>
        )}
        <div style={{ display: 'flex', flexWrap: 'wrap', gap: 3 }}>
          {assembly.footprints.slice(0, 8).map((fp) => (
            <button
              key={fp.refdes}
              data-testid={`pcb-crossprobe-${fp.refdes}`}
              onClick={() => {
                const fpLike = fp as unknown as { pinNets?: Record<string, string>; pads?: Array<{ net?: string }> };
                const firstNet =
                  fpLike.pads?.[0]?.net ??
                  (fpLike.pinNets ? Object.values(fpLike.pinNets)[0] : undefined) ??
                  liveSyncDiff.ratsnest.airwires.find(
                    (a) => a.fromId.startsWith(`${fp.refdes}.`) || a.toId.startsWith(`${fp.refdes}.`)
                  )?.net ??
                  null;
                setCrossProbe({ componentId: fp.refdes, netId: firstNet, source: 'pcb' });
                flashToast(`Cross-probed ${fp.refdes} across 2D schematic, PCB & 3D`);
              }}
              style={{
                background: '#1e293b',
                color: '#7dd3fc',
                border: '1px solid #334155',
                borderRadius: 3,
                padding: '1px 5px',
                fontSize: 9.5,
                cursor: 'pointer',
              }}
            >
              {fp.refdes}
            </button>
          ))}
        </div>
      </div>
    </div>
  );
}