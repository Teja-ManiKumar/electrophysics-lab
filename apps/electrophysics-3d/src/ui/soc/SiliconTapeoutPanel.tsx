import React, { useEffect, useState } from 'react';
import { kernelClient } from '../../desktop/kernelClient.js';
import { flashToast } from '../../state/store.js';

type Sky130CellId = 'sky130_inv1' | 'sky130_nand2' | 'sky130_nor2' | 'sky130_buf2';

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
  spiceNetlist: string;
  spiceSha256: string;
  gdsiiSha256: string;
  gdsiiByteLen: number;
  gdsiiBase64: string;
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
  const [cellKind, setCellKind] = useState<Sky130CellId>('sky130_inv1');
  const [wNNm, setWNNm] = useState<number>(420);
  const [wPNm, setWPNm] = useState<number>(840);
  const [lNm, setLNm] = useState<number>(150);
  const [injectDrc, setInjectDrc] = useState<boolean>(false);
  const [injectLvs, setInjectLvs] = useState<boolean>(false);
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

  useEffect(() => {
    void runTapeout();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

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

  return (
    <div data-testid="v9-silicon-tapeout-panel" style={{ display: 'flex', flexDirection: 'column', gap: 7 }}>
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
          <option value="sky130_inv1">sky130_inv1 (CMOS Inverter)</option>
          <option value="sky130_nand2">sky130_nand2 (2-In NAND)</option>
          <option value="sky130_nor2">sky130_nor2 (2-In NOR)</option>
          <option value="sky130_buf2">sky130_buf2 (Hierarchical 2x INV)</option>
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
          <input type="checkbox" checked={injectDrc} onChange={(e) => { setInjectDrc(e.target.checked); void runTapeout(cellKind, wNNm, wPNm, lNm, e.target.checked, injectLvs); }} /> DRC Fault
        </label>
        <label style={{ cursor: 'pointer', color: '#fcd34d' }}>
          <input type="checkbox" checked={injectLvs} onChange={(e) => { setInjectLvs(e.target.checked); void runTapeout(cellKind, wNNm, wPNm, lNm, injectDrc, e.target.checked); }} /> LVS Mismatch
        </label>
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
              <span style={{ color: '#93c5fd' }}>GDSII {report.gdsiiByteLen} B</span>
            </div>
            <div style={{ color: '#cbd5e1' }}>
              DRC: {report.drc.clean ? `CLEAN (${report.drc.rectsChecked} rects)` : `${report.drc.violations.length} VIOLATION (${report.drc.violations[0]?.rule})`} · LVS: {report.lvs.clean ? `MATCH (${report.lvs.matchedDevices}/${report.lvs.schematicDevices} FETs)` : `FAIL (${report.lvs.mismatches[0] ?? 'mismatch'})`}
            </div>
            <div style={{ color: '#fcd34d' }}>
              RCX: C_tot={report.rcx.totalCapacitanceFf.toFixed(2)} fF · Elmore_max={report.rcx.worstElmoreDelayPs.toFixed(2)} ps ({report.rcx.worstNet ?? 'n/a'})
            </div>
            <div style={{ color: '#64748b', fontSize: 9.5 }}>
              GDS SHA-256: {report.gdsiiSha256.slice(0, 24)}…
            </div>
          </div>

          {/* 2D Multi-Layer SKY130A GDSII Mask Layout Viewer */}
          <div style={{ background: '#05080e', border: '1px solid #1e293b', borderRadius: 6, padding: 5 }}>
            <svg
              data-testid="tapeout-gds-layout-svg"
              viewBox={`${bbox.minX - 120} ${bbox.minY - 120} ${spanX} ${spanY}`}
              style={{ width: '100%', height: 155, display: 'block', transform: 'scaleY(-1)' }}
            >
              {report.rects.map((r, i) => (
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
              {report.labels.map((lb, i) => (
                <g key={`lbl-${i}`} transform={`translate(${lb.xNm}, ${lb.yNm}) scale(1, -1)`}>
                  <text fill="#f8fafc" fontSize={110} fontWeight={700} fontFamily="monospace" textAnchor="middle">
                    {lb.text}
                  </text>
                </g>
              ))}
            </svg>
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