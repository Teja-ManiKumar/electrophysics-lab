import React, { useRef, useState } from 'react';
import { kernelClient } from '../../desktop/kernelClient.js';
import type {
  MonteCarloHistogramBin,
  MonteCarloMetricSummary,
  MonteCarloSweepData,
} from '../../desktop/contracts.js';

type DeviceFamilyKey = 'sky130a' | 'freepdk45' | 'asap7';
type CornerModeKey = 'ALL' | 'TT' | 'SS' | 'FF';
type RippleKey = 'pct_5' | 'pct_10';

interface AggregatedSweep {
  pdk: string;
  backend: string;
  badge: string;
  seed: number;
  totalTrials: number;
  completedTrials: number;
  cancelled: boolean;
  workersUsed: number;
  passed: number;
  failed: number;
  survivalRate: number;
  failures: {
    soaOverstress: number;
    delayViolation: number;
    powerViolation: number;
    envelopeViolation: number;
  };
  delayPs: MonteCarloMetricSummary;
  powerUw: MonteCarloMetricSummary;
  histogram: MonteCarloHistogramBin[];
  citation: string;
  fingerprint: string;
}

function summarize(values: number[]): MonteCarloMetricSummary {
  if (values.length === 0) {
    return { min: 0, p05: 0, p50: 0, p95: 0, max: 0, mean: 0, stdDev: 0 };
  }
  const sorted = [...values].sort((a, b) => a - b);
  const n = sorted.length;
  const q = (p: number) => {
    const pos = Math.max(0, Math.min(n - 1, p * (n - 1)));
    const lo = Math.floor(pos);
    const hi = Math.ceil(pos);
    const frac = pos - lo;
    return sorted[lo] * (1 - frac) + sorted[hi] * frac;
  };
  let sum = 0;
  for (const v of sorted) sum += v;
  const mean = sum / n;
  let vsum = 0;
  for (const v of sorted) {
    const d = v - mean;
    vsum += d * d;
  }
  return {
    min: sorted[0],
    p05: q(0.05),
    p50: q(0.5),
    p95: q(0.95),
    max: sorted[n - 1],
    mean,
    stdDev: Math.sqrt(vsum / n),
  };
}

function makeHistogram(delays: number[], flags: boolean[], bins = 10): MonteCarloHistogramBin[] {
  if (delays.length === 0) return [];
  let lo = Infinity;
  let hi = -Infinity;
  for (const d of delays) {
    if (d < lo) lo = d;
    if (d > hi) hi = d;
  }
  const span = Math.max(hi - lo, 1e-6);
  const step = span / bins;
  const out: MonteCarloHistogramBin[] = Array.from({ length: bins }, (_, i) => ({
    lo: lo + i * step,
    hi: lo + (i + 1) * step,
    passCount: 0,
    failCount: 0,
  }));
  for (let i = 0; i < delays.length; i++) {
    const idx = Math.min(bins - 1, Math.max(0, Math.floor((delays[i] - lo) / step)));
    if (flags[i]) out[idx].passCount += 1;
    else out[idx].failCount += 1;
  }
  return out;
}

async function sha256Text(text: string): Promise<string> {
  if (globalThis.crypto?.subtle) {
    const buf = await globalThis.crypto.subtle.digest('SHA-256', new TextEncoder().encode(text));
    return Array.from(new Uint8Array(buf))
      .map((b) => b.toString(16).padStart(2, '0'))
      .join('');
  }
  return text.slice(0, 64);
}

interface Props {
  btnStyle: (active: boolean, accent?: string) => React.CSSProperties;
}

export function MonteCarloPanel({ btnStyle }: Props) {
  const [deviceFamily, setDeviceFamily] = useState<DeviceFamilyKey>('sky130a');
  const [cornerMode, setCornerMode] = useState<CornerModeKey>('ALL');
  const [ripple, setRipple] = useState<RippleKey>('pct_5');
  const [trialsInput, setTrialsInput] = useState<string>('1000');
  const [seedInput, setSeedInput] = useState<string>('2026');
  const [running, setRunning] = useState<boolean>(false);
  const [progress, setProgress] = useState<{ done: number; total: number }>({ done: 0, total: 0 });
  const [summary, setSummary] = useState<AggregatedSweep | null>(null);
  const [refusal, setRefusal] = useState<string | null>(null);
  const cancelRef = useRef<boolean>(false);
  const runSeqRef = useRef<number>(0);

  const handleCancel = () => {
    cancelRef.current = true;
  };

  const handleRun = async () => {
    const runId = ++runSeqRef.current;
    cancelRef.current = false;
    const trials = Number.parseInt(trialsInput.trim(), 10);
    const seed = Number.parseInt(seedInput.trim(), 10);
    const validTrials = Number.isFinite(trials) ? trials : 0;
    const validSeed = Number.isFinite(seed) && seed >= 0 ? seed : 0;
    const nominalVddV = deviceFamily === 'sky130a' ? 1.8 : deviceFamily === 'freepdk45' ? 1.0 : 0.7;
    const maxDelayPs = deviceFamily === 'sky130a' ? 95.0 : 60.0;

    setRunning(true);
    setRefusal(null);
    setProgress({ done: 0, total: Math.max(0, validTrials) });

    try {
      await kernelClient.init();
      const chunkSize = 200;
      const totalChunks = Math.max(1, Math.ceil(Math.max(1, validTrials) / chunkSize));
      const allDelays: number[] = [];
      const allPowers: number[] = [];
      const allFlags: boolean[] = [];
      const chunkDigests: string[] = [];

      let passed = 0;
      let failed = 0;
      let completed = 0;
      let workersUsed = 1;
      let pdk = deviceFamily.toUpperCase();
      let backend = 'wasm';
      let badge = 'SIMULATED_PHYSICS_MODEL';
      let citation = '';
      const failures = {
        soaOverstress: 0,
        delayViolation: 0,
        powerViolation: 0,
        envelopeViolation: 0,
      };

      let wasCancelled = false;
      for (let c = 0; c < totalChunks; c++) {
        if (cancelRef.current || runSeqRef.current !== runId) {
          wasCancelled = true;
          break;
        }
        const startTrial = c * chunkSize;
        const resp = await kernelClient.dispatch('silicon', {
          kind: 'monteCarloSweep',
          deviceFamily,
          trials: validTrials,
          seed: validSeed,
          cornerMode,
          nominalTempC: 30.0,
          tempSigmaC: 15.0,
          nominalVddV,
          supplyRipple: ripple,
          resistorTol: 'pct_5',
          capacitorTol: 'pct_5',
          includeMismatch: true,
          maxDelayPs,
          startTrial,
          chunkSize,
          includeSamples: true,
        });
        if (!resp.admitted || !resp.data) {
          setSummary(null);
          setRefusal(resp.reason ?? 'Monte Carlo sweep refused by ep-core admission');
          setRunning(false);
          return;
        }
        const d = resp.data as unknown as MonteCarloSweepData;
        backend = resp.backend;
        badge = resp.provenance?.badge ?? 'SIMULATED_PHYSICS_MODEL';
        pdk = d.pdk;
        citation = d.citation;
        workersUsed = Math.max(workersUsed, d.workersUsed);
        passed += d.passed;
        failed += d.failed;
        completed += d.completedTrials;
        failures.soaOverstress += d.failures.soaOverstress;
        failures.delayViolation += d.failures.delayViolation;
        failures.powerViolation += d.failures.powerViolation;
        failures.envelopeViolation += d.failures.envelopeViolation;
        chunkDigests.push(d.digestSha256);
        if (Array.isArray(d.delaySamples)) allDelays.push(...d.delaySamples);
        if (Array.isArray(d.powerSamples)) allPowers.push(...d.powerSamples);
        if (Array.isArray(d.passFlags)) allFlags.push(...d.passFlags);

        setProgress({ done: completed, total: d.totalTrials });
        const fp = await sha256Text(chunkDigests.join(':'));
        setSummary({
          pdk,
          backend,
          badge,
          seed: d.seed,
          totalTrials: d.totalTrials,
          completedTrials: completed,
          cancelled: false,
          workersUsed,
          passed,
          failed,
          survivalRate: completed > 0 ? passed / completed : 0,
          failures: { ...failures },
          delayPs: summarize(allDelays),
          powerUw: summarize(allPowers),
          histogram: makeHistogram(allDelays, allFlags, 10),
          citation,
          fingerprint: fp,
        });

        // Yield one frame slice so 60 FPS WebGL loop and Cancel clicks stay responsive.
        await new Promise((resolve) => setTimeout(resolve, 16));
      }

      if (wasCancelled && runSeqRef.current === runId) {
        setSummary((prev) => (prev ? { ...prev, cancelled: true } : prev));
      }
    } catch (err) {
      setRefusal(err instanceof Error ? err.message : String(err));
    } finally {
      if (runSeqRef.current === runId) {
        setRunning(false);
      }
    }
  };

  const pct = progress.total > 0 ? Math.min(100, Math.round((progress.done / progress.total) * 100)) : 0;
  const maxBin =
    summary?.histogram.reduce((m, b) => Math.max(m, b.passCount + b.failCount), 1) ?? 1;

  return (
    <div data-testid="wp92-monte-carlo-panel">
      <div style={{ display: 'flex', gap: 6, marginBottom: 6 }}>
        <div style={{ flex: 1 }}>
          <div style={{ color: '#aeb9c8', fontSize: 10.5, marginBottom: 2 }}>Trials (&le;50,000)</div>
          <input
            data-testid="wp92-trials-input"
            type="number"
            value={trialsInput}
            onChange={(e) => setTrialsInput(e.target.value)}
            style={{
              width: '100%',
              boxSizing: 'border-box',
              background: '#111926',
              color: '#eceff4',
              border: '1px solid #2b3a4f',
              borderRadius: 4,
              padding: '3px 6px',
              fontSize: 11,
              fontFamily: 'monospace',
            }}
          />
        </div>
        <div style={{ flex: 1 }}>
          <div style={{ color: '#aeb9c8', fontSize: 10.5, marginBottom: 2 }}>Seed (nonzero)</div>
          <input
            data-testid="wp92-seed-input"
            type="number"
            value={seedInput}
            onChange={(e) => setSeedInput(e.target.value)}
            style={{
              width: '100%',
              boxSizing: 'border-box',
              background: '#111926',
              color: '#eceff4',
              border: '1px solid #2b3a4f',
              borderRadius: 4,
              padding: '3px 6px',
              fontSize: 11,
              fontFamily: 'monospace',
            }}
          />
        </div>
      </div>

      <div style={{ display: 'flex', gap: 6, marginBottom: 6 }}>
        <select
          data-testid="wp92-pdk-select"
          value={deviceFamily}
          onChange={(e) => setDeviceFamily(e.target.value as DeviceFamilyKey)}
          style={{
            flex: 1,
            background: '#111926',
            color: '#eceff4',
            border: '1px solid #2b3a4f',
            borderRadius: 4,
            padding: '3px 5px',
            fontSize: 11,
          }}
        >
          <option value="sky130a">SKY130A (1.8 V)</option>
          <option value="freepdk45">FreePDK45 (1.0 V)</option>
          <option value="asap7">ASAP7 (fail-closed)</option>
        </select>
        <select
          data-testid="wp92-corner-mode"
          value={cornerMode}
          onChange={(e) => setCornerMode(e.target.value as CornerModeKey)}
          style={{
            width: 82,
            background: '#111926',
            color: '#eceff4',
            border: '1px solid #2b3a4f',
            borderRadius: 4,
            padding: '3px 5px',
            fontSize: 11,
          }}
        >
          <option value="ALL">ALL</option>
          <option value="TT">TT</option>
          <option value="SS">SS</option>
          <option value="FF">FF</option>
        </select>
        <select
          data-testid="wp92-ripple-select"
          value={ripple}
          onChange={(e) => setRipple(e.target.value as RippleKey)}
          style={{
            width: 68,
            background: '#111926',
            color: '#eceff4',
            border: '1px solid #2b3a4f',
            borderRadius: 4,
            padding: '3px 5px',
            fontSize: 11,
          }}
        >
          <option value="pct_5">±5%</option>
          <option value="pct_10">±10%</option>
        </select>
      </div>

      <div style={{ display: 'flex', gap: 6, marginBottom: 8 }}>
        <button
          data-testid="wp92-run-btn"
          disabled={running}
          style={{ ...btnStyle(!running, '#38bdf8'), flex: 1, opacity: running ? 0.55 : 1 }}
          onClick={() => void handleRun()}
        >
          {running ? 'Running Sweep…' : 'Run Monte Carlo Sweep'}
        </button>
        <button
          data-testid="wp92-cancel-btn"
          disabled={!running}
          style={{ ...btnStyle(running, '#f87171'), opacity: running ? 1 : 0.4 }}
          onClick={handleCancel}
        >
          Cancel
        </button>
      </div>

      {(running || progress.total > 0) && (
        <div style={{ marginBottom: 8 }}>
          <div
            data-testid="wp92-progress-text"
            style={{ color: '#94a3b8', fontSize: 10.5, fontFamily: 'monospace', marginBottom: 3 }}
          >
            Progress: {progress.done} / {progress.total} ({pct}%)
            {summary?.cancelled ? ' · CANCELLED' : ''}
          </div>
          <div
            data-testid="wp92-progress-bar"
            style={{ height: 6, background: '#162030', borderRadius: 3, overflow: 'hidden' }}
          >
            <div
              style={{
                width: `${pct}%`,
                height: '100%',
                background: summary?.cancelled ? '#f59e0b' : '#38bdf8',
                transition: 'width 60ms linear',
              }}
            />
          </div>
        </div>
      )}

      {refusal && (
        <div
          data-testid="wp92-refusal"
          style={{
            background: 'rgba(239,68,68,0.16)',
            border: '1px solid rgba(239,68,68,0.55)',
            color: '#fca5a5',
            borderRadius: 5,
            padding: '6px 8px',
            fontSize: 11,
            fontFamily: 'monospace',
            lineHeight: 1.4,
          }}
        >
          {refusal}
        </div>
      )}

      {summary && (
        <div
          data-testid="wp92-results"
          style={{
            background: 'rgba(15,23,36,0.72)',
            border: '1px solid #243247',
            borderRadius: 5,
            padding: '7px 8px',
            color: '#eceff4',
            fontSize: 11,
            fontFamily: 'monospace',
            lineHeight: 1.6,
          }}
        >
          <div data-testid="wp92-status">
            {summary.pdk} · ep-kernel/{summary.backend} ·{' '}
            <b>{summary.cancelled ? 'CANCELLED' : running ? 'STREAMING' : 'COMPLETE'}</b>
          </div>
          <div data-testid="wp92-survival">
            Survival: <b>{(summary.survivalRate * 100).toFixed(1)}%</b> ({summary.passed} pass /{' '}
            {summary.failed} fail)
          </div>
          <div data-testid="wp92-delay-spread">
            Delay p05/p50/p95: {summary.delayPs.p05.toFixed(1)} / {summary.delayPs.p50.toFixed(1)} /{' '}
            {summary.delayPs.p95.toFixed(1)} ps
          </div>
          <div data-testid="wp92-power-spread">
            Power p05/p50/p95: {summary.powerUw.p05.toFixed(1)} / {summary.powerUw.p50.toFixed(1)} /{' '}
            {summary.powerUw.p95.toFixed(1)} µW
          </div>
          <div style={{ color: '#cbd5e1', fontSize: 10.5 }}>
            Failures: SOA {summary.failures.soaOverstress} · Delay {summary.failures.delayViolation} ·
            Power {summary.failures.powerViolation} · Env {summary.failures.envelopeViolation}
          </div>

          <svg
            data-testid="wp92-histogram"
            viewBox="0 0 240 54"
            style={{ width: '100%', height: 54, marginTop: 6, background: '#0b1220', borderRadius: 4 }}
          >
            {summary.histogram.map((bin, i) => {
              const bw = 220 / Math.max(1, summary.histogram.length);
              const x = 10 + i * bw;
              const passH = (bin.passCount / maxBin) * 42;
              const failH = (bin.failCount / maxBin) * 42;
              return (
                <g key={i}>
                  <rect
                    x={x + 1}
                    y={48 - passH}
                    width={Math.max(2, bw - 2)}
                    height={passH}
                    fill="#22c55e"
                  />
                  <rect
                    x={x + 1}
                    y={48 - passH - failH}
                    width={Math.max(2, bw - 2)}
                    height={failH}
                    fill="#ef4444"
                  />
                </g>
              );
            })}
          </svg>
          <div
            data-testid="wp92-digest"
            style={{ color: '#7dd3fc', fontSize: 9.5, marginTop: 4, wordBreak: 'break-all' }}
          >
            {summary.fingerprint}
          </div>
        </div>
      )}
    </div>
  );
}
