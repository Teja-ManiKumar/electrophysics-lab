import { SiliconTapeoutPanel } from './soc/SiliconTapeoutPanel.js';
import { PhysicsTransparencyCard } from './cad/PhysicsTransparencyCard.js';
import { V6MultiPhysicsStudio } from './cad/V6MultiPhysicsStudio.js';
import React, { useEffect, useRef, useState } from 'react';
import type { SandboxComponent } from '../state/store.js';
import { PackageViewControl } from './soc/PackageViewControl.js';
import { ChipStudio } from './soc/ChipStudio.js';
import { FreeformScratchpadPanel } from './cad/FreeformScratchpadPanel.js';
import { QuantumStudio } from './quantum/QuantumStudio.js';
import { WaferModeControl } from './silicon/WaferModeControl.js';
import { CornerVaultControl } from './silicon/CornerVaultControl.js';
import { MonteCarloPanel } from './silicon/MonteCarloPanel.js';
import { YieldBreakdownPanel } from './silicon/YieldBreakdownPanel.js';

import * as chipEngine from '@chip/index.mjs';
const { compareArchitectures, systolicMatmul, createRV32, asm } = chipEngine;
import type { LabState } from '../state/store.js';
import { Q4_PRIMITIVES, REFERENCE, TRANSMON } from '../data/reference.js';
import { physicsClient } from '../physics/physicsClient.js';
import { PROGRAMS } from '../bays/soc/liveExec.js';
import { computeTileStress, constantsFromReference, solveRepresentativeCell } from '../bays/soc/tileDrilldown.js';
import { buildForensicReport, createNetlist, evaluateThresholds, SANDBOX_COMPONENT_TYPES, solveDC } from '../../../../packages/physics-engine/src/index.mjs';
import type { PhysicsSnapshot } from '../physics/physicsClient.js';
import { quantumClient, type BreakthroughBundle } from '../physics/quantumClient.js';
import { worldRef } from '../worldRef.js';
import { flashToast, store } from '../state/store.js';

const layerVisible: Record<string, boolean> = {};
const layerOpacity: Record<string, number> = {};
const setLayerVisible = (v: Record<string, boolean>) => { Object.assign(layerVisible, v); };
const setLayerOpacity = (v: Record<string, number>) => { Object.assign(layerOpacity, v); };

/** Live convergence chart for the AI Co-Inventor (canvas 2D). */
function ConvergenceChart({ history }: { history: Array<{ k: number; error: number }> }): React.ReactElement {
  const ref = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    const canvas = ref.current;
    if (!canvas) return;
    const ctx = canvas.getContext('2d')!;
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    ctx.fillStyle = '#0a1218';
    ctx.fillRect(0, 0, canvas.width, canvas.height);
    if (history.length < 2) return;
    const maxE = Math.max(0.01, ...history.map((h) => h.error));
    ctx.strokeStyle = '#62d0ff';
    ctx.lineWidth = 2;
    ctx.beginPath();
    history.forEach((h, i) => {
      const x = (i / (history.length - 1)) * (canvas.width - 12) + 6;
      const y = canvas.height - 8 - (h.error / maxE) * (canvas.height - 18);
      if (i === 0) ctx.moveTo(x, y);
      else ctx.lineTo(x, y);
    });
    ctx.stroke();
    ctx.fillStyle = '#4e6a80';
    ctx.font = '10px monospace';
    ctx.fillText(`error ${history[history.length - 1].error.toFixed(4)}`, 8, 12);
  }, [history]);
  return <canvas ref={ref} width={280} height={90} style={{ width: '100%', borderRadius: 6, border: '1px solid #3a4250' }} />;
}

export interface BayPanelProps {
  bay: number;
  state: LabState;
  dispatch: (patch: Partial<LabState>) => void;
}

const sectionStyle: React.CSSProperties = {
  marginBottom: 8,
  padding: '10px 11px',
  background: 'var(--ep-bg-elevated)',
  borderRadius: 'var(--ep-radius-md)',
  border: '1px solid var(--ep-border-hairline)',
};
const labelStyle: React.CSSProperties = {
  color: 'var(--ep-text-secondary)',
  fontSize: 10,
  fontWeight: 600,
  marginBottom: 7,
  letterSpacing: '0.06em',
  textTransform: 'uppercase',
};
const btnStyle = (active: boolean, _color = '#38bdf8'): React.CSSProperties => ({
  background: active ? 'var(--ep-accent-soft)' : 'var(--ep-bg-panel)',
  color: active ? 'var(--ep-accent-text)' : 'var(--ep-text-primary)',
  border: active ? '1px solid var(--ep-accent-border)' : '1px solid var(--ep-border-hairline)',
  borderRadius: 'var(--ep-radius-sm)',
  padding: '4px 10px',
  cursor: 'pointer',
  fontSize: 11.5,
  fontWeight: active ? 600 : 500,
  marginRight: 6,
  marginBottom: 6,
});

/** Per-bay Inspector content. Zero clutter: only live, data-backed controls. */
function InspectorSection({
  title,
  defaultOpen = true,
  children,
}: {
  title: string;
  defaultOpen?: boolean;
  children: React.ReactNode;
}): React.ReactElement {
  return (
    <details className="cad-accordion" open={defaultOpen}>
      <summary>{title}</summary>
      <div className="cad-accordion-body">{children}</div>
    </details>
  );
}

export function InspectorPanels({ bay, state, dispatch }: BayPanelProps): React.ReactElement {
  const ph = state.physics;
  if (bay === 1) {
    const stages = ['300 K', '4 K', '100 mK', '15 mK'];
    return (
      <div>
        <PhysicsTransparencyCard
          labId="quantum"
          telemetry={{
            drivePowerMW: state.drivePowerMW,
            cryoK: ph?.cryoK,
          }}
        />
        <div style={sectionStyle}>
          <div style={labelStyle}>BAY 1 MODE</div>
          {(['fridge', 'mzi', 'tweezer'] as const).map((m) => (
            <button key={m} style={btnStyle(state.bay1Mode === m, '#4fc3f7')} onClick={() => dispatch({ bay1Mode: m })}>
              {m === 'fridge' ? 'Dilution refrigerator' : m === 'mzi' ? 'Photonic MZI chip' : 'Tweezer grid'}
            </button>
          ))}
        </div>
        <QuantumStudio />
        <FreeformScratchpadPanel workspace={state.workspace} state={state} />
        <div style={sectionStyle}>
          <div style={labelStyle}>Cryo Stages</div>
          {stages.map((s) => (
            <div key={s} style={{ color: '#eceff4', fontSize: 12.5, display: 'flex', justifyContent: 'space-between' }}>
              <span>{s}</span>
              <span className="ep-mono-num" style={{ color: 'var(--ep-text-muted)' }}>
                {s === '15 mK' ? 'Q_max 12 mW' : s === '100 mK' ? 'Q_max 100 mW' : s === '4 K' ? 'Q_max 1.5 W' : 'ambient'}
              </span>
            </div>
          ))}
          {(() => {
            const liveK = ph ? ph.cryoK : 0.015;
            const quenched = liveK > 0.05 || state.drivePowerMW > 12;
            const tempLabel = liveK >= 1.0 ? `${liveK.toFixed(2)} K` : `${(liveK * 1000).toFixed(1)} mK`;
            return (
              <div
                data-testid="cryo-mxc-readout"
                style={{ color: quenched ? 'var(--ep-warn-text)' : 'var(--ep-accent-text)', fontSize: 12.5, marginTop: 6, fontFamily: 'var(--ep-font-mono)', fontVariantNumeric: 'tabular-nums' }}
              >
                mixing chamber: {tempLabel}{quenched ? ` · QUENCH (${state.drivePowerMW} mW > 12 mW)` : ''}
              </div>
            );
          })()}
        </div>
        <div style={sectionStyle}>
          <div style={labelStyle}>MICROWAVE DRIVE LOAD (dT/dt = (Q_load − Q_cool)/C_th)</div>
          <div style={{ color: '#aeb9c8', fontSize: 11, marginBottom: 6 }}>
            Q_load = {state.drivePowerMW} mW · quench threshold 12 mW
          </div>
          <input
            type="range"
            min={1}
            max={2000}
            step={1}
            value={state.drivePowerMW}
            onChange={(e) => {
              const mw = parseInt(e.target.value);
              dispatch({ drivePowerMW: mw });
              physicsClient.setParams({ drivePowerW: mw / 1000 });
            }}
            style={{ width: '100%', accentColor: 'var(--ep-accent)' }}
          />
          <div style={{ color: '#8fa0b4', fontSize: 11, marginTop: 6, lineHeight: 1.5 }}>
            Overdrive the 15 mK stage to trigger a real thermal quench — T₁/T₂ collapse across the die. Physical
            recovery in a real fridge ≈ 4 h.
          </div>
        </div>
        <div style={sectionStyle}>
          <div style={labelStyle}>Transmon Reference</div>
          <div style={{ color: '#8fa0b4', fontSize: 11, lineHeight: 1.5 }}>
            T₁ ≈ {TRANSMON.t1_us.typical} µs · T₂ ≈ {TRANSMON.t2_us.typical} µs · ZZ crosstalk ≈{' '}
            {TRANSMON.zz_crosstalk_khz.typical} kHz · readout {TRANSMON.readout_fidelity.typical}
          </div>
          {state.quantum && (
            <div className="ep-mono-num" style={{ color: 'var(--ep-accent-text)', fontSize: 11.5, marginTop: 6 }}>
              {state.quantum.bloch.slice(0, 2).map((b, i) => (
                <div key={i}>
                  q{i}: ⟨Z⟩ {b.z.toFixed(3)} · purity {b.purity.toFixed(3)}
                </div>
              ))}
              {state.quantum.gateFidelity !== null && (
                <div>last X-gate state fidelity: {(state.quantum.gateFidelity * 100).toFixed(1)}%</div>
              )}
            </div>
          )}
        </div>
        <div style={sectionStyle}>
          <div style={labelStyle}>QUANTUM VIEW</div>
          <button
            style={btnStyle(state.blochOverlay, '#62d0ff')}
            onClick={() => dispatch({ blochOverlay: !state.blochOverlay })}
          >
            {state.blochOverlay ? 'Bloch HUD overlay ON' : 'Bloch HUD overlay OFF (docked in bottom panel)'}
          </button>
        </div>
        <div style={sectionStyle}>
          <div style={labelStyle}>PULSE EDITOR (DRAG, 25 ns GATE)</div>
          <div style={{ color: '#aeb9c8', fontSize: 11 }}>amplitude {state.pulseParams.amplitude} MHz</div>
          <input
            type="range"
            min={5}
            max={40}
            step={0.5}
            value={state.pulseParams.amplitude}
            onChange={(e) => {
              const amplitude = parseFloat(e.target.value);
              dispatch({ pulseParams: { ...state.pulseParams, amplitude } });
              quantumClient.setParams({ pulse: { amplitude } });
            }}
            style={{ width: '100%', accentColor: 'var(--ep-accent)' }}
          />
          <div style={{ color: '#aeb9c8', fontSize: 11 }}>σ {state.pulseParams.sigmaNs} ns · DRAG β {state.pulseParams.beta.toFixed(2)}</div>
          <input
            type="range"
            min={3}
            max={12}
            step={0.5}
            value={state.pulseParams.sigmaNs}
            onChange={(e) => {
              const sigmaNs = parseFloat(e.target.value);
              dispatch({ pulseParams: { ...state.pulseParams, sigmaNs } });
              quantumClient.setParams({ pulse: { sigmaNs } });
            }}
            style={{ width: '100%', accentColor: 'var(--ep-accent)' }}
          />
          <input
            type="range"
            min={0}
            max={1.5}
            step={0.05}
            value={state.pulseParams.beta}
            onChange={(e) => {
              const beta = parseFloat(e.target.value);
              dispatch({ pulseParams: { ...state.pulseParams, beta } });
              quantumClient.setParams({ pulse: { beta } });
            }}
            style={{ width: '100%', accentColor: 'var(--ep-accent)' }}
          />
          <div style={{ display: 'flex', gap: 6, marginTop: 6 }}>
            <button
              style={btnStyle(false, '#4fc3f7')}
              onClick={() => {
                quantumClient.applyPulse();
                worldRef.current?.bay1.setPulseLevel(1);
              }}
            >
              Fire X pulse
            </button>
            <button style={btnStyle(false, '#4fc3f7')} onClick={() => quantumClient.reset()}>
              Reset qubits
            </button>
          </div>
        </div>
        <div style={sectionStyle}>
          <div style={labelStyle}>AI CO-INVENTOR — DISCOVERY EXPERIMENT</div>
          <div style={{ color: '#8fa0b4', fontSize: 11, lineHeight: 1.5, marginBottom: 8 }}>
            Minimize X-gate error under real T₁/T₂ + ZZ crosstalk (fixed-seed SPSA → Nelder–Mead against the Lindblad
            solver). Reproducible: identical seed ⇒ identical trace.
          </div>
          <ConvergenceChart history={state.quantumExp.history} />
          <div style={{ marginTop: 8 }}>
            <button
              style={btnStyle(state.quantumExp.running, '#8ef0b2')}
              onClick={() => {
                dispatch({ quantumExp: { running: true, k: 0, total: 110, history: [], bundle: null, finalError: null } });
                quantumClient.runExperiment();
                flashToast('AI Discovery Experiment running (seed 20241119)');
              }}
            >
              {state.quantumExp.running ? `Optimizing… ${state.quantumExp.k}/${state.quantumExp.total}` : 'Run AI Discovery Experiment'}
            </button>
            {state.quantumExp.finalError !== null && (
              <div className="ep-mono-num" style={{ color: 'var(--ep-ok)', fontSize: 11.5, marginTop: 6 }}>
                final error {(state.quantumExp.finalError * 100).toFixed(2)}% ·{' '}
                {state.quantumExp.bundle
                  ? `fidelity ${(((state.quantumExp.bundle as BreakthroughBundle).optimizedFidelity ?? 0) * 100).toFixed(1)}%`
                  : ''}
              </div>
            )}
            {state.quantumExp.bundle && (
              <button
                style={{ ...btnStyle(false, '#8ef0b2'), marginTop: 6 }}
                onClick={async () => {
                  const bundle = state.quantumExp.bundle as BreakthroughBundle;
                  const payload = { ...bundle };
                  // SHA-256 over the canonical JSON — bundle integrity seal.
                  const bytes = new TextEncoder().encode(JSON.stringify(payload));
                  const digest = await crypto.subtle.digest('SHA-256', bytes);
                  payload.sha256 = Array.from(new Uint8Array(digest)).map((b) => b.toString(16).padStart(2, '0')).join('');
                  const blob = new Blob([JSON.stringify(payload, null, 2)], { type: 'application/json' });
                  const url = URL.createObjectURL(blob);
                  const a = document.createElement('a');
                  a.href = url;
                  a.download = `breakthrough-bundle-${payload.seed}.json`;
                  a.click();
                  setTimeout(() => URL.revokeObjectURL(url), 2000);
                  flashToast('Reproducible Breakthrough Experiment Bundle exported (SIMULATED_NOISY_MODEL)');
                }}
              >
                Export Breakthrough Bundle (JSON)
              </button>
            )}
          </div>
        </div>
        <div style={sectionStyle}>
          <div style={labelStyle}>QUANTUM ERROR CORRECTION</div>
          <button
            style={btnStyle(state.qecCurve !== null, '#ff6d8a')}
            onClick={async () => {
              flashToast('QEC sweep: logical vs physical error (d3 segment + bit-flip code)');
              const { surfaceCodeLogicalErrorRate, bitFlipLogicalErrorRate } = await import('@quantum/stabilizer.mjs');
              const curve: Array<{ p: number; logical: number; bitflip: number }> = [];
              for (let ppm = 10; ppm <= 80; ppm += 10) {
                const p = ppm / 1000;
                curve.push({
                  p,
                  logical: surfaceCodeLogicalErrorRate(600, p, 20241120 + ppm),
                  bitflip: bitFlipLogicalErrorRate(600, p, 314159 + ppm),
                });
              }
              dispatch({ qecCurve: curve });
            }}
          >
            Run QEC sweep
          </button>
          {state.qecCurve && (
            <div className="ep-mono-num" style={{ color: 'var(--ep-text-secondary)', fontSize: 10.5, marginTop: 6, lineHeight: 1.6 }}>
              {state.qecCurve.map((r) => (
                <div key={r.p}>
                  p {(r.p * 100).toFixed(0)}% → logical {(r.logical * 100).toFixed(2)}% (code) · {(r.bitflip * 100).toFixed(2)}% (d2)
                </div>
              ))}
            </div>
          )}
        </div>
      </div>
    );
  }

  if (bay === 2) {
    return (
      <div>
        <PhysicsTransparencyCard
          labId="silicon"
          telemetry={{
            vddV: state.vddSlider,
            junctionC: ph?.junctionC,
            traceC: ph?.traceC,
          }}
        />
        <div style={sectionStyle}>
          <div style={labelStyle}>INSPECTION SCALE MODE</div>
          <WaferModeControl getBay2={() => worldRef.current?.bay2} btnStyle={btnStyle} />
        </div>
        <div style={sectionStyle}>
          <div style={labelStyle}>SKY130A SILICON TAPE-OUT (GDSII / DRC / LVS)</div>
          <SiliconTapeoutPanel />
        </div>
        <InspectorSection title="Multi-Corner & Tolerance Vault" defaultOpen={true}>
          <CornerVaultControl btnStyle={btnStyle} />
        </InspectorSection>
        <InspectorSection title="Monte Carlo Yield Engine" defaultOpen={false}>
          <MonteCarloPanel btnStyle={btnStyle} />
        </InspectorSection>
        <InspectorSection title="Multi-Domain Yield & Wilson 95% CI" defaultOpen={false}>
          <YieldBreakdownPanel btnStyle={btnStyle} />
        </InspectorSection>
        <div style={sectionStyle}>
          <div style={labelStyle}>LIVE ELECTRO-THERMAL BENCH (MNA + HEAT PDE)</div>
          <div className="ep-mono-num" style={{ color: 'var(--ep-text-primary)', fontSize: 12, lineHeight: 1.7 }}>
            VDD {ph ? ph.vdd.toFixed(2) : '1.80'} V · V_out(Q4) {ph ? ph.voutQ4.toFixed(2) : '—'} V
            <br />
            I_rail {ph ? Math.abs(ph.iRail * 1000).toFixed(1) : '—'} mA · T_trace {ph ? ph.traceC.toFixed(0) : '27'} °C
            <br />
            T_junction {ph ? ph.junctionC.toFixed(0) : '27'} °C {ph?.melted ? '· RAIL FUSED' : ''}
          </div>
          <div style={{ color: '#aeb9c8', fontSize: 11, marginTop: 8, marginBottom: 4 }}>
            Supply voltage VDD (SOA ceiling 1.95 V · nominal 1.80 V)
          </div>
          <input
            type="range"
            min={0}
            max={3.3}
            step={0.01}
            value={state.vddSlider}
            onChange={(e) => {
              const v = parseFloat(e.target.value);
              dispatch({ vddSlider: v });
              physicsClient.setParams({ vdd: v });
            }}
            style={{ width: '100%', accentColor: 'var(--ep-accent)' }}
          />
          <div style={{ color: '#aeb9c8', fontSize: 11, marginTop: 8, marginBottom: 4 }}>Q4 gate drive level</div>
          {[0, 0.6, 1.2, 1.8].map((lvl) => (
            <button
              key={lvl}
              style={btnStyle(false, '#ffc107')}
              onClick={() => physicsClient.setParams({ gateLevel: lvl })}
            >
              {lvl} V
            </button>
          ))}
          <div style={{ color: '#aeb9c8', fontSize: 11, marginTop: 8, marginBottom: 4 }}>Load resistance</div>
          {[10000, 100000, 1000000].map((r) => (
            <button
              key={r}
              style={btnStyle(false, '#ffc107')}
              onClick={() => physicsClient.setParams({ loadR: r })}
            >
              {r >= 1e6 ? '1 MΩ' : `${r / 1000} kΩ`}
            </button>
          ))}
        </div>
        <div style={sectionStyle}>
          <FreeformScratchpadPanel workspace={state.workspace} state={state} />
          <div style={labelStyle}>SANDBOX WORKBENCH — BUILD &amp; STRESS REAL NETLISTS</div>
          <button
            style={btnStyle(state.sandboxOpen, '#ffc107')}
            onClick={() => dispatch({ sandboxOpen: !state.sandboxOpen })}
          >
            {state.sandboxOpen ? 'Hide component palette' : 'Open component palette (starts closed)'}
          </button>
          {state.sandboxOpen && (
            <div>
              <div style={{ color: '#aeb9c8', fontSize: 11, marginTop: 6, marginBottom: 4 }}>
                Place components on the bench; wires connect declared node names. Live compile → MNA + thermal solver.
              </div>
              {(['nmos', 'pmos', 'trace', 'resistor', 'rail', 'gnd', 'q4_inv', 'q4_half_adder', 'cmos_inv', 'binary_half_adder', 'probe'] as const).map((kind) => (
                <button
                  key={kind}
                  style={btnStyle(false, '#ffc107')}
                  onClick={() => {
                    const n = state.sandboxComponents.length;
                    const comp: SandboxComponent = {
                      id: kind + '_' + n,
                      kind,
                      params: kind === 'trace' ? { widthUm: 10, lengthUm: 500 } : kind === 'rail' ? { V: state.vddSlider } : undefined,
                      nodes: kind === 'nmos' ? ['gate', 'drain', 'gnd']
                        : kind === 'pmos' ? ['gate', 'drain', 'vdd']
                        : kind === 'rail' ? ['vdd']
                        : kind === 'gnd' ? ['gnd']
                        : kind === 'probe' ? ['drain']
                        : ['in', 'drain', 'vdd'],
                      position: [n % 4, Math.floor(n / 4) % 3],
                    };
                    dispatch({ sandboxComponents: [...state.sandboxComponents, comp] });
                  }}
                >
                  + {kind}
                </button>
              ))}
              <div style={{ color: '#aeb9c8', fontSize: 11, marginTop: 8, marginBottom: 4 }}>One-click starter circuits (real thresholds preserved)</div>
              {(['q4-half-adder', 'noise-margin-shootout', 'oxide-breakdown', 'trace-fusing'] as const).map((name) => (
                <button
                  key={name}
                  style={btnStyle(false, '#8ef0b2')}
                  onClick={async () => {
                    const { starterCircuit } = await import('@physics/index.mjs');
                    const spec = starterCircuit(name);
                    const comps = (spec.components ?? []).map((c: { id: string; kind: string; position?: number[] }, i: number) => ({
                      id: c.id, kind: c.kind, params: (c as { params?: Record<string, unknown> }).params,
                      nodes: (c as { nodes?: string[] }).nodes ?? [],
                      position: [c.position?.[0] ?? i % 4, c.position?.[1] ?? Math.floor(i / 4)] as [number, number],
                    }));
                    dispatch({ sandboxComponents: comps, sandboxLoaded: true });
                    physicsClient.setNetlist(spec);
                    flashToast('Starter circuit compiled into the live MNA solver');
                  }}
                >
                  {name}
                </button>
              ))}
              <div style={{ color: '#aeb9c8', fontSize: 11, marginTop: 8, marginBottom: 4 }}>
                Placed: {state.sandboxComponents.length}
              </div>
              {state.sandboxComponents.map((c) => (
                <div key={c.id} className="ep-mono-num" style={{ display: 'flex', justifyContent: 'space-between', fontSize: 11.5, color: 'var(--ep-text-primary)' }}>
                  <span>{c.id} · {c.kind}</span>
                  <button
                    style={{ background: 'none', border: '1px solid #4a3028', color: '#c9a29a', borderRadius: 5, cursor: 'pointer', fontSize: 10 }}
                    onClick={() => {
                      const rest = state.sandboxComponents.filter((x) => x.id !== c.id);
                      dispatch({ sandboxComponents: rest });
                      if (rest.length === 0) physicsClient.clearNetlist();
                    }}
                  >
                    delete
                  </button>
                </div>
              ))}
              {state.sandboxComponents.length > 0 && (
                <button
                  style={{ ...btnStyle(false, '#8ef0b2'), marginTop: 8 }}
                  onClick={async () => {
                    const { compileSandbox } = await import('@physics/index.mjs');
                    compileSandbox({ components: state.sandboxComponents, wires: [], rails: { vdd: state.vddSlider } }); // compile-check
                    physicsClient.setNetlist({ components: state.sandboxComponents, wires: [], rails: { vdd: state.vddSlider } });
                    dispatch({ sandboxLoaded: true });
                    flashToast('Sandbox netlist compiled into the live solver');
                  }}
                >
                  Compile &amp; run netlist
                </button>
              )}
            </div>
          )}
        </div>
        <InspectorSection title="3D Stack Layer Visibility" defaultOpen={false}>
          {(['met3', 'met2', 'met1', 'via', 'li1', 'poly', 'diffusion', 'nwell', 'psub', 'substrate'] as const).map((k) => (
            <div key={k} style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', marginBottom: 4 }}>
              <button
                style={btnStyle(layerVisible[k] !== false, '#ffc107')}
                onClick={() => {
                  const next = { ...layerVisible, [k]: layerVisible[k] === false ? true : false };
                  setLayerVisible(next);
                  worldRef.current?.setLayerVisibility(next);
                }}
              >
                {k}
              </button>
              <input
                type="range"
                min={10}
                max={100}
                value={layerOpacity[k] ?? 100}
                onChange={(e) => {
                  const v = parseInt(e.target.value) / 100;
                  const next = { ...layerOpacity, [k]: v };
                  setLayerOpacity(next);
                  worldRef.current?.bay2.setLayerOpacity(k, v);
                }}
                style={{ width: 110, accentColor: 'var(--ep-accent)' }}
              />
            </div>
          ))}
        </InspectorSection>
        <InspectorSection title="Layer-Peel Slicer (L)" defaultOpen={false}>
          <button style={btnStyle(state.peelMode === 'exploded', '#ffc107')} onClick={() => dispatch({ peelMode: state.peelMode === 'exploded' ? 'assembled' : 'exploded' })}>
            {state.peelMode === 'exploded' ? 'Exploded stack' : 'Assembled stack'}
          </button>
          <div style={{ color: '#aeb9c8', fontSize: 11, marginTop: 8 }}>
            Focal plane: layer {state.peelDepth} / 12 (0 = met3 top · 11 = substrate)
          </div>
          <input
            type="range"
            min={0}
            max={12}
            step={1}
            value={state.peelDepth}
            onChange={(e) => dispatch({ peelDepth: parseInt(e.target.value) })}
            style={{ width: '100%', accentColor: 'var(--ep-accent)' }}
          />
        </InspectorSection>
        <InspectorSection title="Verified SKY130A Q4 Primitives" defaultOpen={false}>
          {Q4_PRIMITIVES.map((p) => (
            <div key={p.cell_name} style={{ marginBottom: 8 }}>
              <div className="ep-mono-num" style={{ color: 'var(--ep-warn-text)', fontSize: 12.5 }}>{p.cell_name}</div>
              <div style={{ color: 'var(--ep-text-secondary)', fontSize: 11 }}>{p.function}</div>
              <div className="ep-mono-num" style={{ color: 'var(--ep-ok)', fontSize: 10.5 }}>
                {p.gate_count} gates · DRC=0 · LVS ✓ · PEX ✓
              </div>
            </div>
          ))}
        </InspectorSection>
      </div>
    );
  }

  if (bay === 3) {
    return (
      <div>
        <PhysicsTransparencyCard
          labId="soc"
          telemetry={{
            junctionC: ph?.junctionC,
            pcbC: ph?.pcbC,
          }}
        />
        <ChipStudio />
        <FreeformScratchpadPanel workspace={state.workspace} state={state} />
        <SocTileDrilldownPanel verified={state.integrity.allVerified} />
        <div style={sectionStyle}>
          <div style={labelStyle}>PACKAGE</div>
          <PackageViewControl getBay3={() => worldRef.current?.bay3} btnStyle={btnStyle} />
          <button style={btnStyle(state.npuAttached, '#b08cff')} onClick={() => dispatch({ npuAttached: !state.npuAttached })}>
            {state.npuAttached ? 'NPU attached ✓' : 'Swap in multi-radix NPU'}
          </button>
        </div>
        <div style={sectionStyle}>
          <div style={labelStyle}>TILE THERMAL ZONES (LIVE HEAT PDE)</div>
          <div className="ep-mono-num" style={{ color: 'var(--ep-text-primary)', fontSize: 12, lineHeight: 1.7 }}>
            {ph && ph.pcbC !== undefined
              ? `board max ${ph.pcbC.toFixed(0)} °C (FR-4 delam 260 °C)`
              : 'waiting for solver…'}
          </div>
          <div style={{ color: '#aeb9c8', fontSize: 11, marginTop: 8, marginBottom: 4 }}>
            Tile power scale (push past 260 °C to trip delamination)
          </div>
          <input
            type="range"
            min={1}
            max={30}
            step={1}
            defaultValue={5}
            onChange={(e) => {
              const v = parseInt(e.target.value) / 10;
              physicsClient.setParams({ tilePowerScale: v });
            }}
            style={{ width: '100%', accentColor: '#26c6da' }}
          />
        </div>
        <div style={sectionStyle}>
          <div style={labelStyle}>LIVE EXECUTION — SOC DIGITAL TWIN</div>
          <div className="ep-mono-num" style={{ color: 'var(--ep-text-secondary)', fontSize: 10.5, marginBottom: 6 }}>
            badge: SIMULATED_ARCHITECTURAL_MODEL
          </div>
          <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
            <button style={btnStyle(state.soc.arch === 'discrete', '#26c6da')} onClick={() => dispatch({ soc: { ...state.soc, arch: 'discrete' } })}>Discrete PCIe</button>
            <button style={btnStyle(state.soc.arch === 'unified', '#26c6da')} onClick={() => dispatch({ soc: { ...state.soc, arch: 'unified' } })}>Unified memory</button>
            <button style={btnStyle(state.soc.radix === 'int8', '#b08cff')} onClick={() => dispatch({ soc: { ...state.soc, radix: 'int8' } })}>INT8 NPU</button>
            <button style={btnStyle(state.soc.radix === 'q4', '#b08cff')} onClick={() => dispatch({ soc: { ...state.soc, radix: 'q4' } })}>Q4 NPU</button>
          </div>
          <button style={{ ...btnStyle(false, '#8ef0b2'), marginTop: 8 }} onClick={async () => {
            const A = Array.from({ length: 32 }, (_, i) => Array.from({ length: 32 }, (_, k) => ((i * 7 + k * 13) % 120) - 60));
            const B = Array.from({ length: 32 }, (_, k) => Array.from({ length: 32 }, (_, j) => ((k * 5 + j * 3) % 120) - 60));
            const run = systolicMatmul(A, B, { gridSize: 8, clockMHz: 700, vdd: 0.8 });
            const cmp = compareArchitectures({ M: 32, N: 32, K: 32 });
            const pick = state.soc.arch === 'unified' ? cmp.unifiedInt8 : cmp.discreteInt8;
            // Per-tile switching activity: tile (r,c) owns outputs
            // [4r..4r+3)x[4c..4c+3) in the weight-stationary dataflow —
            // activity = normalized mean |C| magnitude over that sub-block.
            const C = run.C;
            let maxTile = 1e-9;
            const act = Array.from({ length: 64 }, (_, t) => {
              const r = Math.floor(t / 8), c = t % 8;
              let sum = 0;
              for (let i = r * 4; i < r * 4 + 4; i++) for (let j = c * 4; j < c * 4 + 4; j++) sum += Math.abs(C[i]?.[j] ?? 0);
              maxTile = Math.max(maxTile, sum);
              return sum;
            });
            worldRef.current?.bay3.setTpuTileActivity(act.map((magnitude) => magnitude / maxTile));
            physicsClient.setTilePower(Math.min(180, run.dynamicPowerW * 8));
            worldRef.current?.bay3.setBusActivity([0.9, 0.8, 0.85, 0.7, 0.6]);
            dispatch({ soc: { ...state.soc, result: {
              cycles: run.cycles, utilization: run.utilization, macOps: run.macOps, dynamicPowerW: run.dynamicPowerW,
              archCycles: pick.totalCycles, bandwidthGBps: pick.bandwidthGBps, energyPerOpPJ: pick.energyPerOpPJ,
              hotspotC: pick.hotspotC, badge: cmp.badge, radix: state.soc.radix, arch: state.soc.arch } } });
            flashToast('SoC workload executed — tiles heating via the Fourier solver');
          }}>Run quantized workload</button>
          {state.soc.result && (
            <div className="ep-mono-num" style={{ color: 'var(--ep-text-primary)', fontSize: 11, lineHeight: 1.7, marginTop: 6 }}>
              <div>TPU cycles {String(state.soc.result.cycles)} · util {Number(state.soc.result.utilization).toFixed(3)}</div>
              <div>MAC ops {String(state.soc.result.macOps)} · P = {Number(state.soc.result.dynamicPowerW).toFixed(2)} W</div>
              <div>{String(state.soc.result.arch)} · {String(state.soc.result.radix)}: {String(state.soc.result.archCycles)} cycles · {Number(state.soc.result.bandwidthGBps).toFixed(1)} GB/s</div>
              <div>E/op {Number(state.soc.result.energyPerOpPJ).toFixed(1)} pJ · hotspot {Number(state.soc.result.hotspotC).toFixed(0)} °C</div>
            </div>
          )}
          <SocLiveRunnerPanel />
        </div>
        <div style={sectionStyle}>
          <div style={labelStyle}>TILE POWER MODEL (05 REFERENCE · P = C·V²·f)</div>
          <div style={{ color: '#eceff4', fontSize: 12, lineHeight: 1.7 }}>
            <div>CPU Cluster — {((REFERENCE.architecture.parameters.riscv_rv32im.power_mw_at_100mhz_130nm / 1000) * 8).toFixed(2)} W idle model</div>
            <div>Systolic TPU 8×8 — {(REFERENCE.architecture.parameters.systolic_array_tpu.power_w.tpu_v1 * 0.08).toFixed(1)} W idle model</div>
            <div>SIMT GPU — {(REFERENCE.architecture.parameters.simt_gpu.power_w.intel_iris_xe_155u_tdp * 0.35).toFixed(1)} W idle model</div>
            <div>Unified Memory — 2.1 W idle model</div>
          </div>
        </div>
      </div>
    );
  }

  if (bay === 4) {
    return (
      <div>
        <PhysicsTransparencyCard
          labId="multiphysics"
          telemetry={{
            junctionC: ph?.junctionC,
            pcbC: ph?.pcbC,
          }}
        />
        <div style={sectionStyle}>
          <div style={labelStyle}>COUPLED MULTIPHYSICS &amp; FMI 3.0</div>
          <V6MultiPhysicsStudio hideTransparencyCard />
        </div>
        <InspectorSection title="SOA Breakdown Bench & Recovery" defaultOpen={false}>
          <div style={{ color: 'var(--ep-text-secondary)', fontSize: 11.5, lineHeight: 1.6, marginBottom: 8 }}>
            SKY130 gate-oxide TDDB ceiling: <b style={{ color: 'var(--ep-err)' }}>V_gs = 1.95 V</b> (E-model γ ≈ 300 dec/V).
            Push Silicon CAD's VDD slider past the ceiling to trigger Forensic Autopsy and slow-motion replay.
          </div>
          <button
            style={btnStyle(false)}
            onClick={() => {
              physicsClient.reset();
              worldRef.current?.clearFailureVisuals();
              dispatch({ forensic: null, autopsyOpen: false, replayIndex: null });
            }}
          >
            Reset bench &amp; clear faults
          </button>
          <button
            style={btnStyle(state.thermalView)}
            onClick={() => {
              const on = !state.thermalView;
              dispatch({ thermalView: on });
              worldRef.current?.setThermalView(on);
            }}
          >
            Thermal camera (T)
          </button>
        </InspectorSection>
      </div>
    );
  }

  if (bay === 5) {
    return (
      <div>
        <div style={sectionStyle}>
          <div style={labelStyle}>OFFLINE PHYSICS LIBRARY</div>
          <div style={{ color: '#eceff4', fontSize: 12.5, marginBottom: 8 }}>
            {state.integrity.done
              ? state.integrity.allVerified
                ? `All ${state.integrity.verified}/${state.integrity.total} datasets SHA-256 verified ✓`
                : `Integrity failure — ${state.integrity.verified}/${state.integrity.total} verified`
              : 'Verifying SHA-256 integrity…'}
          </div>
          <button
            style={btnStyle(true, '#9fd0ff')}
            onClick={() => dispatch({ libraryOpen: true })}
          >
            Browse library (key 5)
          </button>
        </div>
        <div style={sectionStyle}>
          <div style={labelStyle}>PROVENANCE</div>
          <div className="ep-mono-num" style={{ color: 'var(--ep-text-secondary)', fontSize: 11, lineHeight: 1.6 }}>
            manifest {REFERENCE.manifest.format}
            <br />
            generated {REFERENCE.manifest.generatedAt.slice(0, 10)}
          </div>
        </div>
      </div>
    );
  }

  return (
    <div style={{ color: '#aeb9c8', fontSize: 12.5, lineHeight: 1.7 }}>
      Select a bay (1–5) or click a glowing pedestal. The Inspector Drawer opens per bay; Esc returns to the overview.
    </div>
  );
}

/**
 * WP-4.5 — SoC live-program runner (Bay 3 inspector section): real RV32IM
 * Assembly / Forth / pre-compiled C-binary programs executing on the
 * packages/chip-engine interpreter (browser execution path, Builder Law 6),
 * with Play / Pause / Step-1-Instruction / Reset controls and live
 * register/PC/stack readouts. Every executed instruction drives the 3D
 * interposer packet flow + per-tile power injection through Bay3Soc's
 * attached runner (badged SIMULATED_ARCHITECTURAL_MODEL).
 */
const SocLiveRunnerPanel = React.memo(function SocLiveRunnerPanel(): React.ReactElement {
  (window as unknown as Record<string, number>).__socPanelRenders = ((window as unknown as Record<string, number>).__socPanelRenders ?? 0) + 1;
  const [, bump] = useState(0);
  const [kind, setKind] = useState<'asm' | 'forth' | 'cbinary'>('asm');
  const [playing, setPlaying] = useState(false);
  const [readout, setReadout] = useState<Record<string, unknown> | null>(null);

  // The runner is OWNED by Bay3Soc (`ensureLiveRunner` — bay-level singleton):
  // it survives inspector remounts, and Bay3Soc.update ticks it every frame.
  const runnerOf = () => worldRef.current?.bay3.ensureLiveRunner();

  useEffect(() => {
    const timer = setInterval(() => {
      (window as unknown as Record<string, number>).__socIntervalTicks = ((window as unknown as Record<string, number>).__socIntervalTicks ?? 0) + 1;
      const runner = worldRef.current?.bay3.getLiveRunner();
      if (!runner) return;
      const st = runner.state() as Record<string, unknown>;
      // Change-guarded updates: a static DOM lets Playwright click reliably.
      setReadout((prev) => (JSON.stringify(prev) === JSON.stringify(st) ? prev : st));
      setPlaying((p) => (p === Boolean(st.running) ? p : Boolean(st.running)));
    }, 150);
    return () => clearInterval(timer);
  }, []);

  const refresh = () => {
    const st = runnerOf()?.state() as Record<string, unknown> | undefined;
    if (st) setReadout(st);
    bump((v) => v + 1);
  };

  const selectProgram = (k: 'asm' | 'forth' | 'cbinary') => {
    setKind(k);
    runnerOf()?.loadProgram(k);
    refresh();
  };

  const rv = readout && (readout.pc !== undefined)
    ? readout
    : null;
  const forth = readout && readout.kind === 'forth' ? readout : null;

  return (
    <div style={sectionStyle}>
      <div style={labelStyle}>LIVE PROGRAM RUNNER — RV32IM · FORTH · C-BINARY</div>
      <div className="ep-mono-num" style={{ color: 'var(--ep-text-secondary)', fontSize: 10.5, marginBottom: 6 }}>
        badge: SIMULATED_ARCHITECTURAL_MODEL · executed instructions drive the 3D interposer packets
      </div>
      <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap', width: '100%', minWidth: 0 }}>
        {(['asm', 'forth', 'cbinary'] as const).map((k) => (
          <button key={k} data-testid={'soc-prog-' + k} style={{ ...btnStyle(kind === k, '#62d0ff'), maxWidth: '100%' }} onClick={() => selectProgram(k)}>
            {PROGRAMS[k].label}
          </button>
        ))}
      </div>
      <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap', marginTop: 8 }}>
        {playing ? (
          <button data-testid="soc-pause" style={btnStyle(false, '#f0c94f')} onClick={() => { runnerOf()?.pause(); refresh(); }}>❚❚ Pause</button>
        ) : (
          <button data-testid="soc-play" style={btnStyle(false, '#8ef0b2')} onClick={() => { runnerOf()?.play(); setPlaying(true); refresh(); }}>▶ Play</button>
        )}
        <button data-testid="soc-step" style={btnStyle(false, '#62d0ff')} onClick={() => { runnerOf()?.step(); refresh(); }}>Step 1 inst</button>
        <button data-testid="soc-reset" style={btnStyle(false, '#ff9d5c')} onClick={() => { runnerOf()?.reset(); setPlaying(false); refresh(); }}>Reset</button>
      </div>
      <pre data-testid="soc-source" className="ep-mono-num" style={{ margin: '8px 0 0', padding: 8, background: 'var(--ep-bg-input)', border: '1px solid var(--ep-border-hairline)', borderRadius: 6, color: 'var(--ep-accent-text)', fontSize: 10, whiteSpace: 'pre-wrap', maxWidth: '100%', overflowX: 'hidden' }}>
        {kind === 'cbinary' ? PROGRAMS.cbinary.cSource.join('\n') : PROGRAMS[kind].source.join('\n')}
      </pre>
      {rv && (
        <div data-testid="soc-readout" className="ep-mono-num" style={{ color: 'var(--ep-text-primary)', fontSize: 11, lineHeight: 1.7, marginTop: 6 }}>
          <div>PC {String(rv.pc)} · cycles {String(rv.cycles)} · retired {String(rv.retired)}{rv.halted ? ' · HALTED' : playing ? ' · RUNNING' : ' · PAUSED'}</div>
          <div>x5 {String(rv.x5)} · x6 {String(rv.x6)} · x7 {String(rv.x7)}</div>
          <div>packets {String(rv.packetsEmitted)} · lw {String((rv.stats as Record<string, unknown>)?.loads ?? 0)} · sw {String((rv.stats as Record<string, unknown>)?.stores ?? 0)} · alu {String((rv.stats as Record<string, unknown>)?.alu ?? 0)} · mul {String((rv.stats as Record<string, unknown>)?.mul ?? 0)}</div>
        </div>
      )}
      {forth && (
        <div data-testid="soc-readout" className="ep-mono-num" style={{ color: 'var(--ep-text-primary)', fontSize: 11, lineHeight: 1.7, marginTop: 6 }}>
          <div>cycles {String(forth.cycles)} · stack [{(forth.stack as number[]).join(', ')}] · depth {String(forth.stackDepth)}</div>
          <div>output: [{(forth.output as number[]).join(', ')}]</div>
          <div>packets {String(forth.packetsEmitted)} · halted {String(Boolean(forth.halted))}</div>
        </div>
      )}
    </div>
  );

});

const stressConstants = constantsFromReference(REFERENCE);
const nmosBench = SANDBOX_COMPONENT_TYPES.find((component) => component.kind === 'nmos')!.defaults;
const loadBench = SANDBOX_COMPONENT_TYPES.find((component) => component.kind === 'resistor')!.defaults;
const representativeBench = { kp: nmosBench.kp!, lambda: nmosBench.lambda!, resistanceOhm: loadBench.R! };

// WP-4.7 is part of the Bay 3 inspector. The physics worker is the source
// of both the applied heat-input scale and the resulting Fourier samples.
const SocTileDrilldownPanel = React.memo(function SocTileDrilldownPanel({ verified }: { verified: boolean }): React.ReactElement {
  const [view, setView] = useState<ReturnType<typeof readStress> | null>(null);
  const [drilled, setDrilled] = useState<string | null>(null);
  const [error, setError] = useState('');
  const powerScale = useRef<number | null>(null);

  function readStress() {
    const bay = worldRef.current?.bay3;
    const snapshot = physicsClient.latest;
    const selection = bay?.getSelection() ?? null;
    const telemetry = verified && bay && snapshot && powerScale.current !== null
      ? bay.drilldownTelemetry(snapshot, powerScale.current) : null;
    return {
      selection,
      telemetry,
      profile: telemetry ? computeTileStress(telemetry, stressConstants) : null,
      point: telemetry ? solveRepresentativeCell(telemetry, stressConstants, representativeBench, createNetlist, solveDC) : null,
    };
  }

  useEffect(() => {
    const worker = physicsClient.ensure();
    const history: PhysicsSnapshot[] = [];
    const alarms = new Set<string>();
    const publish = () => {
      try {
        const current = readStress();
        setView(current);
        setError('');
      } catch (err) {
        setView(null);
        setError(String(err));
      }
    };
    function observeSnapshot(snapshot: PhysicsSnapshot) {
      if (!verified) return;
      if (history.at(-1)?.t !== snapshot.t) {
        if (history.length && snapshot.t < history.at(-1)!.t) {
          history.length = 0;
          alarms.clear();
        }
        history.push(snapshot);
        while (history[0].t < snapshot.t - 0.1 || history.length > 32) history.shift();
      }
      const zone = worldRef.current?.bay3.getSelection()?.chipletId;
      const temperatures = (snapshot.temps as unknown as {tiles?: Record<string, number>}).tiles;
      if (!zone || typeof temperatures?.[zone] !== 'number' || !Number.isFinite(temperatures[zone])) return;
      // The shared thermal evaluator enters its thermal branch with a real
      // trace reading. Board delamination has its own worker report.
      const event = evaluateThresholds({ traceTempC: snapshot.temps.traceC, junctionTempC: temperatures[zone], junctionNode: zone },
        { cuMeltingC: REFERENCE.failures.failure_thresholds.cu_melting_c, siThermalRunawayC: stressConstants.runawayThresholdC })
        .find((finding) => finding.type === 'si_thermal_runaway');
      if (!event) { alarms.delete(zone); return; }
      if (alarms.has(zone)) return;
      const report = buildForensicReport({ event, samples: history,
        thresholds: { si_thermal_runaway_c: stressConstants.runawayThresholdC },
        meta: { engine: 'Bay 3 Fourier zone telemetry', simTimeS: snapshot.t, playbackScale: 1,
          source: REFERENCE.failures.id, provenance: 'SIMULATED_PHYSICS_MODEL' },
      }) as NonNullable<LabState['forensic']>['report'];
      store.set({ forensic: { report, replay: history.slice(), fix: null }, dockOpen: true, dockTab: 'autopsy', replayIndex: null });
      alarms.add(zone);
      flashToast(`Thermal runaway in ${zone} · forensic dock opened`);
    }
    const onWorkerMessage = ({ data }: MessageEvent) => {
      if (data.type === 'snapshot' && data.live !== false) {
        observeSnapshot(data.snapshot);
      } else if (data.type === 'state') {
        const scale: unknown = data.params?.tilePowerScale;
        powerScale.current = typeof scale === 'number' && Number.isFinite(scale) ? scale : null;
        if (physicsClient.latest) observeSnapshot(physicsClient.latest);
        publish();
      }
    };
    worker.addEventListener('message', onWorkerMessage);
    const request = () => {
      if (worldRef.current?.bay3.getSelection()) worker.postMessage({ type: 'getState' });
      else setView(null);
    };
    request();
    const timer = setInterval(request, 150);
    return () => {
      clearInterval(timer);
      worker.removeEventListener('message', onWorkerMessage);
    };
  }, [verified]);

  function solve(openCad: boolean) {
    try {
      const current = readStress();
      const point = current.point;
      if (!point) return;
      setDrilled(`${point.cell} · VDS ${point.drainV.toPrecision(3)} V · ID ${point.drainCurrentA.toExponential(2)} A · dissipation ${point.devicePowerW.toExponential(2)} W`);
      setError('');
      if (openCad) {
        const world = worldRef.current;
        const cell = world?.bay2.polyCellViewer.cells.get(point.cell);
        if (!world || !cell) throw new Error('Representative cell geometry is unavailable');
        world.bay3.openRepresentativeCell(point, cell, world.bay2.group);
        store.set({ workspace: 'silicon', inspectorOpen: false });
        flashToast(`${point.cell} · ${point.vddV.toFixed(2)} V · ${point.junctionTempC.toFixed(1)} °C · ${point.zonePowerW.toPrecision(3)} W zone load`);
      }
    } catch (err) { setError(String(err)); }
  }

  const { selection, telemetry, profile, point } = view ?? {};
  return (
    <div style={sectionStyle}>
      <div style={labelStyle}>TILE DRILL-DOWN → LAYER 1 STRESS</div>
      <div data-testid="wp47-selected-tile" style={{ color: '#e2e8f0', fontSize: 11.5, marginTop: 4 }}>{selection ? `${selection.label} (${selection.tileId})` : 'Click a tile in the SoC view'}</div>
      {selection && !telemetry && <div role="status" style={{ color: '#94a3b8', fontSize: 11, marginTop: 4 }}>{verified ? 'Waiting for live Fourier telemetry for this tile.' : 'Waiting for verified reference data.'}</div>}
      {profile && telemetry && (
        <>
          <div data-testid="wp47-stress-panel" style={{ fontSize: 11, lineHeight: 1.6, marginTop: 6 }}>
            <div>{profile.badge} · Zone power {telemetry.powerW.toPrecision(3)} W</div>
            {telemetry.activity !== null && <div>MAC workload magnitude {(telemetry.activity * 100).toFixed(0)}%</div>}
            <div data-testid="wp47-representative-cell">Representative {profile.representative.cell}</div>
            <div data-testid="wp47-verdict">{profile.verdict.toUpperCase()}{profile.dvfsAction !== 'none' ? ` · DVFS ${profile.dvfsAction} recommendation` : ''}</div>
            {profile.notes.map((note) => <div key={note}>{note}</div>)}
            {point && <div data-testid="wp47-device-solve">Representative NMOS DC solve · VDS {point.drainV.toPrecision(3)} V · ID {point.drainCurrentA.toExponential(2)} A</div>}
          </div>
          <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap', marginTop: 8 }}>
            <button data-testid="wp47-drilldown" style={btnStyle(false, '#ff9d5a')} onClick={() => solve(false)}>Drill Down to Layer 1 Stress</button>
            <button data-testid="wp47-open-cell" style={btnStyle(false, '#8ef0b2')} onClick={() => solve(true)}>Open Representative Cell in Silicon CAD</button>
          </div>
          {drilled?.startsWith(profile.representative.cell) && <div data-testid="wp47-drilled">{drilled}</div>}
        </>
      )}
      {error && <div role="alert">{error}</div>}
    </div>
  );
});
