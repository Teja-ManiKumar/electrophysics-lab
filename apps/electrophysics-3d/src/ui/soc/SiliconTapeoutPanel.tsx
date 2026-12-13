import React, { useEffect, useMemo, useRef, useState } from 'react';
import { kernelClient } from '../../desktop/kernelClient.js';
import { flashToast, store } from '../../state/store.js';
import {
  SKY130_CELL_CATALOG,
  SKY130_LAYER_GROUPS,
  filterVisibleRects,
  formatAreaUm2,
} from '../../bays/soc/sky130MaskInspector.mjs';
import { VERILOG_RTL_PRESETS } from '../../bays/logic/verilogPresets.mjs';

type Sky130CellId =
  | 'sky130_inv1'
  | 'sky130_nand2'
  | 'sky130_nor2'
  | 'sky130_buf2'
  | 'sky130_and2'
  | 'sky130_or2'
  | 'sky130_inv3_chain';

type TapeoutFlowMode = 'stdcell' | 'rtl2gds';

interface LayoutRectItem {
  layer: string;
  gdsLayer: number;
  gdsDatatype: number;
  x0: number;
  y0: number;
  x1: number;
  y1: number;
}

interface LayoutLabelItem {
  layer: string;
  xNm: number;
  yNm: number;
  text: string;
}

interface LayerStatItem {
  layer: string;
  gdsLayer: number;
  gdsDatatype: number;
  rectCount: number;
  totalAreaUm2: number;
  minWidthNm: number | null;
  minSpacingNm: number | null;
}

interface CellHierarchyItem {
  name: string;
  rectCount: number;
  instanceCount: number;
  children: string[];
}

interface DrcOverlayItem {
  rule: string;
  layer: string;
  x0: number;
  y0: number;
  x1: number;
  y1: number;
  detail: string;
}

interface CornerStaItem {
  corner: string;
  process: string;
  tempC: number;
  vddV: number;
  delayScale: number;
  criticalPathPs: number;
  fMaxMhz: number | null;
  setupSlackPs: number | null;
  holdSlackPs: number | null;
  timingMet: boolean;
  criticalPathBlocks: string[];
}

interface RtlPnrItem {
  stdCellCount: number;
  stdCellBreakdown: Record<string, number>;
  rowCount: number;
  routedNets: number;
  tieConnections: number;
  via1Count: number;
  totalWirelengthUm: number;
  dieWidthUm: number;
  dieHeightUm: number;
  dieAreaUm2: number;
  utilizationPct: number;
}

interface TapeoutReport {
  topCell: string;
  signoffPass: boolean;
  drc: {
    clean: boolean;
    rectsChecked: number;
    violations: Array<{ rule: string; detail: string }>;
  };
  lvs: {
    clean: boolean;
    schematicDevices: number;
    layoutDevices: number;
    matchedDevices: number;
    mismatches: string[];
  };
  rcx: {
    totalCapacitanceFf: number;
    worstElmoreDelayPs: number;
    worstNet: string | null;
  };
  pnr?: RtlPnrItem;
  postRouteCorners?: CornerStaItem[];
  rcxDelayOverheadPs?: number;
  spiceNetlist: string;
  spiceSha256: string;
  gdsiiSha256: string;
  gdsiiByteLen: number;
  gdsiiBase64: string;
  gdsRoundTripVerified?: boolean;
  cellHierarchy?: CellHierarchyItem[];
  layerStats?: LayerStatItem[];
  drcOverlays?: DrcOverlayItem[];
  bboxNm: { minX: number; minY: number; maxX: number; maxY: number };
  rects: LayoutRectItem[];
  labels: LayoutLabelItem[];
}

const LAYER_COLORS: Record<string, string> = {
  Nwell: 'rgba(16, 185, 129, 0.22)',
  Diff: 'rgba(34, 197, 94, 0.55)',
  Tap: 'rgba(20, 184, 166, 0.55)',
  Nsdm: 'rgba(163, 230, 53, 0.28)',
  Psdm: 'rgba(250, 204, 21, 0.28)',
  Poly: 'rgba(239, 68, 68, 0.78)',
  Licon: 'rgba(248, 250, 252, 0.92)',
  Li1: 'rgba(168, 85, 247, 0.65)',
  Mcon: 'rgba(251, 191, 36, 0.92)',
  Met1: 'rgba(56, 189, 248, 0.68)',
  Via1: 'rgba(244, 114, 182, 0.92)',
  Met2: 'rgba(249, 115, 22, 0.65)',
};

export function SiliconTapeoutPanel(): React.ReactElement {
  const defaultRtl = VERILOG_RTL_PRESETS.find((p) => p.id === 'full_adder_rtl') ?? VERILOG_RTL_PRESETS[0];
  const savedTp = store.get().studioConfigs?.tapeout;
  const [flowMode, setFlowMode] = useState<TapeoutFlowMode>(savedTp?.flowMode ?? 'stdcell');
  const [cellKind, setCellKind] = useState<Sky130CellId>((savedTp?.cellKind as Sky130CellId) ?? 'sky130_and2');
  const [rtlPresetId, setRtlPresetId] = useState<string>(savedTp?.rtlPresetId ?? defaultRtl.id);
  const [verilogSource, setVerilogSource] = useState<string>(savedTp?.verilogSource ?? defaultRtl.source);
  const [clockPeriodPs, setClockPeriodPs] = useState<number>(savedTp?.clockPeriodPs ?? 500);
  const [wNNm, setWNNm] = useState<number>(savedTp?.wNNm ?? 420);
  const [wPNm, setWPNm] = useState<number>(savedTp?.wPNm ?? 840);
  const tpOpenedSeqRef = useRef<number>(store.get().projectStatus?.seq ?? 0);
  useEffect(() => {
    const nextCfg = { flowMode, cellKind, rtlPresetId, verilogSource, clockPeriodPs, wNNm, wPNm };
    const cur = store.get().studioConfigs ?? {};
    if (JSON.stringify(cur.tapeout) !== JSON.stringify(nextCfg)) {
      store.set({ studioConfigs: { ...cur, tapeout: nextCfg } });
    }
  }, [flowMode, cellKind, rtlPresetId, verilogSource, clockPeriodPs, wNNm, wPNm]);
  useEffect(() => store.subscribe(() => {
    const st = store.get();
    if (st.projectStatus?.kind === 'opened' && st.projectStatus.seq !== tpOpenedSeqRef.current) {
      tpOpenedSeqRef.current = st.projectStatus.seq;
      const cfg = st.studioConfigs?.tapeout;
      if (!cfg) return;
      setFlowMode(cfg.flowMode);
      setCellKind(cfg.cellKind as Sky130CellId);
      setRtlPresetId(cfg.rtlPresetId);
      setVerilogSource(cfg.verilogSource);
      setClockPeriodPs(cfg.clockPeriodPs);
      setWNNm(cfg.wNNm);
      setWPNm(cfg.wPNm);
    }
  }), []);
  const [lNm, setLNm] = useState<number>(150);
  const [injectDrc, setInjectDrc] = useState<boolean>(false);
  const [injectLvs, setInjectLvs] = useState<boolean>(false);
  const [hiddenLayers, setHiddenLayers] = useState<Set<string>>(() => new Set());
  const [hoverInfo, setHoverInfo] = useState<{ xNm: number; yNm: number; rect: LayoutRectItem | null } | null>(null);
  const [busy, setBusy] = useState<boolean>(false);
  const [err, setErr] = useState<string | null>(null);
  const [report, setReport] = useState<TapeoutReport | null>(null);

  const runTapeout = async (
    cell: Sky130CellId = cellKind,
    wn: number = wNNm,
    wp: number = wPNm,
    l: number = lNm,
    badDrc: boolean = injectDrc,
    badLvs: boolean = injectLvs
  ) => {
    setBusy(true);
    setErr(null);
    try {
      await kernelClient.init();
      const resp = await kernelClient.dispatch('soc', {
        kind: 'siliconTapeout',
        cellKind: cell,
        wNNm: wn,
        wPNm: wp,
        lNm: l,
        injectDrcDefect: badDrc,
        injectLvsMismatch: badLvs,
      });
      if (!resp.admitted || !resp.data) {
        setErr(resp.reason ?? 'SKY130A tape-out refused');
        return;
      }
      setReport(resp.data as unknown as TapeoutReport);
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  const runRtlToGds = async (
    rtl: string = verilogSource,
    clkPs: number = clockPeriodPs,
    wn: number = wNNm,
    wp: number = wPNm,
    l: number = lNm,
    badDrc: boolean = injectDrc
  ) => {
    setBusy(true);
    setErr(null);
    try {
      await kernelClient.init();
      const resp = await kernelClient.dispatch('soc', {
        kind: 'rtlToGds',
        verilogSource: rtl,
        clockPeriodPs: clkPs,
        wNNm: wn,
        wPNm: wp,
        lNm: l,
        injectDrcDefect: badDrc,
      });
      if (!resp.admitted || !resp.data) {
        setErr(resp.reason ?? 'RTL-to-GDSII compilation refused');
        return;
      }
      setReport(resp.data as unknown as TapeoutReport);
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  useEffect(() => {
    void runTapeout();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const visibleRects = useMemo(
    () => (report ? (filterVisibleRects(report.rects, hiddenLayers) as LayoutRectItem[]) : []),
    [report, hiddenLayers]
  );

  const toggleLayer = (layer: string) => {
    setHiddenLayers((prev) => {
      const next = new Set(prev);
      if (next.has(layer)) next.delete(layer);
      else next.add(layer);
      return next;
    });
  };

  const applyLayerPreset = (preset: 'all' | 'feol' | 'beol') => {
    if (preset === 'all') {
      setHiddenLayers(new Set());
      return;
    }
    const keep = new Set(SKY130_LAYER_GROUPS[preset]);
    const hide = new Set<string>();
    for (const l of SKY130_LAYER_GROUPS.all) {
      if (!keep.has(l)) hide.add(l);
    }
    setHiddenLayers(hide);
  };

  const downloadGds = () => {
    if (!report) return;
    const raw = atob(report.gdsiiBase64);
    const bytes = new Uint8Array(raw.length);
    for (let i = 0; i < raw.length; i++) bytes[i] = raw.charCodeAt(i);
    const blob = new Blob([bytes], { type: 'application/octet-stream' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `${report.topCell}.gds`;
    a.click();
    URL.revokeObjectURL(url);
    flashToast(`Exported ${report.topCell}.gds (${report.gdsiiByteLen} B)`);
  };

  const downloadSpice = () => {
    if (!report) return;
    const blob = new Blob([report.spiceNetlist], { type: 'text/plain;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `${report.topCell}_pex.spice`;
    a.click();
    URL.revokeObjectURL(url);
    flashToast(`Exported ${report.topCell}_pex.spice`);
  };

  const bbox = report?.bboxNm ?? { minX: 0, minY: 0, maxX: 1600, maxY: 2400 };
  const spanX = Math.max(100, bbox.maxX - bbox.minX + 240);
  const spanY = Math.max(100, bbox.maxY - bbox.minY + 240);

  const handleSvgMove = (e: React.MouseEvent<SVGSVGElement>) => {
    if (!report) return;
    const rect = e.currentTarget.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return;
    const fx = (e.clientX - rect.left) / rect.width;
    const fy = 1 - (e.clientY - rect.top) / rect.height;
    const xNm = Math.round(bbox.minX - 120 + fx * spanX);
    const yNm = Math.round(bbox.minY - 120 + fy * spanY);
    let hit: LayoutRectItem | null = null;
    for (let i = visibleRects.length - 1; i >= 0; i--) {
      const r = visibleRects[i];
      if (xNm >= r.x0 && xNm <= r.x1 && yNm >= r.y0 && yNm <= r.y1) {
        hit = r;
        break;
      }
    }
    setHoverInfo({ xNm, yNm, rect: hit });
  };

  return (
    <div data-testid="v9-silicon-tapeout-panel" style={{ display: 'flex', flexDirection: 'column', gap: 7 }}>
      {/* Track 5B Flow Switcher: Standard Cells vs Full RTL-to-GDSII Compiler */}
      <div style={{ display: 'flex', gap: 4 }}>
        <button
          data-testid="tapeout-flow-stdcell"
          onClick={() => {
            setFlowMode('stdcell');
            void runTapeout();
          }}
          style={{
            flex: 1,
            background: flowMode === 'stdcell' ? 'rgba(56,189,248,0.2)' : '#0f172a',
            border: flowMode === 'stdcell' ? '1px solid #38bdf8' : '1px solid #334155',
            color: flowMode === 'stdcell' ? '#f0f9ff' : '#94a3b8',
            borderRadius: 4,
            padding: '3px 6px',
            fontSize: 10.5,
            fontWeight: flowMode === 'stdcell' ? 700 : 500,
            cursor: 'pointer',
          }}
        >
          SKY130A Standard Cells
        </button>
        <button
          data-testid="tapeout-flow-rtl2gds"
          onClick={() => {
            setFlowMode('rtl2gds');
            void runRtlToGds();
          }}
          style={{
            flex: 1,
            background: flowMode === 'rtl2gds' ? 'rgba(168,85,247,0.22)' : '#0f172a',
            border: flowMode === 'rtl2gds' ? '1px solid #a855f7' : '1px solid #334155',
            color: flowMode === 'rtl2gds' ? '#faf5ff' : '#94a3b8',
            borderRadius: 4,
            padding: '3px 6px',
            fontSize: 10.5,
            fontWeight: flowMode === 'rtl2gds' ? 700 : 500,
            cursor: 'pointer',
          }}
        >
          RTL &rarr; GDSII Compiler
        </button>
      </div>

      {flowMode === 'stdcell' ? (
        <div style={{ display: 'flex', gap: 5, flexWrap: 'wrap', alignItems: 'center' }}>
          <select
            data-testid="tapeout-cell-select"
            value={cellKind}
            onChange={(e) => {
              const c = e.target.value as Sky130CellId;
              setCellKind(c);
              void runTapeout(c);
            }}
            style={{ flex: 1, background: '#0a1018', color: '#eef5fc', border: '1px solid rgba(130,165,195,0.35)', borderRadius: 4, padding: '3px 6px', fontSize: 11 }}
          >
            {SKY130_CELL_CATALOG.map((c) => (
              <option key={c.id} value={c.id}>
                {c.label}
              </option>
            ))}
          </select>
          <button
            data-testid="tapeout-run-btn"
            disabled={busy}
            onClick={() => void runTapeout()}
            style={{ background: '#38bdf8', color: '#071018', border: '1px solid #38bdf8', borderRadius: 5, padding: '4px 9px', fontWeight: 700, fontSize: 11, cursor: 'pointer' }}
          >
            {busy ? 'Running Signoff...' : 'Run DRC / LVS / GDSII'}
          </button>
        </div>
      ) : (
        <div data-testid="track5b-rtl-to-gds-controls" style={{ display: 'flex', flexDirection: 'column', gap: 5 }}>
          <div style={{ display: 'flex', gap: 5, alignItems: 'center' }}>
            <select
              data-testid="track5b-rtl-preset-select"
              value={rtlPresetId}
              onChange={(e) => {
                const p = VERILOG_RTL_PRESETS.find((x) => x.id === e.target.value);
                if (!p) return;
                setRtlPresetId(p.id);
                setVerilogSource(p.source);
                void runRtlToGds(p.source, clockPeriodPs);
              }}
              style={{ flex: 1, background: '#0a1018', color: '#eef5fc', border: '1px solid #4c1d95', borderRadius: 4, padding: '3px 6px', fontSize: 10.5 }}
            >
              {VERILOG_RTL_PRESETS.map((p) => (
                <option key={p.id} value={p.id}>{p.label}</option>
              ))}
            </select>
            <label style={{ fontSize: 10, color: '#c4b5fd', fontFamily: 'monospace' }}>
              Tclk(ps){' '}
              <input
                type="number"
                min={60}
                max={10000}
                step={20}
                value={clockPeriodPs}
                onChange={(e) => setClockPeriodPs(Number(e.target.value) || 500)}
                style={{ width: 52, background: '#0a1018', color: '#eef5fc', border: '1px solid #4c1d95', borderRadius: 4, padding: '2px 4px', fontFamily: 'monospace' }}
              />
            </label>
            <button
              data-testid="track5b-compile-gds-btn"
              disabled={busy}
              onClick={() => void runRtlToGds()}
              style={{ background: '#a855f7', color: '#fff', border: '1px solid #c084fc', borderRadius: 5, padding: '4px 9px', fontWeight: 700, fontSize: 10.5, cursor: 'pointer' }}
            >
              {busy ? 'Synthesizing...' : 'Compile RTL -> GDSII'}
            </button>
          </div>
          <textarea
            data-testid="track5b-verilog-editor"
            rows={5}
            value={verilogSource}
            onChange={(e) => setVerilogSource(e.target.value)}
            spellCheck={false}
            style={{
              width: '100%',
              boxSizing: 'border-box',
              background: '#05080f',
              color: '#e2e8f0',
              border: '1px solid #334155',
              borderRadius: 5,
              padding: 6,
              fontFamily: 'monospace',
              fontSize: 10,
              lineHeight: 1.35,
              resize: 'vertical',
            }}
          />
        </div>
      )}

      {/* Parametric SKY130A Sizing + Fail-Closed Defect Toggles */}
      <div style={{ display: 'flex', gap: 6, alignItems: 'center', flexWrap: 'wrap', fontSize: 10.5, color: '#b7c7d9' }}>
        <label>
          Wn(nm){' '}
          <input type="number" min={240} max={4000} step={60} value={wNNm} onChange={(e) => setWNNm(Number(e.target.value) || 420)} style={{ width: 52, background: '#0a1018', color: '#eef5fc', border: '1px solid #334155', borderRadius: 4, padding: '2px 4px', fontFamily: 'monospace' }} />
        </label>
        <label>
          Wp(nm){' '}
          <input type="number" min={420} max={6000} step={60} value={wPNm} onChange={(e) => setWPNm(Number(e.target.value) || 840)} style={{ width: 52, background: '#0a1018', color: '#eef5fc', border: '1px solid #334155', borderRadius: 4, padding: '2px 4px', fontFamily: 'monospace' }} />
        </label>
        <label>
          L(nm){' '}
          <input type="number" min={150} max={1000} step={10} value={lNm} onChange={(e) => setLNm(Number(e.target.value) || 150)} style={{ width: 48, background: '#0a1018', color: '#eef5fc', border: '1px solid #334155', borderRadius: 4, padding: '2px 4px', fontFamily: 'monospace' }} />
        </label>
        <label style={{ cursor: 'pointer', color: '#fca5a5' }}>
          <input
            type="checkbox"
            checked={injectDrc}
            onChange={(e) => {
              setInjectDrc(e.target.checked);
              if (flowMode === 'stdcell') void runTapeout(cellKind, wNNm, wPNm, lNm, e.target.checked, injectLvs);
              else void runRtlToGds(verilogSource, clockPeriodPs, wNNm, wPNm, lNm, e.target.checked);
            }}
          />{' '}
          DRC Fault
        </label>
        {flowMode === 'stdcell' && (
          <label style={{ cursor: 'pointer', color: '#fcd34d' }}>
            <input type="checkbox" checked={injectLvs} onChange={(e) => { setInjectLvs(e.target.checked); void runTapeout(cellKind, wNNm, wPNm, lNm, injectDrc, e.target.checked); }} /> LVS Mismatch
          </label>
        )}
      </div>

      {err && (
        <div style={{ color: '#fca5a5', fontSize: 10.5, fontFamily: 'monospace' }}>{err}</div>
      )}

      {report && (
        <>
          {/* Foundry Signoff Status Card */}
          <div
            data-testid="tapeout-signoff-card"
            style={{
              background: '#080e17',
              border: report.signoffPass ? '1px solid #22c55e' : '1px solid #ef4444',
              borderRadius: 6,
              padding: '6px 8px',
              fontFamily: 'monospace',
              fontSize: 10.5,
              lineHeight: 1.5,
            }}
          >
            <div style={{ display: 'flex', justifyContent: 'space-between', fontWeight: 700 }}>
              <span style={{ color: report.signoffPass ? '#86efac' : '#fca5a5' }}>
                {report.signoffPass ? 'FOUNDRY SIGNOFF PASS (SKY130A)' : 'SIGNOFF BLOCKED (FAIL-CLOSED)'}
              </span>
              <span style={{ color: '#93c5fd' }}>
                GDSII {report.gdsiiByteLen} B {report.gdsRoundTripVerified ? '| RT OK' : ''}
              </span>
            </div>
            <div style={{ color: '#cbd5e1' }}>
              DRC: {report.drc.clean ? `CLEAN (${report.drc.rectsChecked} rects)` : `${report.drc.violations.length} VIOLATION (${report.drc.violations[0]?.rule})`} | LVS: {report.lvs.clean ? `MATCH (${report.lvs.matchedDevices}/${report.lvs.schematicDevices} FETs)` : `FAIL (${report.lvs.mismatches[0] ?? 'mismatch'})`}
            </div>
            <div style={{ color: '#fcd34d' }}>
              RCX: C_tot={report.rcx.totalCapacitanceFf.toFixed(2)} fF | Elmore_max={report.rcx.worstElmoreDelayPs.toFixed(2)} ps ({report.rcx.worstNet ?? 'n/a'})
            </div>
            {report.pnr && (
              <div data-testid="track5b-pnr-summary" style={{ color: '#c4b5fd', fontSize: 9.8 }}>
                PnR: {report.pnr.stdCellCount} cells | {report.pnr.rowCount} rows | {report.pnr.routedNets} nets | WL={report.pnr.totalWirelengthUm.toFixed(1)} um | {report.pnr.via1Count} Via1 | Die={report.pnr.dieAreaUm2.toFixed(1)} um2 ({report.pnr.utilizationPct.toFixed(0)}% util)
              </div>
            )}
            {report.cellHierarchy && report.cellHierarchy.length > 1 && (
              <div data-testid="track4b-cell-hierarchy" style={{ color: '#7dd3fc', fontSize: 9.5 }}>
                Hierarchy ({report.cellHierarchy.length} cells):{' '}
                {report.cellHierarchy.map((c) => (c.children.length > 0 ? `${c.name}[${c.children.length} inst]` : c.name)).join(' | ')}
              </div>
            )}
            <div style={{ color: '#64748b', fontSize: 9.5 }}>
              GDS SHA-256: {report.gdsiiSha256.slice(0, 24)}...
            </div>
          </div>

          {/* Track 5B: Multi-Corner Post-Route STA Table (FF / TT / SS) */}
          {report.postRouteCorners && report.postRouteCorners.length > 0 && (
            <div data-testid="track5b-multicorner-sta" style={{ background: '#070d16', border: '1px solid #4c1d95', borderRadius: 6, padding: '5px 7px', fontFamily: 'monospace', fontSize: 9.5 }}>
              <div style={{ display: 'flex', justifyContent: 'space-between', color: '#d8b4fe', fontWeight: 700, marginBottom: 3 }}>
                <span>POST-ROUTE MULTI-CORNER STA (RCX Back-Annotated)</span>
                <span>RCX +{report.rcxDelayOverheadPs ?? 0} ps</span>
              </div>
              {report.postRouteCorners.map((c) => (
                <div key={c.corner} style={{ display: 'flex', justifyContent: 'space-between', padding: '1px 0', color: c.timingMet ? '#cbd5e1' : '#fca5a5' }}>
                  <span>{c.corner} ({c.vddV.toFixed(2)}V)</span>
                  <span>Tcrit={c.criticalPathPs}ps | fmax={c.fMaxMhz ? `${c.fMaxMhz.toFixed(0)}MHz` : 'comb'} | {c.timingMet ? 'MET' : 'VIOL'}</span>
                </div>
              ))}
            </div>
          )}

          {/* Track 4B: Interactive SKY130A Mask Layer Visibility Bar */}
          {report.layerStats && report.layerStats.length > 0 && (
            <div data-testid="track4b-mask-layer-inspector" style={{ background: '#070d16', border: '1px solid #1e293b', borderRadius: 6, padding: '5px 6px' }}>
              <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 4 }}>
                <span style={{ fontSize: 9.5, fontWeight: 700, color: '#94a3b8' }}>SKY130A MASK LAYERS (click to toggle)</span>
                <div style={{ display: 'flex', gap: 3 }}>
                  {(['all', 'feol', 'beol'] as const).map((p) => (
                    <button
                      key={p}
                      data-testid={`track4b-layer-preset-${p}`}
                      onClick={() => applyLayerPreset(p)}
                      style={{ background: '#141e2e', color: '#cbd5e1', border: '1px solid #334155', borderRadius: 4, padding: '1px 5px', fontSize: 9.5, cursor: 'pointer' }}
                    >
                      {p.toUpperCase()}
                    </button>
                  ))}
                </div>
              </div>
              <div style={{ display: 'flex', flexWrap: 'wrap', gap: 3 }}>
                {report.layerStats.map((ls) => {
                  const hidden = hiddenLayers.has(ls.layer);
                  return (
                    <button
                      key={ls.layer}
                      data-testid={`track4b-layer-toggle-${ls.layer}`}
                      onClick={() => toggleLayer(ls.layer)}
                      title={`GDS (${ls.gdsLayer}/${ls.gdsDatatype}) | ${ls.rectCount} rects | ${formatAreaUm2(ls.totalAreaUm2)}`}
                      style={{
                        display: 'inline-flex',
                        alignItems: 'center',
                        gap: 4,
                        padding: '2px 5px',
                        borderRadius: 4,
                        border: hidden ? '1px solid #1e293b' : '1px solid #475569',
                        background: hidden ? '#0b1018' : '#152033',
                        color: hidden ? '#475569' : '#e2e8f0',
                        fontSize: 9.5,
                        fontFamily: 'monospace',
                        cursor: 'pointer',
                        textDecoration: hidden ? 'line-through' : 'none',
                      }}
                    >
                      <span
                        style={{
                          width: 8,
                          height: 8,
                          borderRadius: 2,
                          background: LAYER_COLORS[ls.layer] ?? '#94a3b8',
                          opacity: hidden ? 0.25 : 1,
                        }}
                      />
                      {ls.layer}({ls.gdsLayer}/{ls.gdsDatatype}):{ls.rectCount}
                    </button>
                  );
                })}
              </div>
            </div>
          )}

          {/* 2D Multi-Layer SKY130A GDSII Mask Layout Viewer + DRC Overlays */}
          <div style={{ background: '#05080e', border: '1px solid #1e293b', borderRadius: 6, padding: 5 }}>
            <svg
              data-testid="tapeout-gds-layout-svg"
              viewBox={`${bbox.minX - 120} ${bbox.minY - 120} ${spanX} ${spanY}`}
              onMouseMove={handleSvgMove}
              onMouseLeave={() => setHoverInfo(null)}
              style={{ width: '100%', height: 176, display: 'block', transform: 'scaleY(-1)', cursor: 'crosshair' }}
            >
              {visibleRects.map((r, i) => (
                <rect
                  key={i}
                  x={r.x0}
                  y={r.y0}
                  width={Math.max(10, r.x1 - r.x0)}
                  height={Math.max(10, r.y1 - r.y0)}
                  fill={LAYER_COLORS[r.layer] ?? 'rgba(148,163,184,0.4)'}
                  stroke="rgba(255,255,255,0.18)"
                  strokeWidth={6}
                />
              ))}
              {(report.drcOverlays ?? []).map((ov, i) => (
                <rect
                  key={`drc-${i}`}
                  data-testid="track4b-drc-overlay"
                  x={ov.x0 - 30}
                  y={ov.y0 - 30}
                  width={Math.max(40, ov.x1 - ov.x0 + 60)}
                  height={Math.max(40, ov.y1 - ov.y0 + 60)}
                  fill="rgba(239,68,68,0.22)"
                  stroke="#ef4444"
                  strokeWidth={24}
                  strokeDasharray="45,25"
                />
              ))}
              {report.labels.slice(0, 48).map((lb, i) => (
                <g key={`lbl-${i}`} transform={`translate(${lb.xNm}, ${lb.yNm}) scale(1, -1)`}>
                  <text fill="#f8fafc" fontSize={110} fontWeight={700} fontFamily="monospace" textAnchor="middle">
                    {lb.text}
                  </text>
                </g>
              ))}
            </svg>
            <div data-testid="track4b-mask-cursor" style={{ fontFamily: 'monospace', fontSize: 9.5, color: '#94a3b8', marginTop: 4 }}>
              {hoverInfo
                ? hoverInfo.rect
                  ? `Cursor (${hoverInfo.xNm}, ${hoverInfo.yNm}) nm | ${hoverInfo.rect.layer} (${hoverInfo.rect.gdsLayer}/${hoverInfo.rect.gdsDatatype}) ${hoverInfo.rect.x1 - hoverInfo.rect.x0}x${hoverInfo.rect.y1 - hoverInfo.rect.y0} nm`
                  : `Cursor (${hoverInfo.xNm}, ${hoverInfo.yNm}) nm | Substrate`
                : `BBox: ${bbox.maxX - bbox.minX} x ${bbox.maxY - bbox.minY} nm | Showing ${visibleRects.length}/${report.rects.length} polygons`}
            </div>
          </div>

          {/* Export Buttons */}
          <div style={{ display: 'flex', gap: 6 }}>
            <button
              data-testid="tapeout-download-gds-btn"
              onClick={downloadGds}
              style={{ flex: 1, background: '#1d4ed8', border: '1px solid #3b82f6', color: '#fff', borderRadius: 5, padding: '4px 8px', fontSize: 10.5, fontWeight: 700, cursor: 'pointer' }}
            >
              Export {report.topCell}.gds
            </button>
            <button
              data-testid="tapeout-download-spice-btn"
              onClick={downloadSpice}
              style={{ flex: 1, background: '#1e293b', border: '1px solid #475569', color: '#cbd5e1', borderRadius: 5, padding: '4px 8px', fontSize: 10.5, cursor: 'pointer' }}
            >
              Export PEX .spice
            </button>
          </div>
        </>
      )}
    </div>
  );
}