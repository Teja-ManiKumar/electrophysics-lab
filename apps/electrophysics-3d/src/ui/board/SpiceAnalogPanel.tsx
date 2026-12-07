import React, { useEffect, useState } from 'react';
import { kernelClient } from '../../desktop/kernelClient.js';
import { flashToast } from '../../state/store.js';
import {
  SPICE_ANALOG_PRESETS,
  exportBoardNetlistToSpice,
  type SpicePreset,
} from '../../bays/board/spicePresets.mjs';

interface Props {
  boardNetlist: unknown;
  supplyV: number;
}

type SpiceMode = 'op' | 'dcSweep' | 'acBode' | 'tran';

interface DcSweepResult {
  sourceLabel: string;
  probeNode: string;
  points: Array<{ sweepV: number; probeV: number }>;
}

interface AcBodeResult {
  outputNode: string;
  dcGainDb: number;
  f3dbHz: number | null;
  points: Array<{ freqHz: number; magDb: number; phaseDeg: number }>;
}

interface TranResult {
  probeNode: string;
  tStopS: number;
  dtS: number;
  vMin: number;
  vMax: number;
  vPp: number;
  points: Array<{ tS: number; probeV: number }>;
}

function fmtFreq(hz: number): string {
  if (hz >= 1e6) return `${(hz / 1e6).toFixed(2)} MHz`;
  if (hz >= 1e3) return `${(hz / 1e3).toFixed(2)} kHz`;
  return `${hz.toFixed(1)} Hz`;
}

function fmtTime(sec: number): string {
  if (sec >= 1) return `${sec.toFixed(2)} s`;
  if (sec >= 1e-3) return `${(sec * 1e3).toFixed(2)} ms`;
  if (sec >= 1e-6) return `${(sec * 1e6).toFixed(1)} us`;
  return `${(sec * 1e9).toFixed(0)} ns`;
}

export function SpiceAnalogPanel({ boardNetlist, supplyV }: Props): React.ReactElement {
  const initial: SpicePreset = SPICE_ANALOG_PRESETS[0];
  const [presetId, setPresetId] = useState<string>(initial.id);
  const [mode, setMode] = useState<SpiceMode>(initial.defaultMode);
  const [spiceSource, setSpiceSource] = useState<string>(initial.spice);
  const [sweepSource, setSweepSource] = useState<string>(initial.sweepSource);
  const [probeNode, setProbeNode] = useState<string>(initial.probeNode);
  const [startV, setStartV] = useState<number>(initial.startV);
  const [stopV, setStopV] = useState<number>(initial.stopV);
  const [fStartHz, setFStartHz] = useState<number>(initial.fStartHz);
  const [fStopHz, setFStopHz] = useState<number>(initial.fStopHz);
  const [tStopMs, setTStopMs] = useState<number>((initial.tStopS ?? 0.003) * 1e3);
  const [dtUs, setDtUs] = useState<number>((initial.dtS ?? 0.000015) * 1e6);
  const [busy, setBusy] = useState<boolean>(false);
  const [err, setErr] = useState<string | null>(null);
  const [opVoltages, setOpVoltages] = useState<Record<string, number> | null>(null);
  const [dcSweep, setDcSweep] = useState<DcSweepResult | null>(null);
  const [acBode, setAcBode] = useState<AcBodeResult | null>(null);
  const [tranRes, setTranRes] = useState<TranResult | null>(null);

  const runAnalysis = async (
    targetMode: SpiceMode = mode,
    src: string = spiceSource,
    swSrc: string = sweepSource,
    pNode: string = probeNode,
    v0: number = startV,
    v1: number = stopV,
    f0: number = fStartHz,
    f1: number = fStopHz,
    stopMs: number = tStopMs,
    stepUs: number = dtUs
  ) => {
    setBusy(true);
    setErr(null);
    try {
      await kernelClient.init();
      const resp = await kernelClient.dispatch('board', {
        kind: 'spiceAnalyze',
        mode: targetMode,
        spiceSource: src,
        sweepSource: swSrc,
        probeNode: pNode,
        startV: v0,
        stopV: v1,
        points: targetMode === 'acBode' ? 61 : 41,
        fStartHz: f0,
        fStopHz: f1,
        tStopS: Math.max(1e-6, stopMs * 1e-3),
        dtS: Math.max(1e-8, stepUs * 1e-6),
      });
      if (!resp.admitted || !resp.data) {
        setErr(resp.reason ?? 'SPICE simulation refused');
        return;
      }
      const d = resp.data as Record<string, any>;
      if (targetMode === 'op') {
        setOpVoltages((d.nodeVoltages ?? {}) as Record<string, number>);
        setDcSweep(null);
        setAcBode(null);
        setTranRes(null);
      } else if (targetMode === 'dcSweep') {
        setDcSweep(d.sweep as DcSweepResult);
        setOpVoltages(null);
        setAcBode(null);
        setTranRes(null);
      } else if (targetMode === 'acBode') {
        setAcBode(d.bode as AcBodeResult);
        setOpVoltages(null);
        setDcSweep(null);
        setTranRes(null);
      } else {
        setTranRes(d.tran as TranResult);
        setOpVoltages(null);
        setDcSweep(null);
        setAcBode(null);
      }
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  useEffect(() => {
    void runAnalysis();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const loadPreset = (id: string) => {
    const p = SPICE_ANALOG_PRESETS.find((x) => x.id === id);
    if (!p) return;
    const stopMs = (p.tStopS ?? 0.003) * 1e3;
    const stepUs = (p.dtS ?? 0.000015) * 1e6;
    setPresetId(p.id);
    setMode(p.defaultMode);
    setSpiceSource(p.spice);
    setSweepSource(p.sweepSource);
    setProbeNode(p.probeNode);
    setStartV(p.startV);
    setStopV(p.stopV);
    setFStartHz(p.fStartHz);
    setFStopHz(p.fStopHz);
    setTStopMs(stopMs);
    setDtUs(stepUs);
    void runAnalysis(p.defaultMode, p.spice, p.sweepSource, p.probeNode, p.startV, p.stopV, p.fStartHz, p.fStopHz, stopMs, stepUs);
  };

  const syncFromBreadboard = () => {
    const cir = exportBoardNetlistToSpice(boardNetlist, supplyV);
    setMode('op');
    setSpiceSource(cir);
    setSweepSource('VDD');
    setProbeNode('vdd');
    void runAnalysis('op', cir, 'VDD', 'vdd', 0, supplyV, 10, 100000, tStopMs, dtUs);
    flashToast('Synced Breadboard netlist -> SPICE .cir');
  };

  const downloadCir = () => {
    const blob = new Blob([spiceSource], { type: 'text/plain;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `${presetId || 'circuit'}.cir`;
    a.click();
    URL.revokeObjectURL(url);
    flashToast(`Downloaded ${presetId || 'circuit'}.cir`);
  };

  // Build DC Sweep SVG curve
  const dcPath = (() => {
    if (!dcSweep || dcSweep.points.length < 2) return null;
    const xs = dcSweep.points.map((p) => p.sweepV);
    const ys = dcSweep.points.map((p) => p.probeV);
    const xMin = Math.min(...xs), xMax = Math.max(...xs);
    const yMin = Math.min(...ys), yMax = Math.max(...ys);
    const dx = Math.max(1e-6, xMax - xMin);
    const dy = Math.max(0.2, yMax - yMin);
    const pts = dcSweep.points
      .map((p) => {
        const x = 24 + ((p.sweepV - xMin) / dx) * 268;
        const y = 96 - ((p.probeV - yMin) / dy) * 82;
        return `${x.toFixed(1)},${y.toFixed(1)}`;
      })
      .join(' ');
    return { pts, xMin, xMax, yMin, yMax };
  })();

  // Build AC Bode Magnitude + Phase SVG curves
  const bodeSvg = (() => {
    if (!acBode || acBode.points.length < 2) return null;
    const logF0 = Math.log10(acBode.points[0].freqHz);
    const logF1 = Math.log10(acBode.points[acBode.points.length - 1].freqHz);
    const dLog = Math.max(0.1, logF1 - logF0);
    const mags = acBode.points.map((p) => p.magDb);
    const mMin = Math.min(...mags, -40);
    const mMax = Math.max(...mags, 6);
    const dMag = Math.max(10, mMax - mMin);

    const magPts = acBode.points
      .map((p) => {
        const x = 24 + ((Math.log10(p.freqHz) - logF0) / dLog) * 268;
        const y = 62 - ((p.magDb - mMin) / dMag) * 52;
        return `${x.toFixed(1)},${y.toFixed(1)}`;
      })
      .join(' ');

    const phasePts = acBode.points
      .map((p) => {
        const x = 24 + ((Math.log10(p.freqHz) - logF0) / dLog) * 268;
        const y = 116 - ((p.phaseDeg + 180) / 360) * 42;
        return `${x.toFixed(1)},${y.toFixed(1)}`;
      })
      .join(' ');

    const fcX = acBode.f3dbHz
      ? 24 + ((Math.log10(acBode.f3dbHz) - logF0) / dLog) * 268
      : null;

    return { magPts, phasePts, mMin, mMax, fcX };
  })();

  // Build Nonlinear Transient (.TRAN) SVG Oscilloscope curve
  const tranSvg = (() => {
    if (!tranRes || tranRes.points.length < 2) return null;
    const tMax = Math.max(1e-9, tranRes.tStopS);
    const yMin = Math.min(tranRes.vMin, 0);
    const yMax = Math.max(tranRes.vMax, yMin + 0.5);
    const dy = Math.max(0.2, yMax - yMin);
    const pts = tranRes.points
      .map((p) => {
        const x = 24 + (p.tS / tMax) * 268;
        const y = 96 - ((p.probeV - yMin) / dy) * 82;
        return `${x.toFixed(1)},${y.toFixed(1)}`;
      })
      .join(' ');
    const zeroY = 96 - ((0 - yMin) / dy) * 82;
    return { pts, yMin, yMax, zeroY };
  })();

  return (
    <div
      data-testid="v9-spice-analog-panel"
      style={{
        background: 'rgba(11,17,27,0.95)',
        border: '1px solid #2b4c6f',
        borderRadius: 8,
        padding: 8,
        marginBottom: 8,
        color: '#e2e8f0',
      }}
    >
      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 6, gap: 4 }}>
        <span style={{ fontSize: 10.5, fontWeight: 700, letterSpacing: '0.05em', color: '#93c5fd' }}>
          SPICE &amp; ANALOG LAB (ep-circuit)
        </span>
        <div style={{ display: 'flex', gap: 4 }}>
          <button
            data-testid="spice-sync-board-btn"
            onClick={syncFromBreadboard}
            style={{ background: '#1e293b', border: '1px solid #475569', color: '#93c5fd', borderRadius: 4, fontSize: 9.5, padding: '2px 5px', cursor: 'pointer' }}
          >
            Sync Board
          </button>
          <button
            data-testid="spice-download-cir-btn"
            onClick={downloadCir}
            style={{ background: '#1e293b', border: '1px solid #475569', color: '#cbd5e1', borderRadius: 4, fontSize: 9.5, padding: '2px 5px', cursor: 'pointer' }}
          >
            .cir
          </button>
        </div>
      </div>

      {/* Preset Selector */}
      <div style={{ display: 'flex', gap: 4, marginBottom: 5 }}>
        <select
          data-testid="spice-preset-select"
          value={presetId}
          onChange={(e) => loadPreset(e.target.value)}
          style={{ width: '100%', background: '#0a101b', color: '#e2e8f0', border: '1px solid #334155', borderRadius: 4, fontSize: 10, padding: '3px 4px' }}
        >
          {SPICE_ANALOG_PRESETS.map((p) => (
            <option key={p.id} value={p.id}>{p.label}</option>
          ))}
        </select>
      </div>

      {/* Mode Selector: DC OP | DC Sweep | AC Bode | TRAN */}
      <div style={{ display: 'flex', gap: 4, marginBottom: 6 }}>
        {(['op', 'dcSweep', 'acBode', 'tran'] as const).map((m) => (
          <button
            key={m}
            data-testid={`spice-mode-${m}`}
            onClick={() => {
              setMode(m);
              void runAnalysis(m);
            }}
            style={{
              flex: 1,
              background: mode === m ? 'rgba(56,189,248,0.22)' : '#141c2b',
              border: mode === m ? '1px solid #38bdf8' : '1px solid #263448',
              color: mode === m ? '#f0f9ff' : '#94a3b8',
              borderRadius: 4,
              fontSize: 9.5,
              fontWeight: mode === m ? 700 : 500,
              padding: '3px 4px',
              cursor: 'pointer',
            }}
          >
            {m === 'op' ? 'DC OP' : m === 'dcSweep' ? 'DC Sweep' : m === 'acBode' ? 'AC Bode' : '.TRAN'}
          </button>
        ))}
      </div>

      {/* .cir Netlist Editor */}
      <textarea
        data-testid="spice-cir-editor"
        rows={6}
        value={spiceSource}
        onChange={(e) => setSpiceSource(e.target.value)}
        spellCheck={false}
        style={{
          width: '100%',
          boxSizing: 'border-box',
          background: '#060a10',
          color: '#e2e8f0',
          border: '1px solid #2b3544',
          borderRadius: 5,
          padding: 6,
          fontFamily: 'monospace',
          fontSize: 10,
          lineHeight: 1.38,
          resize: 'vertical',
          marginBottom: 6,
        }}
      />

      {/* Sweep / Bode / TRAN Parameters + Run Button */}
      <div style={{ display: 'flex', gap: 4, alignItems: 'center', marginBottom: 6, flexWrap: 'wrap', fontSize: 9.5, fontFamily: 'monospace' }}>
        <input
          value={sweepSource}
          onChange={(e) => setSweepSource(e.target.value)}
          title="Sweep/AC Source"
          style={{ width: 38, background: '#0a101b', color: '#fcd34d', border: '1px solid #334155', borderRadius: 4, padding: '2px 4px', fontSize: 9.5 }}
        />
        <span style={{ color: '#64748b' }}>&rarr;</span>
        <input
          value={probeNode}
          onChange={(e) => setProbeNode(e.target.value)}
          title="Probe Node"
          style={{ width: 42, background: '#0a101b', color: '#86efac', border: '1px solid #334155', borderRadius: 4, padding: '2px 4px', fontSize: 9.5 }}
        />
        {mode === 'dcSweep' && (
          <>
            <input type="number" value={startV} onChange={(e) => setStartV(Number(e.target.value))} style={{ width: 42, background: '#0a101b', color: '#cbd5e1', border: '1px solid #334155', borderRadius: 4, padding: '2px 3px', fontSize: 9.5 }} />
            <span style={{ color: '#64748b' }}>..</span>
            <input type="number" value={stopV} onChange={(e) => setStopV(Number(e.target.value))} style={{ width: 42, background: '#0a101b', color: '#cbd5e1', border: '1px solid #334155', borderRadius: 4, padding: '2px 3px', fontSize: 9.5 }} />
          </>
        )}
        {mode === 'acBode' && (
          <>
            <input type="number" value={fStartHz} onChange={(e) => setFStartHz(Number(e.target.value))} style={{ width: 48, background: '#0a101b', color: '#cbd5e1', border: '1px solid #334155', borderRadius: 4, padding: '2px 3px', fontSize: 9.5 }} />
            <span style={{ color: '#64748b' }}>..</span>
            <input type="number" value={fStopHz} onChange={(e) => setFStopHz(Number(e.target.value))} style={{ width: 58, background: '#0a101b', color: '#cbd5e1', border: '1px solid #334155', borderRadius: 4, padding: '2px 3px', fontSize: 9.5 }} />
          </>
        )}
        {mode === 'tran' && (
          <>
            <input
              data-testid="spice-tran-tstop"
              type="number"
              step={0.5}
              min={0.01}
              value={tStopMs}
              onChange={(e) => setTStopMs(Number(e.target.value) || 3)}
              title="Stop time (ms)"
              style={{ width: 44, background: '#0a101b', color: '#cbd5e1', border: '1px solid #334155', borderRadius: 4, padding: '2px 3px', fontSize: 9.5 }}
            />
            <span style={{ color: '#64748b' }}>ms /</span>
            <input
              data-testid="spice-tran-dt"
              type="number"
              step={5}
              min={1}
              value={dtUs}
              onChange={(e) => setDtUs(Number(e.target.value) || 15)}
              title="Time step (us)"
              style={{ width: 42, background: '#0a101b', color: '#cbd5e1', border: '1px solid #334155', borderRadius: 4, padding: '2px 3px', fontSize: 9.5 }}
            />
            <span style={{ color: '#64748b' }}>us</span>
          </>
        )}
        <button
          data-testid="spice-run-btn"
          disabled={busy}
          onClick={() => void runAnalysis()}
          style={{
            flex: 1,
            background: '#1d4ed8',
            border: '1px solid #3b82f6',
            borderRadius: 4,
            color: '#fff',
            fontWeight: 700,
            fontSize: 10,
            padding: '3px 6px',
            cursor: 'pointer',
          }}
        >
          {busy ? 'Solving...' : 'Run SPICE'}
        </button>
      </div>

      {err && (
        <div style={{ color: '#fca5a5', background: 'rgba(127,29,29,0.25)', border: '1px solid #7f1d1d', borderRadius: 4, padding: '4px 6px', fontSize: 9.5, fontFamily: 'monospace', marginBottom: 6 }}>
          {err}
        </div>
      )}

      {/* DC Operating Point Readout */}
      {opVoltages && (
        <div style={{ display: 'grid', gridTemplateColumns: 'repeat(3, 1fr)', gap: 4, fontFamily: 'monospace', fontSize: 10 }}>
          {Object.entries(opVoltages).map(([node, v]) => (
            <div key={node} style={{ background: '#070c15', border: '1px solid #1e293b', borderRadius: 4, padding: '3px 5px' }}>
              <span style={{ color: '#94a3b8' }}>V({node})=</span>
              <span style={{ color: '#86efac', fontWeight: 700 }}>{v.toFixed(3)}V</span>
            </div>
          ))}
        </div>
      )}

      {/* DC Sweep SVG Plotter */}
      {dcPath && dcSweep && (
        <div style={{ background: '#060a12', border: '1px solid #1e293b', borderRadius: 5, padding: 5 }}>
          <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 9.5, fontFamily: 'monospace', color: '#93c5fd', marginBottom: 3 }}>
            <span>V({dcSweep.probeNode}) vs {dcSweep.sourceLabel}</span>
            <span>[{dcPath.yMin.toFixed(2)}V .. {dcPath.yMax.toFixed(2)}V]</span>
          </div>
          <svg data-testid="spice-dc-sweep-svg" viewBox="0 0 300 112" style={{ width: '100%', height: 112, display: 'block' }}>
            <line x1={24} y1={14} x2={24} y2={96} stroke="#334155" strokeWidth={1} />
            <line x1={24} y1={96} x2={292} y2={96} stroke="#334155" strokeWidth={1} />
            <line x1={24} y1={55} x2={292} y2={55} stroke="#1e293b" strokeDasharray="3 3" />
            <polyline fill="none" stroke="#38bdf8" strokeWidth={2} points={dcPath.pts} />
            <text x={26} y={108} fill="#64748b" fontSize={8} fontFamily="monospace">{dcPath.xMin}V</text>
            <text x={264} y={108} fill="#64748b" fontSize={8} fontFamily="monospace">{dcPath.xMax}V</text>
            <text x={2} y={18} fill="#94a3b8" fontSize={7.5} fontFamily="monospace">{dcPath.yMax.toFixed(1)}</text>
            <text x={2} y={96} fill="#94a3b8" fontSize={7.5} fontFamily="monospace">{dcPath.yMin.toFixed(1)}</text>
          </svg>
        </div>
      )}

      {/* AC Bode Dual Magnitude + Phase SVG Plotter */}
      {bodeSvg && acBode && (
        <div style={{ background: '#060a12', border: '1px solid #1e293b', borderRadius: 5, padding: 5 }}>
          <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 9.5, fontFamily: 'monospace', color: '#7dd3fc', marginBottom: 3 }}>
            <span>BODE V({acBode.outputNode}) · DC={acBode.dcGainDb.toFixed(1)}dB</span>
            <span style={{ color: '#fcd34d' }}>
              {acBode.f3dbHz ? `f(-3dB)=${fmtFreq(acBode.f3dbHz)}` : 'Bandpass/Flat'}
            </span>
          </div>
          <svg data-testid="spice-ac-bode-svg" viewBox="0 0 300 128" style={{ width: '100%', height: 128, display: 'block' }}>
            <line x1={24} y1={10} x2={24} y2={62} stroke="#334155" strokeWidth={1} />
            <line x1={24} y1={62} x2={292} y2={62} stroke="#334155" strokeWidth={1} />
            {bodeSvg.fcX !== null && (
              <line x1={bodeSvg.fcX} y1={10} x2={bodeSvg.fcX} y2={116} stroke="#f59e0b" strokeDasharray="2 2" strokeWidth={1} />
            )}
            <polyline fill="none" stroke="#22c55e" strokeWidth={1.8} points={bodeSvg.magPts} />
            <text x={2} y={16} fill="#86efac" fontSize={7.5} fontFamily="monospace">{bodeSvg.mMax.toFixed(0)}dB</text>
            <text x={2} y={62} fill="#86efac" fontSize={7.5} fontFamily="monospace">{bodeSvg.mMin.toFixed(0)}dB</text>
            <line x1={24} y1={74} x2={24} y2={116} stroke="#334155" strokeWidth={1} />
            <line x1={24} y1={95} x2={292} y2={95} stroke="#1e293b" strokeDasharray="3 3" />
            <line x1={24} y1={116} x2={292} y2={116} stroke="#334155" strokeWidth={1} />
            <polyline fill="none" stroke="#a78bfa" strokeWidth={1.6} points={bodeSvg.phasePts} />
            <text x={2} y={80} fill="#c4b5fd" fontSize={7.5} fontFamily="monospace">+180°</text>
            <text x={2} y={116} fill="#c4b5fd" fontSize={7.5} fontFamily="monospace">-180°</text>
            <text x={26} y={126} fill="#64748b" fontSize={7.5} fontFamily="monospace">{fmtFreq(acBode.points[0].freqHz)}</text>
            <text x={236} y={126} fill="#64748b" fontSize={7.5} fontFamily="monospace">{fmtFreq(acBode.points[acBode.points.length - 1].freqHz)}</text>
          </svg>
        </div>
      )}

      {/* Nonlinear Time-Domain (.TRAN) Oscilloscope SVG Plotter */}
      {tranSvg && tranRes && (
        <div style={{ background: '#060a12', border: '1px solid #1e293b', borderRadius: 5, padding: 5 }}>
          <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 9.5, fontFamily: 'monospace', color: '#fde047', marginBottom: 3 }}>
            <span>TRAN V({tranRes.probeNode}) · Vpp={tranRes.vPp.toFixed(2)}V</span>
            <span style={{ color: '#86efac' }}>[{tranRes.vMin.toFixed(2)}V .. {tranRes.vMax.toFixed(2)}V]</span>
          </div>
          <svg data-testid="spice-tran-svg" viewBox="0 0 300 112" style={{ width: '100%', height: 112, display: 'block' }}>
            <line x1={24} y1={14} x2={24} y2={96} stroke="#334155" strokeWidth={1} />
            <line x1={24} y1={96} x2={292} y2={96} stroke="#334155" strokeWidth={1} />
            <line x1={24} y1={tranSvg.zeroY} x2={292} y2={tranSvg.zeroY} stroke="#1e293b" strokeDasharray="3 3" />
            <polyline fill="none" stroke="#facc15" strokeWidth={1.9} points={tranSvg.pts} />
            <text x={26} y={108} fill="#64748b" fontSize={8} fontFamily="monospace">0 s</text>
            <text x={242} y={108} fill="#64748b" fontSize={8} fontFamily="monospace">{fmtTime(tranRes.tStopS)}</text>
            <text x={2} y={18} fill="#fde047" fontSize={7.5} fontFamily="monospace">{tranSvg.yMax.toFixed(1)}</text>
            <text x={2} y={96} fill="#94a3b8" fontSize={7.5} fontFamily="monospace">{tranSvg.yMin.toFixed(1)}</text>
          </svg>
        </div>
      )}
    </div>
  );
}