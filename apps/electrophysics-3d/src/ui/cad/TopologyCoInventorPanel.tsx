import React, { useMemo, useState } from 'react';
import { kernelClient } from '../../desktop/kernelClient.js';
import type { LiveResponse } from '../../desktop/contracts.js';
import {
  INVENTION_CHALLENGES_16,
  TOPOLOGY_COINVENTOR_PRESETS,
  validateTopologyCoInventorDraft,
  type TopologyCoInventorDraft,
} from '../../bays/quantum/qpuDesignAndTopologyModel.mjs';

interface SynthesizedElementData {
  id: string;
  kind: string;
  nodeA: string;
  nodeB: string;
  value: number;
  unit: string;
}

interface TopologyCandidateData {
  generation: number;
  topologySignature: string;
  elementCount: number;
  objectiveError: number;
  achievedMetric: number;
  complexityCost: number;
  feasible: boolean;
  elements: SynthesizedElementData[];
}

interface TopologyCoInventorReportData {
  domain: string;
  seed: number;
  evaluations: number;
  uniqueTopologiesExplored: number;
  bestCandidate: TopologyCandidateData;
  paretoFront: TopologyCandidateData[];
  convergenceHistory: number[];
}

const inpStyle: React.CSSProperties = {
  background: '#0d131c',
  border: '1px solid #384659',
  borderRadius: 5,
  color: '#eef3f8',
  padding: '3px 6px',
  fontSize: 11,
  fontFamily: 'monospace',
};

const runBtnStyle: React.CSSProperties = {
  background: '#1b4965',
  color: '#eef6ff',
  border: '1px solid #62b6cb',
  borderRadius: 6,
  padding: '4px 10px',
  fontSize: 11,
  fontWeight: 600,
  cursor: 'pointer',
};

function cloneObj<T>(v: T): T {
  return JSON.parse(JSON.stringify(v)) as T;
}

export function TopologyCoInventorPanel(): React.ReactElement {
  const [presetId, setPresetId] = useState<string>('filter_10khz_ladder');
  const [draft, setDraft] = useState<TopologyCoInventorDraft>(() =>
    cloneObj(TOPOLOGY_COINVENTOR_PRESETS.filter_10khz_ladder.request),
  );
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [resp, setResp] = useState<LiveResponse | null>(null);
  const [showChallenges, setShowChallenges] = useState(false);

  const report = useMemo<TopologyCoInventorReportData | null>(() => {
    if (!resp?.admitted || !resp.data) return null;
    return resp.data as unknown as TopologyCoInventorReportData;
  }, [resp]);

  const selectPreset = (id: string) => {
    const p = TOPOLOGY_COINVENTOR_PRESETS[id];
    if (!p) return;
    setPresetId(id);
    setDraft(cloneObj(p.request));
    setError(null);
  };

  const runSearch = async () => {
    setError(null);
    const check = validateTopologyCoInventorDraft(draft);
    if (!check.valid) {
      setError(`Fail-closed validation: ${check.errors.join(' | ')}`);
      return;
    }
    setBusy(true);
    try {
      const r = await kernelClient.dispatch('quantum', {
        kind: 'topologyCoInventorSim',
        ...draft,
      });
      setResp(r);
      if (!r.admitted) setError(r.reason ?? 'Topology Co-Inventor refused fail-closed');
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  const convPts = useMemo(() => {
    if (!report || report.convergenceHistory.length < 2) return '';
    const maxV = Math.max(1e-9, ...report.convergenceHistory);
    return report.convergenceHistory
      .map((val, idx) => {
        const x = 8 + (idx / (report.convergenceHistory.length - 1)) * 244;
        const y = 62 - (val / maxV) * 52;
        return `${x.toFixed(1)},${y.toFixed(1)}`;
      })
      .join(' ');
  }, [report]);

  return (
    <div
      data-testid="wave9-topology-coinventor-panel"
      style={{
        gridColumn: '1 / -1',
        marginTop: 8,
        paddingTop: 10,
        borderTop: '1px solid #2b3849',
        display: 'flex',
        flexDirection: 'column',
        gap: 8,
      }}
    >
      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
        <strong style={{ color: '#7dd3fc', fontSize: 11.5 }}>
          WAVE 9 TOPOLOGY-EXPLORING CO-INVENTOR &amp; INVENTION CHALLENGES 1–16
        </strong>
        <button
          data-testid="wave9-toggle-challenges"
          onClick={() => setShowChallenges((v) => !v)}
          style={{ ...inpStyle, cursor: 'pointer', color: '#93c5fd' }}
        >
          {showChallenges ? 'Hide Challenges 1–16' : `Challenges Registry (${INVENTION_CHALLENGES_16.length})`}
        </button>
      </div>

      <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6, alignItems: 'center' }}>
        <select
          data-testid="wave9-topo-preset"
          value={presetId}
          onChange={(e) => selectPreset(e.target.value)}
          style={{ ...inpStyle, flex: 1, minWidth: 200 }}
        >
          {Object.values(TOPOLOGY_COINVENTOR_PRESETS).map((p) => (
            <option key={p.id} value={p.id}>
              {p.title}
            </option>
          ))}
        </select>
        <label style={{ fontSize: 10.5, color: '#9fb0c4' }}>
          Target:{' '}
          <input
            type="number"
            value={draft.targetMetric}
            onChange={(e) => setDraft({ ...draft, targetMetric: Number(e.target.value) })}
            style={{ ...inpStyle, width: 78 }}
          />
        </label>
        <label style={{ fontSize: 10.5, color: '#9fb0c4' }}>
          Seed:{' '}
          <input
            type="number"
            value={draft.seed}
            onChange={(e) => setDraft({ ...draft, seed: Number(e.target.value) })}
            style={{ ...inpStyle, width: 54 }}
          />
        </label>
        <label style={{ fontSize: 10.5, color: '#9fb0c4' }}>
          Gens:{' '}
          <input
            type="number"
            min={2}
            max={60}
            value={draft.generations}
            onChange={(e) => setDraft({ ...draft, generations: Number(e.target.value) })}
            style={{ ...inpStyle, width: 48 }}
          />
        </label>
        <button
          data-testid="wave9-run-topology-coinventor"
          disabled={busy}
          onClick={runSearch}
          style={runBtnStyle}
        >
          {busy ? 'Synthesizing...' : 'Synthesize Topology'}
        </button>
      </div>

      {error && (
        <div style={{ padding: 6, borderRadius: 5, background: '#3a161a', border: '1px solid #f85149', color: '#ffd8d5', fontSize: 11 }}>
          {error}
        </div>
      )}

      {report && (
        <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit, minmax(220px, 1fr))', gap: 8, fontSize: 10.5, fontFamily: 'monospace' }}>
          <div style={{ background: '#0f151e', border: '1px solid #2b3849', borderRadius: 6, padding: 6 }}>
            <div style={{ color: '#7ee787', fontWeight: 700, marginBottom: 4 }}>
              BEST: {report.bestCandidate.topologySignature} ({report.bestCandidate.elementCount} elem · err=
              {report.bestCandidate.objectiveError.toExponential(2)})
            </div>
            <div style={{ color: '#9fb0c4', marginBottom: 4 }}>
              Evaluations: {report.evaluations} · Unique Topologies: {report.uniqueTopologiesExplored} · Pareto:{' '}
              {report.paretoFront.length}
            </div>
            {convPts && (
              <svg viewBox="0 0 260 68" style={{ width: '100%', height: 68, background: '#070b10', borderRadius: 4 }}>
                <polyline points={convPts} fill="none" stroke="#4ade80" strokeWidth={1.8} />
                <text x={8} y={12} fontSize="8" fill="#86efac" fontFamily="monospace">
                  Objective convergence
                </text>
              </svg>
            )}
          </div>

          <div style={{ background: '#0f151e', border: '1px solid #2b3849', borderRadius: 6, padding: 6, maxHeight: 135, overflowY: 'auto' }}>
            <div style={{ color: '#93c5fd', fontWeight: 700, marginBottom: 3 }}>SYNTHESIZED ELEMENTS:</div>
            {report.bestCandidate.elements.map((el) => (
              <div key={el.id}>
                {el.id} ({el.kind}): {el.nodeA} ↔ {el.nodeB} = {el.value.toExponential(2)} {el.unit}
              </div>
            ))}
          </div>
        </div>
      )}

      {showChallenges && (
        <div
          data-testid="wave9-challenges-table"
          style={{
            maxHeight: 150,
            overflowY: 'auto',
            border: '1px solid #2b3849',
            borderRadius: 6,
            background: '#0b1018',
            padding: 6,
            fontSize: 10.5,
            fontFamily: 'monospace',
          }}
        >
          {INVENTION_CHALLENGES_16.map((ch) => (
            <div key={ch.id} style={{ display: 'flex', gap: 8, padding: '2px 0', borderBottom: '1px solid #18212e' }}>
              <span style={{ color: '#7ee787', fontWeight: 700 }}>{ch.id}</span>
              <span style={{ color: '#7dd3fc', minWidth: 112 }}>[{ch.domain}]</span>
              <span style={{ color: '#e2e8f0', flex: 1 }}>{ch.title}</span>
              <span style={{ color: '#94a3b8' }}>{ch.payloadKind}</span>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}