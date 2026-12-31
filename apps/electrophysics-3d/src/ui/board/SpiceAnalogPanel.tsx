import React, { useEffect, useState } from 'react';
import { kernelClient } from '../../desktop/kernelClient.js';
import { flashToast } from '../../state/store.js';
import {
  SPICE_ANALOG_PRESETS,
  exportBoardNetlistToSpice,
  type SpiceAnalysisMode,
  type SpiceInnerMode,
  type SpicePreset,
} from '../../bays/board/spicePresets.mjs';

interface Props {
  boardNetlist: unknown;
  supplyV: number;
}

type SpiceMode = SpiceAnalysisMode;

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

interface BodeMeasResult {
  dcGainDb: number;
  peakGainDb: number;
  f3dbHz: number | null;
  unityGainHz: number | null;
  phaseMarginDeg: number | null;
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

interface TranMeasResult {
  vMin: number;
  vMax: number;
  vPp: number;
  vAvg: number;
  vRms: number;
  riseTime10_90S: number | null;
  overshootPct: number | null;
}

interface NoiseResult {
  outputNode: string;
  tempC: number;
  fStartHz: number;
  fStopHz: number;
  integratedRmsV: number;
  dcSpotVRtHz: number;
  peakSpotVRtHz: number;
  points: Array<{ freqHz: number; outNoiseVRtHz: number; inNoiseVRtHz: number | null }>;
  contributors: Array<{ label: string; mechanism: string; rmsV: number; sharePct: number }>;
}

interface FourierResult {
  probeNode: string;
  fundamentalHz: number;
  cyclesAnalyzed: number;
  dcOffsetV: number;
  fundamentalV: number;
  thdPct: number;
  thdDb: number;
  sinadDb: number;
  enob: number;
  harmonics: Array<{ order: number; freqHz: number; magV: number; magDbc: number; phaseDeg: number }>;
}

interface StepResult {
  paramName: string;
  analysisMode: SpiceInnerMode;
  probeNode: string;
  runs: Array<{
    paramValue: number;
    meas: Record<string, number>;
    opVoltages: Record<string, number> | null;
    dcSweep: DcSweepResult | null;
    acBode: AcBodeResult | null;
    tran: TranResult | null;
  }>;
}

const STEP_COLORS = ['#38bdf8', '#22c55e', '#f59e0b', '#f472b6', '#a78bfa', '#fb7185'];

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

function fmtNoiseV(v: number): string {
  if (v >= 1e-3) return `${(v * 1e3).toFixed(2)} mV`;
  if (v >= 1e-6) return `${(v * 1e6).toFixed(2)} uV`;
  return `${(v * 1e9).toFixed(2)} nV`;
}

function fmtParam(v: number): string {
  if (Math.abs(v) >= 1e6) return `${(v / 1e6).toFixed(2)}M`;
  if (Math.abs(v) >= 1e3) return `${(v / 1e3).toFixed(2)}k`;
  if (Math.abs(v) > 0 && Math.abs(v) < 1e-6) return `${(v * 1e9).toFixed(1)}n`;
  if (Math.abs(v) > 0 && Math.abs(v) < 1e-3) return `${(v * 1e6).toFixed(1)}u`;
  return `${Number(v.toPrecision(4))}`;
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
  const [tempC, setTempC] = useState<number>(initial.tempC ?? 27.0);
  const [fundamentalHz, setFundamentalHz] = useState<number>(initial.fundamentalHz ?? 1000);
  const [stepAnalysis, setStepAnalysis] = useState<SpiceInnerMode>(initial.stepAnalysis ?? 'acBode');
  const [busy, setBusy] = useState<boolean>(false);
  const [err, setErr] = useState<string | null>(null);
  const [opVoltages, setOpVoltages] = useState<Record<string, number> | null>(null);
  const [dcSweep, setDcSweep] = useState<DcSweepResult | null>(null);
  const [acBode, setAcBode] = useState<AcBodeResult | null>(null);
  const [bodeMeas, setBodeMeas] = useState<BodeMeasResult | null>(null);
  const [tranRes, setTranRes] = useState<TranResult | null>(null);
  const [tranMeas, setTranMeas] = useState<TranMeasResult | null>(null);
  const [noiseRes, setNoiseRes] = useState<NoiseResult | null>(null);
  const [fourierRes, setFourierRes] = useState<FourierResult | null>(null);
  const [stepRes, setStepRes] = useState<StepResult | null>(null);

  const clearResults = () => {
    setOpVoltages(null);
    setDcSweep(null);
    setAcBode(null);
    setBodeMeas(null);
    setTranRes(null);
    setTranMeas(null);
    setNoiseRes(null);
    setFourierRes(null);
    setStepRes(null);
  };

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
    stepUs: number = dtUs,
    tC: number = tempC,
    f0Hz: number = fundamentalHz,
    stepInner: SpiceInnerMode = stepAnalysis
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
        points: targetMode === 'noise' ? 101 : targetMode === 'acBode' || targetMode === 'step' ? 61 : 41,
        fStartHz: f0,
        fStopHz: f1,
        tStopS: Math.max(1e-6, stopMs * 1e-3),
        dtS: Math.max(1e-8, stepUs * 1e-6),
        tempC: tC,
        fundamentalHz: targetMode === 'fft' && f0Hz > 0 ? f0Hz : undefined,
        stepAnalysis: stepInner,
      });
      if (!resp.admitted || !resp.data) {
        setErr(resp.reason ?? 'SPICE simulation refused');
        return;
      }
      const d = resp.data as Record<string, any>;
      clearResults();
      if (targetMode === 'op') {
        setOpVoltages((d.nodeVoltages ?? {}) as Record<string, number>);
      } else if (targetMode === 'dcSweep') {
        setDcSweep(d.sweep as DcSweepResult);
      } else if (targetMode === 'acBode') {
        setAcBode(d.bode as AcBodeResult);
        setBodeMeas((d.meas ?? null) as BodeMeasResult | null);
      } else if (targetMode === 'tran') {
        setTranRes(d.tran as TranResult);
        setTranMeas((d.meas ?? null) as TranMeasResult | null);
      } else if (targetMode === 'noise') {
        setNoiseRes(d.noise as NoiseResult);
      } else if (targetMode === 'fft') {
        setFourierRes(d.fourier as FourierResult);
      } else if (targetMode === 'step') {
        setStepRes(d.step as StepResult);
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
    const tC = p.tempC ?? 27.0;
    const f0Hz = p.fundamentalHz ?? 1000;
    const stepInner: SpiceInnerMode = p.stepAnalysis ?? 'acBode';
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
    setTempC(tC);
    setFundamentalHz(f0Hz);
    setStepAnalysis(stepInner);
    void runAnalysis(
      p.defaultMode,
      p.spice,
      p.sweepSource,
      p.probeNode,
      p.startV,
      p.stopV,
      p.fStartHz,
      p.fStopHz,
      stopMs,
      stepUs,
      tC,
      f0Hz,
      stepInner
    );
  };

  const syncFromBreadboard = () => {
    const cir = exportBoardNetlistToSpice(boardNetlist, supplyV);
    setMode('op');
    setSpiceSource(cir);
    setSweepSource('VDD');
    setProbeNode('vdd');
    void runAnalysis('op', cir, 'VDD', 'vdd', 0, supplyV, 10, 100000, tStopMs, dtUs, tempC, fundamentalHz, stepAnalysis);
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

  const noiseSvg = (() => {
    if (!noiseRes || noiseRes.points.length < 2) return null;
    const logF0 = Math.log10(noiseRes.points[0].freqHz);
    const logF1 = Math.log10(noiseRes.points[noiseRes.points.length - 1].freqHz);
    const dLog = Math.max(0.1, logF1 - logF0);
    const spots = noiseRes.points.map((p) => Math.max(1e-15, p.outNoiseVRtHz));
    const logYMax = Math.log10(Math.max(...spots));
    const logYMin = Math.min(logYMax - 3, Math.log10(Math.min(...spots)));
    const dLogY = Math.max(0.5, logYMax - logYMin);
    const pts = noiseRes.points
      .map((p, idx) => {
        const x = 24 + ((Math.log10(p.freqHz) - logF0) / dLog) * 268;
        const y = 94 - ((Math.log10(spots[idx]) - logYMin) / dLogY) * 80;
        return `${x.toFixed(1)},${y.toFixed(1)}`;
      })
      .join(' ');
    return { pts, maxSpot: Math.max(...spots), minSpot: Math.pow(10, logYMin) };
  })();

  const stepSvg = (() => {
    if (!stepRes || stepRes.runs.length === 0) return null;
    if (stepRes.analysisMode === 'acBode') {
      const valid = stepRes.runs.filter((r) => r.acBode && r.acBode.points.length >= 2);
      if (valid.length === 0) return null;
      const firstPts = valid[0].acBode!.points;
      const logF0 = Math.log10(firstPts[0].freqHz);
      const logF1 = Math.log10(firstPts[firstPts.length - 1].freqHz);
      const dLog = Math.max(0.1, logF1 - logF0);
      const allMags = valid.flatMap((r) => r.acBode!.points.map((p) => p.magDb));
      const mMin = Math.min(...allMags, -40);
      const mMax = Math.max(...allMags, 6);
      const dMag = Math.max(10, mMax - mMin);
      const traces = valid.map((r, i) => ({
        label: fmtParam(r.paramValue),
        color: STEP_COLORS[i % STEP_COLORS.length],
        pts: r.acBode!.points
          .map((p) => {
            const x = 24 + ((Math.log10(p.freqHz) - logF0) / dLog) * 268;
            const y = 94 - ((p.magDb - mMin) / dMag) * 80;
            return `${x.toFixed(1)},${y.toFixed(1)}`;
          })
          .join(' '),
      }));
      return {
        traces,
        xLeft: fmtFreq(firstPts[0].freqHz),
        xRight: fmtFreq(firstPts[firstPts.length - 1].freqHz),
        yTop: `${mMax.toFixed(0)}dB`,
        yBot: `${mMin.toFixed(0)}dB`,
      };
    }
    if (stepRes.analysisMode === 'tran') {
      const valid = stepRes.runs.filter((r) => r.tran && r.tran.points.length >= 2);
      if (valid.length === 0) return null;
      const tMax = Math.max(...valid.map((r) => r.tran!.tStopS), 1e-9);
      const yMin = Math.min(...valid.map((r) => r.tran!.vMin), 0);
      const yMax = Math.max(...valid.map((r) => r.tran!.vMax), yMin + 0.5);
      const dy = Math.max(0.2, yMax - yMin);
      const traces = valid.map((r, i) => ({
        label: fmtParam(r.paramValue),
        color: STEP_COLORS[i % STEP_COLORS.length],
        pts: r.tran!.points
          .map((p) => {
            const x = 24 + (p.tS / tMax) * 268;
            const y = 94 - ((p.probeV - yMin) / dy) * 80;
            return `${x.toFixed(1)},${y.toFixed(1)}`;
          })
          .join(' '),
      }));
      return {
        traces,
        xLeft: '0 s',
        xRight: fmtTime(tMax),
        yTop: `${yMax.toFixed(1)}V`,
        yBot: `${yMin.toFixed(1)}V`,
      };
    }
    return null;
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

      {/* Core Mode Selector: DC OP | DC Sweep | AC Bode | TRAN */}
      <div style={{ display: 'flex', gap: 4, marginBottom: 4 }}>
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

      {/* Track 5A Industrial Mode Selector: .NOISE | .FOUR / FFT | .STEP PARAM */}
      <div style={{ display: 'flex', gap: 4, marginBottom: 6 }}>
        {(['noise', 'fft', 'step'] as const).map((m) => (
          <button
            key={m}
            data-testid={`spice-mode-${m}`}
            onClick={() => {
              setMode(m);
              void runAnalysis(m);
            }}
            style={{
              flex: 1,
              background: mode === m ? 'rgba(168,85,247,0.24)' : '#121826',
              border: mode === m ? '1px solid #a855f7' : '1px solid #263448',
              color: mode === m ? '#f5f3ff' : '#94a3b8',
              borderRadius: 4,
              fontSize: 9.2,
              fontWeight: mode === m ? 700 : 500,
              padding: '3px 4px',
              cursor: 'pointer',
            }}
          >
            {m === 'noise' ? '.NOISE PSD' : m === 'fft' ? '.FOUR / FFT' : '.STEP PARAM'}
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

      {/* Parameters + Run Button */}
      <div style={{ display: 'flex', gap: 4, alignItems: 'center', marginBottom: 6, flexWrap: 'wrap', fontSize: 9.5, fontFamily: 'monospace' }}>
        <input
          value={sweepSource}
          onChange={(e) => setSweepSource(e.target.value)}
          title="Sweep/AC/Input Source"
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
        {(mode === 'acBode' || mode === 'noise') && (
          <>
            <input type="number" value={fStartHz} onChange={(e) => setFStartHz(Number(e.target.value))} style={{ width: 48, background: '#0a101b', color: '#cbd5e1', border: '1px solid #334155', borderRadius: 4, padding: '2px 3px', fontSize: 9.5 }} />
            <span style={{ color: '#64748b' }}>..</span>
            <input type="number" value={fStopHz} onChange={(e) => setFStopHz(Number(e.target.value))} style={{ width: 62, background: '#0a101b', color: '#cbd5e1', border: '1px solid #334155', borderRadius: 4, padding: '2px 3px', fontSize: 9.5 }} />
          </>
        )}
        {mode === 'noise' && (
          <input
            type="number"
            value={tempC}
            onChange={(e) => setTempC(Number(e.target.value))}
            title="Temperature (C)"
            style={{ width: 42, background: '#0a101b', color: '#fca5a5', border: '1px solid #334155', borderRadius: 4, padding: '2px 3px', fontSize: 9.5 }}
          />
        )}
        {(mode === 'tran' || mode === 'fft') && (
          <>
            <input
              data-testid="spice-tran-tstop"
              type="number"
              step={0.5}
              min={0.01}
              value={tStopMs}
              onChange={(e) => setTStopMs(Number(e.target.value) || 3)}
              title="Stop time (ms)"
              style={{ width: 42, background: '#0a101b', color: '#cbd5e1', border: '1px solid #334155', borderRadius: 4, padding: '2px 3px', fontSize: 9.5 }}
            />
            <span style={{ color: '#64748b' }}>ms/</span>
            <input
              data-testid="spice-tran-dt"
              type="number"
              step={5}
              min={1}
              value={dtUs}
              onChange={(e) => setDtUs(Number(e.target.value) || 15)}
              title="Time step (us)"
              style={{ width: 40, background: '#0a101b', color: '#cbd5e1', border: '1px solid #334155', borderRadius: 4, padding: '2px 3px', fontSize: 9.5 }}
            />
            <span style={{ color: '#64748b' }}>us</span>
          </>
        )}
        {mode === 'fft' && (
          <input
            type="number"
            value={fundamentalHz}
            onChange={(e) => setFundamentalHz(Number(e.target.value) || 1000)}
            title="Fundamental f0 (Hz)"
            style={{ width: 48, background: '#0a101b', color: '#c4b5fd', border: '1px solid #334155', borderRadius: 4, padding: '2px 3px', fontSize: 9.5 }}
          />
        )}
        {mode === 'step' && (
          <select
            value={stepAnalysis}
            onChange={(e) => setStepAnalysis(e.target.value as SpiceInnerMode)}
            style={{ background: '#0a101b', color: '#e2e8f0', border: '1px solid #334155', borderRadius: 4, padding: '2px 4px', fontSize: 9.5 }}
          >
            <option value="acBode">AC Bode</option>
            <option value="tran">.TRAN</option>
            <option value="dcSweep">DC Sweep</option>
            <option value="op">DC OP</option>
          </select>
        )}
        <button
          data-testid="spice-run-btn"
          disabled={busy}
          onClick={() => void runAnalysis()}
          style={{
            flex: 1,
            background: 'var(--ep-accent)',
            border: '1px solid var(--ep-accent)',
            borderRadius: 4,
            color: '#081018',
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

      {/* AC Bode Dual Magnitude + Phase SVG Plotter + .MEAS */}
      {bodeSvg && acBode && (
        <div style={{ background: '#060a12', border: '1px solid #1e293b', borderRadius: 5, padding: 5 }}>
          <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 9.5, fontFamily: 'monospace', color: '#7dd3fc', marginBottom: 3 }}>
            <span>BODE V({acBode.outputNode}) | DC={acBode.dcGainDb.toFixed(1)}dB</span>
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
            <text x={2} y={80} fill="#c4b5fd" fontSize={7.5} fontFamily="monospace">+180</text>
            <text x={2} y={116} fill="#c4b5fd" fontSize={7.5} fontFamily="monospace">-180</text>
            <text x={26} y={126} fill="#64748b" fontSize={7.5} fontFamily="monospace">{fmtFreq(acBode.points[0].freqHz)}</text>
            <text x={236} y={126} fill="#64748b" fontSize={7.5} fontFamily="monospace">{fmtFreq(acBode.points[acBode.points.length - 1].freqHz)}</text>
          </svg>
          {bodeMeas && (
            <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 9, fontFamily: 'monospace', color: '#94a3b8', marginTop: 3 }}>
              <span>Peak={bodeMeas.peakGainDb.toFixed(1)}dB</span>
              <span>{bodeMeas.unityGainHz ? `GBW=${fmtFreq(bodeMeas.unityGainHz)}` : 'No 0dB cross'}</span>
              <span>{bodeMeas.phaseMarginDeg !== null ? `PM=${bodeMeas.phaseMarginDeg.toFixed(1)} deg` : ''}</span>
            </div>
          )}
        </div>
      )}

      {/* Nonlinear Time-Domain (.TRAN) Oscilloscope SVG Plotter + .MEAS */}
      {tranSvg && tranRes && (
        <div style={{ background: '#060a12', border: '1px solid #1e293b', borderRadius: 5, padding: 5 }}>
          <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 9.5, fontFamily: 'monospace', color: '#fde047', marginBottom: 3 }}>
            <span>TRAN V({tranRes.probeNode}) | Vpp={tranRes.vPp.toFixed(2)}V</span>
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
          {tranMeas && (
            <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 9, fontFamily: 'monospace', color: '#94a3b8', marginTop: 3 }}>
              <span>Vrms={tranMeas.vRms.toFixed(2)}V</span>
              <span>Vavg={tranMeas.vAvg.toFixed(2)}V</span>
              <span>{tranMeas.riseTime10_90S ? `tr=${fmtTime(tranMeas.riseTime10_90S)}` : ''}</span>
            </div>
          )}
        </div>
      )}

      {/* Track 5A: .NOISE Adjoint PSD + Integrated RMS + Contributors */}
      {noiseSvg && noiseRes && (
        <div style={{ background: '#060a12', border: '1px solid #3b2667', borderRadius: 5, padding: 5 }}>
          <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 9.5, fontFamily: 'monospace', color: '#d8b4fe', marginBottom: 3 }}>
            <span>NOISE V({noiseRes.outputNode}) @ {noiseRes.tempC.toFixed(1)}C</span>
            <span style={{ color: '#86efac', fontWeight: 700 }}>Vrms={fmtNoiseV(noiseRes.integratedRmsV)}</span>
          </div>
          <svg data-testid="spice-noise-svg" viewBox="0 0 300 110" style={{ width: '100%', height: 110, display: 'block' }}>
            <line x1={24} y1={14} x2={24} y2={94} stroke="#334155" strokeWidth={1} />
            <line x1={24} y1={94} x2={292} y2={94} stroke="#334155" strokeWidth={1} />
            <polyline fill="none" stroke="#c084fc" strokeWidth={1.9} points={noiseSvg.pts} />
            <text x={2} y={18} fill="#d8b4fe" fontSize={7} fontFamily="monospace">{fmtNoiseV(noiseSvg.maxSpot)}</text>
            <text x={2} y={94} fill="#94a3b8" fontSize={7} fontFamily="monospace">{fmtNoiseV(noiseSvg.minSpot)}</text>
            <text x={26} y={106} fill="#64748b" fontSize={7.5} fontFamily="monospace">{fmtFreq(noiseRes.fStartHz)}</text>
            <text x={232} y={106} fill="#64748b" fontSize={7.5} fontFamily="monospace">{fmtFreq(noiseRes.fStopHz)}</text>
          </svg>
          <div style={{ marginTop: 4, fontSize: 9, fontFamily: 'monospace', color: '#cbd5e1' }}>
            {noiseRes.contributors.slice(0, 3).map((c) => (
              <div key={c.label} style={{ display: 'flex', justifyContent: 'space-between', padding: '1px 0' }}>
                <span>{c.label} ({c.mechanism.split(' ')[0]})</span>
                <span style={{ color: '#fcd34d' }}>{fmtNoiseV(c.rmsV)} ({c.sharePct.toFixed(1)}%)</span>
              </div>
            ))}
          </div>
        </div>
      )}

      {/* Track 5A: .FOUR / FFT Harmonic Distortion Spectrum */}
      {fourierRes && (
        <div style={{ background: '#060a12', border: '1px solid #3b2667', borderRadius: 5, padding: 5 }}>
          <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 9.5, fontFamily: 'monospace', color: '#f9a8d4', marginBottom: 3 }}>
            <span>FFT f0={fmtFreq(fourierRes.fundamentalHz)} | V1={fourierRes.fundamentalV.toFixed(2)}V</span>
            <span style={{ color: fourierRes.thdPct > 5 ? '#fca5a5' : '#86efac', fontWeight: 700 }}>
              THD={fourierRes.thdPct.toFixed(2)}%
            </span>
          </div>
          <svg data-testid="spice-fft-svg" viewBox="0 0 300 108" style={{ width: '100%', height: 108, display: 'block' }}>
            <line x1={24} y1={12} x2={24} y2={92} stroke="#334155" strokeWidth={1} />
            <line x1={24} y1={92} x2={292} y2={92} stroke="#334155" strokeWidth={1} />
            {fourierRes.harmonics.map((h, idx) => {
              const clamped = Math.max(-80, Math.min(0, h.magDbc));
              const barH = ((clamped + 80) / 80) * 76;
              const x = 32 + idx * 28;
              return (
                <g key={h.order}>
                  <rect
                    x={x}
                    y={92 - barH}
                    width={16}
                    height={Math.max(1, barH)}
                    fill={h.order === 1 ? '#38bdf8' : '#f472b6'}
                    rx={2}
                  />
                  <text x={x + 2} y={104} fill="#94a3b8" fontSize={7.5} fontFamily="monospace">H{h.order}</text>
                </g>
              );
            })}
            <text x={2} y={18} fill="#94a3b8" fontSize={7} fontFamily="monospace">0dB</text>
            <text x={2} y={92} fill="#94a3b8" fontSize={7} fontFamily="monospace">-80</text>
          </svg>
          <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 9, fontFamily: 'monospace', color: '#94a3b8', marginTop: 3 }}>
            <span>DC={fourierRes.dcOffsetV.toFixed(2)}V</span>
            <span>THD={fourierRes.thdDb.toFixed(1)}dBc</span>
            <span>SINAD={fourierRes.sinadDb.toFixed(1)}dB ({fourierRes.enob.toFixed(1)}b)</span>
          </div>
        </div>
      )}

      {/* Track 5A: .STEP PARAM Multi-Corner Family Overlay + .MEAS Table */}
      {stepRes && (
        <div style={{ background: '#060a12', border: '1px solid #3b2667', borderRadius: 5, padding: 5 }}>
          <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 9.5, fontFamily: 'monospace', color: '#7dd3fc', marginBottom: 3 }}>
            <span>.STEP {stepRes.paramName} ({stepRes.runs.length} corners)</span>
            <span style={{ color: '#c4b5fd' }}>{stepRes.analysisMode}</span>
          </div>
          {stepSvg && (
            <svg data-testid="spice-step-svg" viewBox="0 0 300 110" style={{ width: '100%', height: 110, display: 'block' }}>
              <line x1={24} y1={14} x2={24} y2={94} stroke="#334155" strokeWidth={1} />
              <line x1={24} y1={94} x2={292} y2={94} stroke="#334155" strokeWidth={1} />
              {stepSvg.traces.map((tr) => (
                <polyline key={tr.label} fill="none" stroke={tr.color} strokeWidth={1.6} points={tr.pts} />
              ))}
              <text x={2} y={18} fill="#94a3b8" fontSize={7} fontFamily="monospace">{stepSvg.yTop}</text>
              <text x={2} y={94} fill="#94a3b8" fontSize={7} fontFamily="monospace">{stepSvg.yBot}</text>
              <text x={26} y={106} fill="#64748b" fontSize={7.5} fontFamily="monospace">{stepSvg.xLeft}</text>
              <text x={236} y={106} fill="#64748b" fontSize={7.5} fontFamily="monospace">{stepSvg.xRight}</text>
            </svg>
          )}
          <div style={{ marginTop: 4, fontSize: 9, fontFamily: 'monospace' }}>
            {stepRes.runs.map((r, i) => (
              <div key={r.paramValue} style={{ display: 'flex', justifyContent: 'space-between', padding: '1px 0', color: STEP_COLORS[i % STEP_COLORS.length] }}>
                <span>{stepRes.paramName}={fmtParam(r.paramValue)}</span>
                <span style={{ color: '#cbd5e1' }}>
                  {r.meas.f3dbHz !== undefined
                    ? `f(-3dB)=${fmtFreq(r.meas.f3dbHz)}`
                    : r.meas.vPp !== undefined
                    ? `Vpp=${r.meas.vPp.toFixed(2)}V`
                    : r.meas.probeV !== undefined
                    ? `V=${r.meas.probeV.toFixed(3)}V`
                    : `max=${(r.meas.probeMaxV ?? 0).toFixed(2)}V`}
                </span>
              </div>
            ))}
          </div>
        </div>
      )}
    </div>
  );
}