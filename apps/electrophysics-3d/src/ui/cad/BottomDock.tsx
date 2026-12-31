import React, { useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { store } from '../../state/store.js';
import { physicsClient, type ForensicReport, type PhysicsSnapshot, type ProposedFix } from '../../physics/physicsClient.js';
import { worldRef } from '../../worldRef.js';
import { BlochPanel } from './BlochPanel.js';
import { BundleExporter } from './BundleExporter.js';
import { CoInventorStudio } from './CoInventorStudio.js';
import { flashToast } from '../../state/store.js';
import { SolverScope } from './SolverScope.js';
import { LogicAnalyzer } from './LogicAnalyzer.js';
import { BuildConfidencePanel } from './BuildConfidencePanel.js';
import { V6MultiPhysicsStudio } from './V6MultiPhysicsStudio.js';
import { AdmissionBanner } from './AdmissionBanner.js';
import { createTelemetryHistory, sampleFrameStore, TELEMETRY_SAMPLE_MS } from './telemetryScope.mjs';

const getStore = () => store.get();
const subscribeStore = (fn: () => void) => store.subscribe(fn);

function Scope({ replay, scrub }: { replay: Array<Record<string, number>>; scrub: number | null }): React.ReactElement {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || replay.length < 2) return;
    const ctx = canvas.getContext('2d')!;
    const W = canvas.width;
    const H = canvas.height;
    ctx.fillStyle = '#0a0f16';
    ctx.fillRect(0, 0, W, H);
    const t0 = replay[0].t;
    const t1 = replay[replay.length - 1].t || 1e-6;
    const series: Array<{ key: string; color: string; label: string; scale: number }> = [
      { key: 'vgsMax', color: '#f0a94f', label: 'Vgs (V)', scale: 1 },
      { key: 'vdd', color: '#62d0ff', label: 'VDD (V)', scale: 1 },
      { key: 'iMax', color: '#ffd98a', label: 'I ×100 mA', scale: 100 },
      { key: 'tempMaxC', color: '#e05a40', label: 'T (°C)', scale: 1 / 40 },
    ];
    const all = series.flatMap((s) => replay.map((r) => (r[s.key] ?? 0) * s.scale));
    const max = Math.max(1e-6, ...all);
    ctx.strokeStyle = '#1c2836';
    for (let g = 1; g < 4; g++) {
      ctx.beginPath();
      ctx.moveTo(0, (H * g) / 4);
      ctx.lineTo(W, (H * g) / 4);
      ctx.stroke();
    }
    for (const s of series) {
      ctx.strokeStyle = s.color;
      ctx.lineWidth = 2;
      ctx.beginPath();
      replay.forEach((r, i) => {
        const x = ((r.t - t0) / (t1 - t0)) * W;
        const y = H - 8 - ((r[s.key] ?? 0) * s.scale / max) * (H - 34);
        if (i === 0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      });
      ctx.stroke();
    }
    if (scrub !== null && replay[scrub]) {
      const x = ((replay[scrub].t - t0) / (t1 - t0)) * W;
      ctx.strokeStyle = '#eceff4';
      ctx.setLineDash([4, 4]);
      ctx.beginPath();
      ctx.moveTo(x, 0);
      ctx.lineTo(x, H);
      ctx.stroke();
      ctx.setLineDash([]);
    }
    ctx.font = '11px monospace';
    series.forEach((s, i) => {
      ctx.fillStyle = s.color;
      ctx.fillText(s.label, 8 + i * 110, 14);
    });
  }, [replay, scrub]);
  return <canvas ref={canvasRef} width={720} height={170} style={{ width: '100%', borderRadius: 6, border: '1px solid #3a4250' }} />;
}

function download(name: string, content: string, mime: string): void {
  const blob = new Blob([content], { type: mime });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = name;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 2000);
}

export type DockTab = 'scope' | 'autopsy' | 'ai' | 'bloch';

/** Multi-channel live probe waveform chart fed by the 3D probe pins (P tool). */
function ProbeScope(): React.ReactElement {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const state = useSyncExternalStore(subscribeStore, getStore);
  const probes = state.probes;
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext('2d')!;
    const timer = setInterval(() => {
      const samples = (window as unknown as { __probeSamples?: Map<number, Array<{ t: number; value: number }>> }).__probeSamples;
      const W = canvas.width;
      const H = canvas.height;
      ctx.fillStyle = '#0a0f16';
      ctx.fillRect(0, 0, W, H);
      ctx.strokeStyle = '#1c2836';
      for (let g = 1; g < 4; g++) {
        ctx.beginPath();
        ctx.moveTo(0, (H * g) / 4);
        ctx.lineTo(W, (H * g) / 4);
        ctx.stroke();
      }
      let maxV = 1e-6;
      for (const p of probes) {
        for (const s of samples?.get(p.id) ?? []) maxV = Math.max(maxV, Math.abs(s.value));
      }
      for (const p of probes) {
        const arr = samples?.get(p.id) ?? [];
        if (arr.length < 2) continue;
        ctx.strokeStyle = p.color;
        ctx.lineWidth = 2;
        ctx.beginPath();
        arr.forEach((s, i) => {
          const x = (i / (arr.length - 1)) * W;
          const y = H / 2 - (s.value / maxV) * (H / 2 - 14);
          if (i === 0) ctx.moveTo(x, y);
          else ctx.lineTo(x, y);
        });
        ctx.stroke();
      }
      ctx.font = '11px monospace';
      probes.forEach((p, i) => {
        ctx.fillStyle = p.color;
        ctx.fillText(`ch${i + 1} ${p.targetId}`, 8 + i * 140, 14);
      });
    }, 120);
    return () => clearInterval(timer);
  }, [probes]);
  if (probes.length === 0) {
    return <div style={{ color: '#6f8aa8', fontSize: 11.5, marginTop: 12 }}>No probes pinned. Use the <b>P</b> tool and click a placed component in Silicon CAD.</div>;
  }
  return <canvas ref={canvasRef} width={720} height={170} style={{ width: '100%', borderRadius: 6, border: '1px solid #3a4250' }} />;
}

/**
 * Collapsible bottom instrument dock (starts collapsed; ≤32 % height on
 * auto-open). Houses the oscilloscope (solver-frame channels + probe pins),
 * forensic autopsy, AI convergence, Bloch instruments and the WP-1.6 Logic
 * Analyzer. The 3D viewport is NEVER squeezed by side panels.
 *
 * WP-1.6: the dock owns the admission-refusal strip (AdmissionBanner) and
 * the Logic Analyzer tab via local tab state (the store's `dockTab` union
 * is untouched); store tabs clear the local selection.
 */
export function BottomDock(): React.ReactElement | null {
  const state = useSyncExternalStore(subscribeStore, getStore);
  const forensic = state.forensic;
  const open = state.dockOpen;
  const [wp16Tab, setWp16Tab] = useState<'logic' | 'confidence' | 'v6studio' | null>(null);
  useEffect(() => {
    const onOpenLa = () => {
      setWp16Tab('logic');
      store.set({ dockOpen: true });
    };
    const onOpenV6 = () => {
      setWp16Tab('v6studio');
      store.set({ dockOpen: true });
    };
    const onOpenConf = () => {
      setWp16Tab('confidence');
      store.set({ dockOpen: true });
    };
    const onOpenScope = () => {
      setWp16Tab(null);
      store.set({ dockOpen: true, dockTab: 'scope' });
    };
    window.addEventListener('ep:open-logic-analyzer', onOpenLa);
    window.addEventListener('ep:open-v6-studio', onOpenV6);
    window.addEventListener('ep:open-confidence-dock', onOpenConf);
    window.addEventListener('ep:open-oscilloscope', onOpenScope);
    return () => {
      window.removeEventListener('ep:open-logic-analyzer', onOpenLa);
      window.removeEventListener('ep:open-v6-studio', onOpenV6);
      window.removeEventListener('ep:open-confidence-dock', onOpenConf);
      window.removeEventListener('ep:open-oscilloscope', onOpenScope);
    };
  }, []);
  // WP-1.6 telemetry history: allocated exactly once per dock mount; the
  // sampler writes the ring on the solver-frame cadence (zero-alloc).
  const [telemetry] = useState(() => createTelemetryHistory());
  useEffect(() => {
    if (!open) return; // dock collapsed → no sampling (honest gap, not fabricated data)
    const timer = setInterval(() => sampleFrameStore(telemetry), TELEMETRY_SAMPLE_MS);
    return () => clearInterval(timer);
  }, [open, telemetry]);
  if (!open) return null;
  const report = forensic?.report as ForensicReport | undefined;
  const replay = (forensic?.replay ?? []) as Array<PhysicsSnapshot>;
  const fix = forensic?.fix as ProposedFix | null;
  const scrub = state.replayIndex;
  const tab = state.dockTab;

  const selectStoreTab = (id: DockTab) => {
    setWp16Tab(null);
    store.set({ dockTab: id });
  };

  return (
    <div
      data-testid="cad-bottom-dock"
      style={{
        position: 'absolute',
        bottom: 0,
        left: 0,
        width: '100%',
        height: '32%',
        minHeight: 224,
        background: '#191a1f',
        borderTop: '1px solid rgba(255,255,255,0.1)',
        zIndex: 110,
        boxSizing: 'border-box',
        display: 'flex',
        flexDirection: 'column',
        overflow: 'hidden',
        boxShadow: '0 -10px 28px rgba(0,0,0,0.45)',
      }}
    >
      <div
        className="cad-splitter-h"
        title="Drag to resize bottom drawer (double-click to reset)"
        onPointerDown={(e) => {
          e.preventDefault();
          const dockEl = e.currentTarget.parentElement as HTMLDivElement | null;
          if (!dockEl) return;
          const startY = e.clientY;
          const startH = dockEl.getBoundingClientRect().height;
          const onMove = (ev: PointerEvent) => {
            const maxH = Math.max(260, Math.floor(window.innerHeight * 0.72));
            const nextH = Math.max(180, Math.min(maxH, startH + (startY - ev.clientY)));
            dockEl.style.height = `${nextH}px`;
          };
          const onUp = () => {
            window.removeEventListener('pointermove', onMove);
            window.removeEventListener('pointerup', onUp);
          };
          window.addEventListener('pointermove', onMove);
          window.addEventListener('pointerup', onUp);
        }}
        onDoubleClick={(e) => {
          const dockEl = e.currentTarget.parentElement as HTMLDivElement | null;
          if (dockEl) dockEl.style.height = '32%';
        }}
      />
      <div
        data-testid="bottom-dock-header"
        style={{
          flexShrink: 0,
          display: 'flex',
          justifyContent: 'space-between',
          alignItems: 'center',
          gap: 8,
          padding: '5px 12px',
          background: '#141518',
          borderBottom: '1px solid rgba(255,255,255,0.08)',
        }}
      >
        <div style={{ display: 'flex', gap: 6 }}>
          {([['scope', 'Oscilloscope'], ['autopsy', report ? `Forensic Autopsy — ${report.failure.type}` : 'Forensic Autopsy'], ['ai', 'AI Co-Inventor'], ['bloch', 'Bloch Instruments']] as Array<[DockTab, string]>).map(([id, label]) => (
            <button
              key={id}
              data-testid={`dock-tab-${id}`}
              onClick={() => selectStoreTab(id)}
              style={{
                background: wp16Tab === null && tab === id ? 'rgba(56, 189, 248, 0.14)' : 'var(--ep-bg-elevated)',
                color: wp16Tab === null && tab === id ? '#e0f2fe' : 'var(--ep-text-secondary)',
                border: wp16Tab === null && tab === id ? '1px solid rgba(56, 189, 248, 0.55)' : '1px solid var(--ep-border-hairline)',
                borderRadius: 4,
                padding: '3px 12px',
                cursor: 'pointer',
                fontSize: 11.5,
                fontWeight: wp16Tab === null && tab === id ? 600 : 400,
              }}
            >
              {label}
            </button>
          ))}
          <button
            data-testid="wp16-logic-tab"
            onClick={() => setWp16Tab('logic')}
            style={{
              background: wp16Tab === 'logic' ? 'rgba(56, 189, 248, 0.14)' : 'var(--ep-bg-elevated)',
              color: wp16Tab === 'logic' ? '#e0f2fe' : 'var(--ep-text-secondary)',
              border: wp16Tab === 'logic' ? '1px solid rgba(56, 189, 248, 0.55)' : '1px solid var(--ep-border-hairline)',
              borderRadius: 4,
              padding: '3px 12px',
              cursor: 'pointer',
              fontSize: 11.5,
              fontWeight: wp16Tab === 'logic' ? 600 : 400,
            }}
          >
            Logic Analyzer
          </button>
          <button
            data-testid="wp94-confidence-tab"
            onClick={() => setWp16Tab('confidence')}
            style={{
              background: wp16Tab === 'confidence' ? 'rgba(56, 189, 248, 0.14)' : 'var(--ep-bg-elevated)',
              color: wp16Tab === 'confidence' ? '#e0f2fe' : 'var(--ep-text-secondary)',
              border: wp16Tab === 'confidence' ? '1px solid rgba(56, 189, 248, 0.55)' : '1px solid var(--ep-border-hairline)',
              borderRadius: 4,
              padding: '3px 12px',
              cursor: 'pointer',
              fontSize: 11.5,
              fontWeight: wp16Tab === 'confidence' ? 600 : 400,
            }}
          >
            Build Confidence
          </button>
          <button
            data-testid="v6-studio-tab"
            onClick={() => setWp16Tab('v6studio')}
            style={{
              background: wp16Tab === 'v6studio' ? 'rgba(56, 189, 248, 0.14)' : 'var(--ep-bg-elevated)',
              color: wp16Tab === 'v6studio' ? '#e0f2fe' : 'var(--ep-text-secondary)',
              border: wp16Tab === 'v6studio' ? '1px solid rgba(56, 189, 248, 0.55)' : '1px solid var(--ep-border-hairline)',
              borderRadius: 4,
              padding: '4px 10px',
              fontSize: 12,
              cursor: 'pointer',
              fontWeight: wp16Tab === 'v6studio' ? 600 : 400,
            }}
          >
            v6.0 Multi-Physics
          </button>
        </div>
        <BundleExporter state={state} />
        <button
          onClick={() => store.set({ dockOpen: false })}
          title="Close dock (Esc)"
          style={{ background: 'none', border: '1px solid #3a4250', color: '#eceff4', borderRadius: 6, cursor: 'pointer', fontSize: 15, padding: '0 10px' }}
        >
          ✕
        </button>
      </div>

      {/* WP-1.6 — admission-refusal strip: every { admitted:false, reason }
          payload is surfaced here verbatim (fail-closed, never hidden). */}
      <div data-testid="bottom-dock-body" style={{ flex: '1 1 0', minHeight: 0, overflowY: 'auto', padding: '8px 14px 10px' }}>
      <AdmissionBanner />

      {wp16Tab === 'logic' && <LogicAnalyzer />}
      {wp16Tab === 'confidence' && (
        <BuildConfidencePanel onOpenCoInventor={() => selectStoreTab('ai')} />
      )}
      {wp16Tab === 'v6studio' && <V6MultiPhysicsStudio />}
      {wp16Tab === null && tab === 'autopsy' && report && (
        <div style={{ marginTop: 10 }}>
          <div style={{ color: '#c9a29a', fontSize: 11.5, lineHeight: 1.55 }}>
            <b>Triggered:</b> {report.failure.value} vs threshold {report.failure.threshold}
            {report.failure.node ? <> at <code style={{ color: '#ffd98a' }}>{report.failure.node}</code></> : null}
            {' · '}
            <b>Physics:</b> {report.failure.governingEquation}
            <br />
            <b>Finding:</b> {report.failure.note}
          </div>
          <div style={{ marginTop: 8 }}>
            <Scope replay={replay as unknown as Array<Record<string, number>>} scrub={scrub} />
            <input
              type="range"
              min={0}
              max={replay.length - 1}
              step={1}
              value={scrub ?? replay.length - 1}
              onChange={(e) => {
                const idx = parseInt(e.target.value);
                store.set({ replayIndex: idx });
                worldRef.current?.applyReplaySample(replay[idx]);
              }}
              style={{ width: '100%', accentColor: '#f0a94f', marginTop: 6 }}
            />
            <div style={{ display: 'flex', gap: 8, marginTop: 4 }}>
              <button style={btn} onClick={() => {
                store.set({ replayIndex: null });
                if (physicsClient.latest) worldRef.current?.applyPhysicsSnapshot(physicsClient.latest);
              }}>
                Back to live
              </button>
              <button style={btn} onClick={() => {
                download(`forensic-${report.failure.type}-${Date.now()}.json`, JSON.stringify(report, null, 2), 'application/json');
                flashToast('JSON forensic report exported');
              }}>Export JSON</button>
              <button style={btn} onClick={async () => {
                const { reportToMarkdown } = await import('@physics/forensics.mjs');
                download(`forensic-${report.failure.type}-${Date.now()}.md`, reportToMarkdown(report), 'text/markdown');
                flashToast('Markdown forensic report exported');
              }}>Export Markdown</button>
              {fix && (
                <button style={{ ...btn, background: '#2e7d4f', color: '#fff', borderColor: '#3a9d64' }} onClick={() => {
                  physicsClient.applyFix(fix.patch);
                  if (fix.patch.vddMaxV !== undefined) store.set({ vddSlider: Math.min(store.get().vddSlider, fix.patch.vddMaxV as number) });
                  store.set({ forensic: null, replayIndex: null });
                  physicsClient.setParams({ vdd: Math.min(store.get().vddSlider, (fix.patch.vddMaxV as number) ?? store.get().vddSlider) });
                  flashToast(`Fix applied: ${fix.title} — re-running clean`);
                }}>
                  AI Fix &amp; Re-Test
                </button>
              )}
            </div>
          </div>
        </div>
      )}
      {wp16Tab === null && tab === 'autopsy' && !report && (
        <div style={{ color: '#6f8aa8', fontSize: 11.5, marginTop: 12 }}>
          No forensic capture recorded. Drive a real failure (Vgs &gt; 1.95 V, trace fusing, cryo quench) to open the autopsy.
        </div>
      )}
      {wp16Tab === null && tab === 'scope' && (
        <div>
          {/* WP-1.6 — solver-frame-driven channels (strict typed-array source). */}
          <SolverScope history={telemetry} />
          <div style={{ color: '#54677d', fontSize: 11, margin: '4px 0 2px' }}>probe-pin channels (P tool):</div>
          <ProbeScope />
        </div>
      )}
      {wp16Tab === null && tab === 'ai' && <CoInventorStudio />}
      {wp16Tab === null && tab === 'bloch' && <BlochPanel />}
      </div>
    </div>
  );
}

const btn: React.CSSProperties = {
  background: 'transparent',
  color: '#c9a29a',
  border: '1px solid #4a3028',
  borderRadius: 8,
  padding: '5px 12px',
  cursor: 'pointer',
  fontSize: 12,
};
