import React, { useEffect, useRef, useState } from 'react';
import {
  TELEMETRY_CHANNELS,
  TELEMETRY_CHANNEL_COUNT,
  readChannelInto,
  type TelemetryHistory,
} from './telemetryScope.mjs';
import {
  HORIZONTAL_DIVISIONS,
  SCOPE_TIME_PER_DIV_MS,
  SCOPE_VOLTS_PER_DIV,
  VERTICAL_DIVISIONS,
  computeCursorMetrics,
  findTriggerIndex,
  valueToScopeY,
  type ScopeCursorMetrics,
} from './scopeMath.mjs';
import { getLiveTelemetrySnapshot, useLiveTelemetry } from '../../engine/liveTelemetry.js';

const BOARD_RING_LEN = 240;

/**
 * v7.0 Milestone 3 — Calibrated Multi-Channel Bench Oscilloscope.
 * Preserves WP-1.6 zero-allocation solver-frame typed-array capture while adding:
 *  - 10x8 division graticule with V/div & Time/div scales
 *  - Rising / Falling / Auto trigger with threshold line
 *  - Run / Hold freeze capture
 *  - Interactive T1 / T2 measurement cursors (dt, f, dV, Vpp)
 *  - Automatic live Board Lab telemetry capture (VDD, Probe Net, I_rail)
 */
export function SolverScope({ history }: { history: TelemetryHistory }): React.ReactElement {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const scratchRef = useRef<Float64Array>(new Float64Array(history.ringLen));
  const boardVddRef = useRef<Float64Array>(new Float64Array(BOARD_RING_LEN));
  const boardProbeRef = useRef<Float64Array>(new Float64Array(BOARD_RING_LEN));
  const boardCurrRef = useRef<Float64Array>(new Float64Array(BOARD_RING_LEN));
  const boardCountRef = useRef(0);
  const boardHeadRef = useRef(0);

  const liveSnap = useLiveTelemetry();
  const [sourceMode, setSourceMode] = useState<'auto' | 'solver' | 'board'>('auto');
  const [voltsPerDiv, setVoltsPerDiv] = useState<number>(0); // 0 = Auto
  const [timePerDivMs, setTimePerDivMs] = useState<number>(100);
  const [triggerSlope, setTriggerSlope] = useState<'auto' | 'rising' | 'falling'>('auto');
  const [triggerLevel, setTriggerLevel] = useState<number>(1.5);
  const [held, setHeld] = useState(false);
  const [cursorsOn, setCursorsOn] = useState(true);
  const [cursorA, setCursorA] = useState(0.25);
  const [cursorB, setCursorB] = useState(0.75);
  const [metrics, setMetrics] = useState<ScopeCursorMetrics | null>(null);

  const effectiveBoardMode = sourceMode === 'board' || (sourceMode === 'auto' && liveSnap !== null);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext('2d')!;

    const timer = setInterval(() => {
      // Sample live Board Lab telemetry into pre-allocated ring buffers when not held
      const snap = getLiveTelemetrySnapshot();
      if (snap && !held) {
        const h = boardHeadRef.current;
        boardVddRef.current[h] = snap.vddV;
        boardProbeRef.current[h] = snap.probeV ?? snap.vddV;
        boardCurrRef.current[h] = snap.iRailMa;
        boardHeadRef.current = (h + 1) % BOARD_RING_LEN;
        if (boardCountRef.current < BOARD_RING_LEN) boardCountRef.current += 1;
      }

      const W = canvas.width;
      const H = canvas.height;
      const padY = 12;

      // Dark bench CRT background
      ctx.fillStyle = '#070b11';
      ctx.fillRect(0, 0, W, H);

      // 10x8 Engineering Graticule
      ctx.strokeStyle = '#152030';
      ctx.lineWidth = 1;
      for (let gx = 1; gx < HORIZONTAL_DIVISIONS; gx++) {
        const x = (W * gx) / HORIZONTAL_DIVISIONS;
        ctx.beginPath();
        ctx.moveTo(x, 0);
        ctx.lineTo(x, H);
        ctx.stroke();
      }
      for (let gy = 1; gy < VERTICAL_DIVISIONS; gy++) {
        const y = padY + ((H - padY * 2) * gy) / VERTICAL_DIVISIONS;
        ctx.beginPath();
        ctx.moveTo(0, y);
        ctx.lineTo(W, y);
        ctx.stroke();
      }

      // Ground baseline (1 division from bottom)
      const zeroY = valueToScopeY(0, H, voltsPerDiv || 1, 1, padY);
      ctx.strokeStyle = '#23344a';
      ctx.beginPath();
      ctx.moveTo(0, zeroY);
      ctx.lineTo(W, zeroY);
      ctx.stroke();

      // Trigger threshold dashed line (when armed)
      if (triggerSlope !== 'auto') {
        const trigY = valueToScopeY(triggerLevel, H, voltsPerDiv || 1, Math.max(5, triggerLevel * 1.5), padY);
        ctx.save();
        ctx.strokeStyle = 'rgba(245,158,11,0.75)';
        ctx.setLineDash([5, 4]);
        ctx.beginPath();
        ctx.moveTo(0, trigY);
        ctx.lineTo(W, trigY);
        ctx.stroke();
        ctx.setLineDash([]);
        ctx.fillStyle = '#f59e0b';
        ctx.font = '10px monospace';
        ctx.fillText(`TRIG ${triggerLevel.toFixed(1)}V`, W - 82, Math.max(12, trigY - 3));
        ctx.restore();
      }

      const visibleSamples = Math.max(
        16,
        Math.min(BOARD_RING_LEN, Math.round((timePerDivMs * HORIZONTAL_DIVISIONS) / 120)),
      );

      let primarySeries: Float64Array | null = null;
      let primaryCount = 0;

      if (effectiveBoardMode && boardCountRef.current >= 2) {
        const count = Math.min(boardCountRef.current, visibleSamples);
        const readOrdered = (ring: Float64Array): Float64Array => {
          const out = new Float64Array(count);
          const start = (boardHeadRef.current - count + BOARD_RING_LEN * 2) % BOARD_RING_LEN;
          for (let i = 0; i < count; i++) out[i] = ring[(start + i) % BOARD_RING_LEN];
          return out;
        };

        const vddArr = readOrdered(boardVddRef.current);
        const probeArr = readOrdered(boardProbeRef.current);
        const currArr = readOrdered(boardCurrRef.current);
        const trigIdx = findTriggerIndex(probeArr, count, triggerLevel, triggerSlope);
        const plotLen = Math.max(2, count - trigIdx);

        const boardChannels = [
          { label: 'CH1 VDD', unit: 'V', color: '#38bdf8', data: vddArr, autoMax: Math.max(6, (snap?.vddV ?? 5) * 1.2) },
          { label: `CH2 ${snap?.probeNet ?? 'PROBE'}`, unit: 'V', color: '#4ade80', data: probeArr, autoMax: Math.max(6, (snap?.vddV ?? 5) * 1.2) },
          { label: 'CH3 I_rail', unit: 'mA', color: '#fbbf24', data: currArr, autoMax: Math.max(10, (snap?.iRailMa ?? 5) * 1.4) },
        ];

        ctx.lineCap = 'round';
        ctx.lineJoin = 'round';
        for (const ch of boardChannels) {
          ctx.strokeStyle = ch.color;
          ctx.lineWidth = 2;
          ctx.beginPath();
          for (let i = 0; i < plotLen; i++) {
            const x = (i / (plotLen - 1)) * W;
            const y = valueToScopeY(ch.data[trigIdx + i], H, ch.unit === 'V' ? voltsPerDiv : 0, ch.autoMax, padY);
            if (i === 0) ctx.moveTo(x, y);
            else ctx.lineTo(x, y);
          }
          ctx.stroke();
        }

        primarySeries = probeArr.subarray(trigIdx, trigIdx + plotLen);
        primaryCount = plotLen;
      } else if (history.samples === 0) {
        ctx.font = '12px monospace';
        ctx.fillStyle = '#6f8aa8';
        ctx.fillText('Awaiting live solver frames or Board Lab telemetry — press Run or probe a net', 14, H / 2);
      } else {
        const scratch = scratchRef.current;
        ctx.lineCap = 'round';
        ctx.lineJoin = 'round';
        for (let c = 0; c < TELEMETRY_CHANNEL_COUNT; c++) {
          const n = readChannelInto(history, c, scratch, Math.min(history.ringLen, visibleSamples));
          if (n < 2) continue;
          const ch = TELEMETRY_CHANNELS[c];
          let max = 1e-6;
          for (let i = 0; i < n; i++) max = Math.max(max, Math.abs(scratch[i]));
          const trigIdx = c === 0 ? findTriggerIndex(scratch, n, triggerLevel, triggerSlope) : 0;
          const plotLen = Math.max(2, n - trigIdx);
          ctx.strokeStyle = ch.color;
          ctx.lineWidth = 1.8;
          ctx.beginPath();
          for (let i = 0; i < plotLen; i++) {
            const x = (i / (plotLen - 1)) * W;
            const y = valueToScopeY(
              scratch[trigIdx + i],
              H,
              ch.unit === 'V' ? voltsPerDiv : 0,
              Math.max(max * 1.15, 1e-6),
              padY,
            );
            if (i === 0) ctx.moveTo(x, y);
            else ctx.lineTo(x, y);
          }
          ctx.stroke();
          if (c === 0) {
            primarySeries = new Float64Array(scratch.subarray(trigIdx, trigIdx + plotLen));
            primaryCount = plotLen;
          }
        }
      }

      // Draw T1 / T2 Measurement Cursors
      if (cursorsOn) {
        const drawCursor = (frac: number, color: string, tag: string) => {
          const cx = Math.max(1, Math.min(W - 1, frac * W));
          ctx.save();
          ctx.strokeStyle = color;
          ctx.lineWidth = 1.2;
          ctx.setLineDash([4, 3]);
          ctx.beginPath();
          ctx.moveTo(cx, 0);
          ctx.lineTo(cx, H);
          ctx.stroke();
          ctx.setLineDash([]);
          ctx.fillStyle = color;
          ctx.font = 'bold 10px monospace';
          ctx.fillText(tag, Math.min(W - 18, cx + 3), 11);
          ctx.restore();
        };
        drawCursor(cursorA, '#38bdf8', 'T1');
        drawCursor(cursorB, '#f59e0b', 'T2');
      }

      // Scale HUD corners
      ctx.fillStyle = '#94a3b8';
      ctx.font = '10px monospace';
      ctx.fillText(
        `${voltsPerDiv > 0 ? `${voltsPerDiv} V/div` : 'AUTO V/div'} · ${timePerDivMs} ms/div · ${held ? 'HOLD' : 'RUN'}`,
        8,
        H - 4,
      );

      if (primarySeries && primaryCount > 0) {
        setMetrics(computeCursorMetrics(primarySeries, primaryCount, 120, cursorA, cursorB));
      }
    }, 120);

    return () => clearInterval(timer);
  }, [history, effectiveBoardMode, voltsPerDiv, timePerDivMs, triggerSlope, triggerLevel, held, cursorsOn, cursorA, cursorB]);

  const handleCanvasClick = (e: React.MouseEvent<HTMLCanvasElement>) => {
    if (!cursorsOn || !canvasRef.current) return;
    const rect = canvasRef.current.getBoundingClientRect();
    const frac = Math.max(0, Math.min(1, (e.clientX - rect.left) / Math.max(1, rect.width)));
    if (Math.abs(frac - cursorA) <= Math.abs(frac - cursorB)) setCursorA(frac);
    else setCursorB(frac);
  };

  return (
    <div data-testid="bench-oscilloscope">
      {/* Bench Oscilloscope Control Strip */}
      <div
        style={{
          display: 'flex',
          flexWrap: 'wrap',
          alignItems: 'center',
          gap: 6,
          marginBottom: 6,
          fontSize: 11,
          fontFamily: 'monospace',
          color: '#cbd5e1',
        }}
      >
        <select
          aria-label="Oscilloscope source"
          value={sourceMode}
          onChange={(e) => setSourceMode(e.target.value as 'auto' | 'solver' | 'board')}
          style={ctrlStyle}
        >
          <option value="auto">Src: Auto ({effectiveBoardMode ? 'Board' : 'Solver'})</option>
          <option value="board">Src: Board Live</option>
          <option value="solver">Src: Solver-Frame</option>
        </select>

        <select
          aria-label="Volts per division"
          value={voltsPerDiv}
          onChange={(e) => setVoltsPerDiv(Number(e.target.value))}
          style={ctrlStyle}
        >
          {SCOPE_VOLTS_PER_DIV.map((v) => (
            <option key={v} value={v}>
              {v === 0 ? 'V/div: Auto' : `${v} V/div`}
            </option>
          ))}
        </select>

        <select
          aria-label="Time per division"
          value={timePerDivMs}
          onChange={(e) => setTimePerDivMs(Number(e.target.value))}
          style={ctrlStyle}
        >
          {SCOPE_TIME_PER_DIV_MS.map((ms) => (
            <option key={ms} value={ms}>
              {ms} ms/div
            </option>
          ))}
        </select>

        <select
          aria-label="Trigger slope"
          value={triggerSlope}
          onChange={(e) => setTriggerSlope(e.target.value as 'auto' | 'rising' | 'falling')}
          style={ctrlStyle}
        >
          <option value="auto">Trig: Auto</option>
          <option value="rising">Trig: Rise ↑</option>
          <option value="falling">Trig: Fall ↓</option>
        </select>

        {triggerSlope !== 'auto' && (
          <input
            type="number"
            step="0.2"
            value={triggerLevel}
            onChange={(e) => setTriggerLevel(Number(e.target.value))}
            style={{ ...ctrlStyle, width: 54 }}
            title="Trigger level (V)"
          />
        )}

        <button
          data-testid="scope-cursors-toggle"
          onClick={() => setCursorsOn((v) => !v)}
          style={{
            ...ctrlBtn,
            background: cursorsOn ? 'rgba(56,189,248,0.22)' : '#141a24',
            borderColor: cursorsOn ? '#38bdf8' : '#334155',
          }}
        >
          Cursors
        </button>

        <button
          data-testid="scope-hold-toggle"
          onClick={() => setHeld((v) => !v)}
          style={{
            ...ctrlBtn,
            background: held ? 'rgba(245,158,11,0.25)' : 'rgba(34,197,94,0.18)',
            borderColor: held ? '#f59e0b' : '#22c55e',
            color: held ? '#fcd34d' : '#86efac',
          }}
        >
          {held ? '⏸ HOLD' : '● LIVE'}
        </button>

        {cursorsOn && metrics && (
          <span
            data-testid="scope-cursor-readout"
            style={{ marginLeft: 'auto', color: '#93c5fd', fontSize: 10.5 }}
          >
            Δt={metrics.dtMs.toFixed(0)}ms
            {metrics.freqHz ? ` (${metrics.freqHz.toFixed(1)}Hz)` : ''} · ΔV={metrics.dv.toFixed(2)}V · Vpp={metrics.vPP.toFixed(2)}V
          </span>
        )}
      </div>

      <canvas
        ref={canvasRef}
        data-testid="wp16-scope-canvas"
        width={760}
        height={124}
        onClick={handleCanvasClick}
        title="Click canvas to reposition nearest measurement cursor (T1 / T2)"
        style={{ width: '100%', borderRadius: 6, border: '1px solid #334155', cursor: cursorsOn ? 'crosshair' : 'default' }}
      />

      {/* Live Board Channels Readout (when active) */}
      {effectiveBoardMode && liveSnap && (
        <div style={{ display: 'flex', flexWrap: 'wrap', gap: '4px 16px', marginTop: 5, fontSize: 11, fontFamily: 'monospace' }}>
          <span style={{ color: '#38bdf8' }}>CH1 VDD: {liveSnap.vddV.toFixed(2)} V</span>
          <span style={{ color: '#4ade80' }}>
            CH2 {liveSnap.probeNet ?? 'PROBE'}: {(liveSnap.probeV ?? liveSnap.vddV).toFixed(3)} V
          </span>
          <span style={{ color: '#fbbf24' }}>CH3 I_rail: {liveSnap.iRailMa.toFixed(2)} mA</span>
          <span style={{ color: '#f87171' }}>T_est: {liveSnap.tempC.toFixed(1)} °C</span>
        </div>
      )}

      {/* Canonical WP-1.6 Solver-Frame Channel Readouts */}
      <div
        data-testid="wp16-scope-channels"
        style={{ display: 'flex', flexWrap: 'wrap', gap: '4px 18px', marginTop: 5, fontSize: 11, fontFamily: 'monospace' }}
      >
        {TELEMETRY_CHANNELS.map((ch, c) => (
          <span key={ch.id} data-testid={`wp16-channel-${ch.id}`} style={{ color: ch.color }}>
            {ch.label}{' '}
            {history.samples === 0 ? '—' : `${formatValue(history.lastValues[c])} ${ch.unit}`}
            <span style={{ color: '#54677d' }}> · solver-frame</span>
          </span>
        ))}
      </div>
    </div>
  );
}

const ctrlStyle: React.CSSProperties = {
  background: '#111824',
  color: '#e2e8f0',
  border: '1px solid #334155',
  borderRadius: 4,
  padding: '2px 6px',
  fontSize: 10.5,
  fontFamily: 'monospace',
};

const ctrlBtn: React.CSSProperties = {
  color: '#e2e8f0',
  border: '1px solid #334155',
  borderRadius: 4,
  padding: '2px 8px',
  fontSize: 10.5,
  fontFamily: 'monospace',
  cursor: 'pointer',
};

function formatValue(v: number): string {
  const a = Math.abs(v);
  if (a >= 100) return v.toFixed(0);
  if (a >= 1) return v.toFixed(2);
  if (a >= 0.01) return v.toFixed(3);
  return v.toExponential(1);
}