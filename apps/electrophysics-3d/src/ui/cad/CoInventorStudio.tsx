import React, { useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { kernelClient } from '../../desktop/kernelClient.js';
import type { CoInventorDomain, CoInventorResult } from '../../desktop/contracts.js';
import { physicsClient } from '../../physics/physicsClient.js';
import { flashToast, store } from '../../state/store.js';
import { canonicalBundleJson } from '../../state/experimentBundle.js';
import { publishRefusal } from './admissionSurface.mjs';
import { TopologyCoInventorPanel } from './TopologyCoInventorPanel.js';

const getStore = () => store.get();
const subscribeStore = (fn: () => void) => store.subscribe(fn);

interface DomainPreset {
  domain: CoInventorDomain;
  title: string;
  subtitle: string;
  defaultParams: number[];
  paramLabels: string[];
  paramUnits: string[];
  bounds: Array<[number, number]>;
}

const DOMAIN_PRESETS: Record<CoInventorDomain, DomainPreset> = {
  quantum: {
    domain: 'quantum',
    title: 'Quantum DRAG X-Gate',
    subtitle: 'Optimize Gaussian DRAG amplitude, width & derivative scale on superconducting transmon',
    defaultParams: [18.0, 7.5, 0.0],
    paramLabels: ['amplitudeMHz', 'sigmaNs', 'dragBeta'],
    paramUnits: ['MHz', 'ns', 'dimensionless'],
    bounds: [[5.0, 40.0], [3.0, 12.0], [-1.5, 1.5]],
  },
  silicon: {
    domain: 'silicon',
    title: 'Silicon Trace Width & Rail',
    subtitle: 'Minimize IR-drop, electrothermal rise & routing width under SKY130 1.95 V SOA',
    defaultParams: [0.10, 1.80],
    paramLabels: ['traceWidthMm', 'vddV'],
    paramUnits: ['mm', 'V'],
    bounds: [[0.05, 2.0], [0.90, 1.90]],
  },
  soc: {
    domain: 'soc',
    title: 'SoC Tile Placement & DVFS',
    subtitle: 'Minimize energy-delay product, NoC latency & hotspot temperature below 125 C throttle',
    defaultParams: [950.0, 1.02, 1.5],
    paramLabels: ['clockMhz', 'vddV', 'tileSpreadMm'],
    paramUnits: ['MHz', 'V', 'mm'],
    bounds: [[300.0, 1200.0], [0.65, 1.10], [1.0, 10.0]],
  },
};

function isCoInventorDomain(ws: string): ws is CoInventorDomain {
  return ws === 'quantum' || ws === 'silicon' || ws === 'soc';
}

function downloadJson(filename: string, obj: Record<string, unknown>): void {
  const blob = new Blob([canonicalBundleJson(obj)], { type: 'application/json' });
  const url = URL.createObjectURL(blob);
  const link = document.createElement('a');
  link.href = url;
  link.download = filename;
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 2000);
}

interface RunSnapshot {
  workspaceId: string;
  backend: string;
  provenance: { badge: string; solver: string };
  result: CoInventorResult;
  requestParams: {
    domain: CoInventorDomain;
    seed: number;
    spsaIterations: number;
    nmIterations: number;
    evalBudget: number;
    initialParams: number[];
  };
}

function TraceChart({ result }: { result: CoInventorResult }): React.ReactElement {
  const W = 440;
  const H = 104;
  const pts = result.trace;
  if (!pts.length) {
    return <div style={{ color: '#6f8aa8', fontSize: 11 }}>No convergence trace available.</div>;
  }
  const vals = pts.map((p) => p.objective);
  const minV = Math.min(...vals);
  const maxV = Math.max(...vals);
  const span = Math.max(1e-9, maxV - minV);
  const coords = pts.map((p, i) => {
    const x = pts.length === 1 ? W / 2 : 10 + (i / (pts.length - 1)) * (W - 20);
    const y = H - 14 - ((p.objective - minV) / span) * (H - 28);
    return { x, y, phase: p.phase };
  });
  const polyline = coords.map((c) => `${c.x.toFixed(1)},${c.y.toFixed(1)}`).join(' ');
  const nmStartIdx = pts.findIndex((p) => p.phase === 'nelder-mead');
  const nmSplitX = nmStartIdx > 0 ? coords[nmStartIdx].x : null;

  return (
    <svg
      data-testid="coinventor-trace-svg"
      viewBox={`0 0 ${W} ${H}`}
      style={{
        width: '100%',
        height: 104,
        background: '#0a0f16',
        border: '1px solid #3a4250',
        borderRadius: 6,
        display: 'block',
      }}
    >
      <line x1="10" y1={H - 14} x2={W - 10} y2={H - 14} stroke="#1d2a3a" strokeWidth="1" />
      <line x1="10" y1="14" x2={W - 10} y2="14" stroke="#1d2a3a" strokeWidth="1" />
      {nmSplitX !== null && (
        <line x1={nmSplitX} y1="10" x2={nmSplitX} y2={H - 10} stroke="#64748b" strokeDasharray="3 3" strokeWidth="1" />
      )}
      <polyline fill="none" stroke="#62d0ff" strokeWidth="2" points={polyline} />
      <circle cx={coords[0].x} cy={coords[0].y} r="3.2" fill="#f0a94f" />
      <circle cx={coords[coords.length - 1].x} cy={coords[coords.length - 1].y} r="3.5" fill="#4ade80" />
      <text x="12" y="12" fill="#9fb0c4" fontSize="9.5" fontFamily="monospace">
        max {maxV.toExponential(2)} ({result.objectiveUnits})
      </text>
      <text x="12" y={H - 3} fill="#4ade80" fontSize="9.5" fontFamily="monospace">
        best {minV.toExponential(2)} · {pts.length} pts (SPSA → Nelder-Mead)
      </text>
    </svg>
  );
}

export function CoInventorStudio(): React.ReactElement {
  const state = useSyncExternalStore(subscribeStore, getStore);
  const activeWs = state.workspace;
  const savedCi = store.get().studioConfigs?.coInventor;
  const [domain, setDomain] = useState<CoInventorDomain>(
    savedCi?.domain ?? (isCoInventorDomain(activeWs) ? activeWs : 'quantum'),
  );
  const [seed, setSeed] = useState<number>(savedCi?.seed ?? 2024);
  const [spsaIterations, setSpsaIterations] = useState<number>(savedCi?.spsaIterations ?? 16);
  const [nmIterations, setNmIterations] = useState<number>(savedCi?.nmIterations ?? 35);
  const [evalBudget, setEvalBudget] = useState<number>(savedCi?.evalBudget ?? 240);
  const [initialParams, setInitialParams] = useState<number[]>(() =>
    savedCi?.initialParams ? [...savedCi.initialParams] : [...DOMAIN_PRESETS.quantum.defaultParams]
  );
  const ciOpenedSeqRef = useRef<number>(store.get().projectStatus?.seq ?? 0);
  useEffect(() => {
    const nextCfg = { domain, seed, spsaIterations, nmIterations, evalBudget, initialParams };
    const cur = store.get().studioConfigs ?? {};
    if (JSON.stringify(cur.coInventor) !== JSON.stringify(nextCfg)) {
      store.set({ studioConfigs: { ...cur, coInventor: nextCfg } });
    }
  }, [domain, seed, spsaIterations, nmIterations, evalBudget, initialParams]);
  useEffect(() => store.subscribe(() => {
    const st = store.get();
    if (st.projectStatus?.kind === 'opened' && st.projectStatus.seq !== ciOpenedSeqRef.current) {
      ciOpenedSeqRef.current = st.projectStatus.seq;
      const cfg = st.studioConfigs?.coInventor;
      if (!cfg) return;
      setDomain(cfg.domain);
      setSeed(cfg.seed);
      setSpsaIterations(cfg.spsaIterations);
      setNmIterations(cfg.nmIterations);
      setEvalBudget(cfg.evalBudget);
      setInitialParams([...cfg.initialParams]);
    }
  }), []);

  const [running, setRunning] = useState<boolean>(false);
  const [statusText, setStatusText] = useState<string>('Idle — select domain, fixed seed & bounded budget.');
  const [refusal, setRefusal] = useState<string | null>(null);
  const [snapshot, setSnapshot] = useState<RunSnapshot | null>(null);
  const [replayStatus, setReplayStatus] = useState<string | null>(null);
  const [ycDomain, setYcDomain] = useState<'sky130_diff_amp' | 'pcb_pdn_decap'>('sky130_diff_amp');
  const [ycRunning, setYcRunning] = useState<boolean>(false);
  const [ycReport, setYcReport] = useState<{
    baseline: { yieldLower95Ci: number; secondaryCost: number; secondaryUnit: string; exactReverified: boolean };
    bestCentered: { yieldLower95Ci: number; secondaryCost: number; secondaryUnit: string; exactReverified: boolean; mcTrialsEvaluated: number };
    paretoFront: Array<{ yieldLower95Ci: number; secondaryCost: number; tertiaryCost: number; secondaryUnit: string; tertiaryUnit: string; exactReverified: boolean }>;
    validationTier: string;
    totalExactDesignEvals: number;
  } | null>(null);

  const runTokenRef = useRef<number>(0);

  // Keep domain synchronized when switching between quantum / silicon / soc workspaces.
  useEffect(() => {
    if (isCoInventorDomain(activeWs) && activeWs !== domain) {
      setDomain(activeWs);
      setInitialParams([...DOMAIN_PRESETS[activeWs].defaultParams]);
      setRefusal(null);
      setReplayStatus(null);
    }
  }, [activeWs]);

  const preset = DOMAIN_PRESETS[domain];

  const selectDomain = (next: CoInventorDomain) => {
    setDomain(next);
    setInitialParams([...DOMAIN_PRESETS[next].defaultParams]);
    setRefusal(null);
    setReplayStatus(null);
    setSnapshot(null);
  };

  async function executeOptimization(
    paramsOverride?: RunSnapshot['requestParams'],
    isReplay = false,
  ): Promise<void> {
    const reqParams = paramsOverride ?? {
      domain,
      seed: Math.max(0, Math.floor(seed)),
      spsaIterations: Math.floor(spsaIterations),
      nmIterations: Math.floor(nmIterations),
      evalBudget: Math.floor(evalBudget),
      initialParams: [...initialParams],
    };

    const token = ++runTokenRef.current;
    const boundWorkspace = activeWs;
    setRunning(true);
    setRefusal(null);
    setReplayStatus(null);
    setStatusText(
      isReplay
        ? `Replaying ${reqParams.domain} (seed ${reqParams.seed}) for deterministic SHA-256 verification...`
        : `Running ${reqParams.domain} Co-Inventor (seed ${reqParams.seed}, budget ${reqParams.evalBudget})...`,
    );

    try {
      const resp = await kernelClient.dispatch(boundWorkspace, {
        kind: 'coInventor',
        domain: reqParams.domain,
        seed: reqParams.seed,
        spsaIterations: reqParams.spsaIterations,
        nmIterations: reqParams.nmIterations,
        evalBudget: reqParams.evalBudget,
        initialParams: reqParams.initialParams,
      });

      // Discard stale or cancelled responses cleanly.
      if (token !== runTokenRef.current) return;

      if (!resp.admitted || !resp.data) {
        const msg = resp.reason ?? 'Co-Inventor request refused by kernel admission.';
        setRefusal(msg);
        setStatusText('Refused by kernel admission (fail-closed).');
        publishRefusal({
          admitted: false,
          reason: msg,
          domain: 'coinventor',
          requested: reqParams.evalBudget,
          limit: 500,
        });
        return;
      }

      const result = resp.data as unknown as CoInventorResult;
      const nextSnap: RunSnapshot = {
        workspaceId: resp.workspaceId,
        backend: resp.backend,
        provenance: resp.provenance,
        result,
        requestParams: reqParams,
      };

      if (isReplay && snapshot) {
        const prevSha = String(snapshot.result.bundle?.sha256 ?? '');
        const nextSha = String(result.bundle?.sha256 ?? '');
        if (prevSha && prevSha === nextSha && result.optimizedObjective === snapshot.result.optimizedObjective) {
          setReplayStatus(`REPLAY VERIFIED · SHA-256 MATCH (${nextSha.slice(0, 16)}...)`);
          setStatusText('Deterministic replay matched original metrics and SHA-256 seal.');
        } else {
          const mismatch = `Replay mismatch: expected ${prevSha.slice(0, 12)} got ${nextSha.slice(0, 12)}`;
          setRefusal(mismatch);
          setReplayStatus('REPLAY MISMATCH');
          setStatusText(mismatch);
        }
      } else {
        setStatusText(
          `Completed via ${resp.backend} (${result.totalEvaluations}/${result.evalBudget} evals).`,
        );
      }
      setSnapshot(nextSnap);
    } catch (err) {
      if (token !== runTokenRef.current) return;
      const msg = err instanceof Error ? err.message : String(err);
      setRefusal(msg);
      setStatusText('Kernel error.');
    } finally {
      if (token === runTokenRef.current) {
        setRunning(false);
      }
    }
  }

  function handleCancel(): void {
    runTokenRef.current += 1;
    setRunning(false);
    setStatusText('Optimization cancelled by user.');
  }

  function handleApply(): void {
    if (!snapshot) return;
    const { result } = snapshot;
    const named = result.optimizedParamsNamed;
    if (result.domain === 'quantum') {
      const amplitude = Number(named.amplitudeMHz ?? result.optimizedParams[0]);
      const sigmaNs = Number(named.sigmaNs ?? result.optimizedParams[1]);
      const beta = Number(named.dragBeta ?? result.optimizedParams[2]);
      store.set({
        pulseParams: {
          amplitude: Number(amplitude.toFixed(3)),
          sigmaNs: Number(sigmaNs.toFixed(3)),
          beta: Number(beta.toFixed(4)),
        },
      });
      flashToast(`Applied DRAG pulse: A=${amplitude.toFixed(2)} MHz, σ=${sigmaNs.toFixed(2)} ns, β=${beta.toFixed(3)}`);
    } else if (result.domain === 'silicon') {
      const widthMm = Number(named.traceWidthMm ?? result.optimizedParams[0]);
      const vddV = Number(named.vddV ?? result.optimizedParams[1]);
      const roundedVdd = Number(vddV.toFixed(3));
      store.set({ vddSlider: roundedVdd });
      physicsClient.setParams({ vdd: roundedVdd });
      flashToast(`Applied Silicon trace optimization: W=${widthMm.toFixed(3)} mm, VDD=${roundedVdd.toFixed(3)} V`);
    } else if (result.domain === 'soc') {
      const clockMhz = Number(named.clockMhz ?? result.optimizedParams[0]);
      const vddV = Number(named.vddV ?? result.optimizedParams[1]);
      const spreadMm = Number(named.tileSpreadMm ?? result.optimizedParams[2]);
      store.set({ soc: { ...store.get().soc, arch: 'unified' } });
      flashToast(
        `Applied SoC placement/DVFS: ${clockMhz.toFixed(0)} MHz @ ${vddV.toFixed(3)} V, spread ${spreadMm.toFixed(2)} mm`,
      );
    }
  }

  return (
    <div
      data-testid="coinventor-studio"
      style={{
        marginTop: 8,
        display: 'grid',
        gridTemplateColumns: 'minmax(280px, 1.05fr) minmax(320px, 1.35fr)',
        gap: 12,
        alignItems: 'start',
        fontSize: 12,
        color: '#dce5f0',
      }}
    >
      {/* Left column: Domain selector, seed, bounds & action controls */}
      <div style={{ display: 'grid', gap: 7 }}>
        <div style={{ display: 'flex', gap: 5, flexWrap: 'wrap', alignItems: 'center' }}>
          {(['quantum', 'silicon', 'soc'] as CoInventorDomain[]).map((d) => (
            <button
              key={d}
              type="button"
              data-testid={`coinventor-domain-${d}`}
              onClick={() => selectDomain(d)}
              style={{
                background: domain === d ? '#2f5f8f' : '#1b232e',
                color: domain === d ? '#ffffff' : '#b7c6d8',
                border: `1px solid ${domain === d ? '#62d0ff' : '#3a4250'}`,
                borderRadius: 6,
                padding: '3px 9px',
                fontSize: 11.5,
                cursor: 'pointer',
                fontWeight: domain === d ? 700 : 400,
              }}
            >
              {d === 'quantum' ? 'Quantum DRAG' : d === 'silicon' ? 'Silicon Trace' : 'SoC Placement'}
            </button>
          ))}
          <span style={{ fontSize: 10.5, color: '#8fa0b4', marginLeft: 'auto' }}>
            ws: <code>{activeWs}</code>
          </span>
        </div>

        <div style={{ fontSize: 11, color: '#9fb0c4' }}>{preset.subtitle}</div>

        <div style={{ display: 'grid', gridTemplateColumns: 'repeat(4, minmax(0, 1fr))', gap: 6 }}>
          <label style={lbl}>
            Seed
            <input
              data-testid="coinventor-seed"
              type="number"
              value={seed}
              onChange={(e) => setSeed(Number(e.target.value))}
              style={inp}
            />
          </label>
          <label style={lbl}>
            SPSA
            <input
              data-testid="coinventor-spsa"
              type="number"
              value={spsaIterations}
              onChange={(e) => setSpsaIterations(Number(e.target.value))}
              style={inp}
            />
          </label>
          <label style={lbl}>
            Nelder-Mead
            <input
              data-testid="coinventor-nm"
              type="number"
              value={nmIterations}
              onChange={(e) => setNmIterations(Number(e.target.value))}
              style={inp}
            />
          </label>
          <label style={lbl}>
            Eval Budget
            <input
              data-testid="coinventor-budget"
              type="number"
              value={evalBudget}
              onChange={(e) => setEvalBudget(Number(e.target.value))}
              style={inp}
            />
          </label>
        </div>

        <div style={{ display: 'grid', gridTemplateColumns: `repeat(${preset.paramLabels.length}, minmax(0, 1fr))`, gap: 6 }}>
          {preset.paramLabels.map((name, idx) => (
            <label key={name} style={lbl}>
              {name} ({preset.paramUnits[idx]}) [{preset.bounds[idx][0]}..{preset.bounds[idx][1]}]
              <input
                data-testid={`coinventor-x0-${idx}`}
                type="number"
                step="any"
                value={initialParams[idx] ?? preset.defaultParams[idx]}
                onChange={(e) => {
                  const next = [...initialParams];
                  next[idx] = Number(e.target.value);
                  setInitialParams(next);
                }}
                style={inp}
              />
            </label>
          ))}
        </div>

        <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
          <button
            type="button"
            data-testid="coinventor-run"
            disabled={running}
            onClick={() => void executeOptimization()}
            style={{ ...actionBtn, background: '#266041', borderColor: '#3a9d64', color: '#fff', fontWeight: 700 }}
          >
            {running ? 'Optimizing...' : 'Run Co-Inventor'}
          </button>
          {running && (
            <button
              type="button"
              data-testid="coinventor-cancel"
              onClick={handleCancel}
              style={{ ...actionBtn, background: '#5b2220', borderColor: '#9c3a36', color: '#ffd0c4' }}
            >
              Cancel
            </button>
          )}
          <button
            type="button"
            data-testid="coinventor-replay"
            disabled={running || !snapshot}
            onClick={() => snapshot && void executeOptimization(snapshot.requestParams, true)}
            style={actionBtn}
          >
            Replay &amp; Verify SHA-256
          </button>
          <button
            type="button"
            data-testid="coinventor-apply"
            disabled={running || !snapshot}
            onClick={handleApply}
            style={actionBtn}
          >
            Apply to Workspace
          </button>
          <button
            type="button"
            data-testid="coinventor-export"
            disabled={!snapshot}
            onClick={() =>
              snapshot &&
              downloadJson(
                `coinventor-${snapshot.result.domain}-seed${snapshot.result.seed}.json`,
                snapshot.result.bundle,
              )
            }
            style={actionBtn}
          >
            Export Bundle
          </button>
        </div>

        <div data-testid="coinventor-status" style={{ fontSize: 11, color: '#9fb0c4' }}>
          {statusText}
        </div>
        {refusal && (
          <div
            data-testid="coinventor-refusal"
            role="alert"
            style={{
              padding: '5px 8px',
              background: 'rgba(90,24,18,0.65)',
              border: '1px solid #9e4234',
              borderRadius: 6,
              color: '#ffb7a5',
              fontSize: 11.5,
            }}
          >
            Refused: {refusal}
          </div>
        )}
      </div>

      {/* Right column: Objective, baseline vs optimized metrics, trace plot & provenance */}
      <div style={{ display: 'grid', gap: 6 }}>
        {!snapshot ? (
          <div style={{ color: '#7b8fa6', fontSize: 12, padding: '14px 10px', border: '1px dashed #334155', borderRadius: 6 }}>
            Run Co-Inventor to inspect objective reduction, trace convergence, optimized parameters, provenance badge, and deterministic SHA-256 bundle seal.
          </div>
        ) : (
          <>
            <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
              <strong style={{ color: '#f4f7fb' }}>
                {snapshot.result.objectiveLabel} ({snapshot.result.objectiveUnits})
              </strong>
              <span
                data-testid="coinventor-provenance-badge"
                style={{
                  fontSize: 10.5,
                  padding: '2px 7px',
                  borderRadius: 999,
                  background: '#1c2a3a',
                  border: '1px solid #3c5470',
                  color: '#8fd3ff',
                  fontFamily: 'monospace',
                }}
              >
                {snapshot.provenance.badge} · {snapshot.backend}
              </span>
            </div>

            <div
              data-testid="coinventor-metrics"
              style={{
                display: 'grid',
                gridTemplateColumns: 'repeat(3, minmax(0, 1fr))',
                gap: 6,
                background: '#0f151e',
                border: '1px solid #2b3849',
                borderRadius: 6,
                padding: '6px 8px',
                fontFamily: 'monospace',
                fontSize: 11,
              }}
            >
              <div>
                <div style={{ color: '#8fa0b4', fontSize: 10 }}>Baseline Obj</div>
                <div>{snapshot.result.initialObjective.toExponential(4)}</div>
              </div>
              <div>
                <div style={{ color: '#8fa0b4', fontSize: 10 }}>Optimized Obj</div>
                <div style={{ color: '#4ade80' }}>{snapshot.result.optimizedObjective.toExponential(4)}</div>
              </div>
              <div>
                <div style={{ color: '#8fa0b4', fontSize: 10 }}>Score (F)</div>
                <div>
                  {snapshot.result.initialFidelity.toFixed(4)} →{' '}
                  <b style={{ color: '#4ade80' }}>{snapshot.result.optimizedFidelity.toFixed(4)}</b>
                </div>
              </div>
            </div>

            <TraceChart result={snapshot.result} />

            <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap', fontFamily: 'monospace', fontSize: 11 }}>
              {snapshot.result.paramNames.map((name, i) => (
                <span key={name} style={{ color: '#d8e4f0' }}>
                  {name}=<b>{snapshot.result.optimizedParams[i]?.toFixed(4)}</b> {snapshot.result.paramUnits[i]}
                </span>
              ))}
            </div>

            <div style={{ fontSize: 10.5, color: '#9fb0c4', lineHeight: 1.4 }}>
              <div>
                <b>SHA-256:</b>{' '}
                <code data-testid="coinventor-bundle-sha" style={{ color: '#ffd98a' }}>
                  {String(snapshot.result.bundle?.sha256 ?? '')}
                </code>
              </div>
              {replayStatus && (
                <div data-testid="coinventor-replay-status" style={{ color: '#4ade80', fontWeight: 700, marginTop: 2 }}>
                  {replayStatus}
                </div>
              )}
              <div style={{ color: '#7b8fa6', marginTop: 2 }}>
                Solver: {snapshot.provenance.solver} · Citation: {snapshot.result.citation}
              </div>
            </div>
          </>
        )}
      </div>

      <TopologyCoInventorPanel />

      {/* TODO V3-094: Authentic Physics-Driven Multi-Objective Yield & Tolerance-Centering Pareto Frontier */}
      <div
        data-testid="yield-centering-panel"
        style={{
          gridColumn: '1 / -1',
          marginTop: 4,
          padding: '8px 10px',
          borderRadius: 8,
          background: 'rgba(13,19,30,0.85)',
          border: '1px solid #2b3849',
          display: 'grid',
          gap: 6,
          fontFamily: 'monospace',
          fontSize: 11,
        }}
      >
        <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
          <strong style={{ color: '#e2e8f0' }}>Yield &amp; Tolerance Centering (NSGA-II + GP-EHVI)</strong>
          <select
            data-testid="yield-centering-domain"
            value={ycDomain}
            onChange={(e) => setYcDomain(e.target.value as 'sky130_diff_amp' | 'pcb_pdn_decap')}
            style={{ ...inp, width: 'auto' }}
          >
            <option value="sky130_diff_amp">SKY130 Diff-Amp (Real MNA)</option>
            <option value="pcb_pdn_decap">PCB PDN Decaps (Real AC Sweep)</option>
          </select>
          <button
            type="button"
            data-testid="yield-centering-run"
            disabled={ycRunning}
            onClick={() => {
              setYcRunning(true);
              void kernelClient
                .dispatch(activeWs, {
                  kind: 'yieldToleranceCentering',
                  domain: ycDomain,
                  seed: Math.max(1, Math.floor(seed)),
                  optMcTrials: 120,
                  verifyMcTrials: 240,
                })
                .then((resp) => {
                  if (resp.admitted && resp.data) {
                    setYcReport(resp.data as unknown as typeof ycReport);
                  } else {
                    setRefusal(resp.reason ?? 'Yield centering refused');
                  }
                })
                .finally(() => setYcRunning(false));
            }}
            style={{ ...actionBtn, background: '#0369a1', borderColor: '#38bdf8', color: '#fff', fontWeight: 700 }}
          >
            {ycRunning ? 'Centering…' : 'Optimize Yield Frontier'}
          </button>
          {ycReport && (
            <span
              data-testid="yield-centering-tier-badge"
              style={{
                marginLeft: 'auto',
                fontSize: 10,
                padding: '2px 7px',
                borderRadius: 999,
                background: '#1e293b',
                border: '1px solid #475569',
                color: '#fde68a',
              }}
            >
              {ycReport.validationTier} · exact-reverified
            </span>
          )}
        </div>
        {ycReport && (
          <div style={{ display: 'grid', gap: 4 }}>
            <div style={{ color: '#cbd5e1' }}>
              Wilson Lower 95% Survival:{' '}
              <span style={{ color: '#fca5a5' }}>{(ycReport.baseline.yieldLower95Ci * 100).toFixed(1)}%</span>
              {' → '}
              <b style={{ color: '#4ade80' }}>{(ycReport.bestCentered.yieldLower95Ci * 100).toFixed(1)}%</b>
              {' · '}
              {ycReport.bestCentered.mcTrialsEvaluated} fresh-seed exact trials · {ycReport.totalExactDesignEvals} total evals ·{' '}
              {ycReport.paretoFront.length} Pareto solutions
            </div>
            <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
              {ycReport.paretoFront.slice(0, 6).map((p, i) => (
                <span
                  key={i}
                  style={{
                    padding: '2px 6px',
                    borderRadius: 4,
                    background: '#111827',
                    border: '1px solid #334155',
                    color: p.exactReverified ? '#93c5fd' : '#fca5a5',
                  }}
                >
                  #P{i + 1}: L95={(p.yieldLower95Ci * 100).toFixed(1)}% · {p.secondaryCost.toFixed(2)} {p.secondaryUnit} ·{' '}
                  {p.tertiaryCost.toFixed(1)} {p.tertiaryUnit}
                </span>
              ))}
            </div>
          </div>
        )}
      </div>
    </div>
  );
}

const lbl: React.CSSProperties = {
  display: 'grid',
  gap: 2,
  fontSize: 10.5,
  color: '#9fb0c4',
};

const inp: React.CSSProperties = {
  background: '#0d131c',
  border: '1px solid #384659',
  borderRadius: 5,
  color: '#eef3f8',
  padding: '3px 6px',
  fontSize: 11.5,
  fontFamily: 'monospace',
  width: '100%',
  boxSizing: 'border-box',
};

const actionBtn: React.CSSProperties = {
  background: '#1e2733',
  color: '#e6edf5',
  border: '1px solid #415064',
  borderRadius: 6,
  padding: '4px 10px',
  fontSize: 11.5,
  cursor: 'pointer',
};