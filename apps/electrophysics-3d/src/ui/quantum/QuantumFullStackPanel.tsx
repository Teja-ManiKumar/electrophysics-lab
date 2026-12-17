import React, { useEffect, useState } from 'react';
import { kernelClient } from '../../desktop/kernelClient.js';
import type { LiveResponse } from '../../desktop/contracts.js';

export interface HandedFtWorkload {
  name: string;
  logicalQubits: number;
  toffoliEquivalent: number;
  reactionDepth: number;
}

interface FlameNode {
  name: string;
  self_toffoli_eq: number;
  total_toffoli_eq: number;
  self_ops: number;
  total_ops: number;
  children: FlameNode[];
}

interface Props {
  mode: 'kickmix' | 'fullstack';
  handedWorkload?: HandedFtWorkload | null;
  onSendToFullStack?: (w: HandedFtWorkload) => void;
  onSyncRigModality?: (rig: 'fridge' | 'mzi' | 'tweezer') => void;
}

const DEFAULT_CUSTOM_KMX = `# Custom Kickmix Circuit (Gidney Logical-AND + HMR Uncomputation)
QUBITS 3
CBITS 1
SCOPE_DEF gidney_cc_t
SCOPE_BEGIN 0
CCX q0 q1 q2
Z_POW q2 0.125
HMR q2 b0
IF b0 1
CZ q0 q1
ENDIF
SCOPE_END
`;

const inputStyle: React.CSSProperties = {
  background: '#0c1118',
  color: '#dce8f5',
  border: '1px solid #2b3a4d',
  borderRadius: 4,
  padding: '3px 6px',
  fontSize: 11,
  width: '100%',
  boxSizing: 'border-box',
};

const cardStyle: React.CSSProperties = {
  background: '#0f141c',
  border: '1px solid #253345',
  borderRadius: 6,
  padding: 8,
  marginBottom: 8,
};

function btnStyle(active: boolean, accent = '#3b82f6'): React.CSSProperties {
  return {
    background: active ? accent : '#161e29',
    color: active ? '#fff' : '#bfd2e6',
    border: `1px solid ${active ? accent : '#2b3a4d'}`,
    borderRadius: 4,
    padding: '4px 6px',
    fontSize: 10,
    fontWeight: active ? 600 : 400,
    cursor: 'pointer',
  };
}

function FlameChartView({ node, rootTotal }: { node: FlameNode; rootTotal: number }) {
  const denom = Math.max(rootTotal, 1e-9);
  const pct = Math.min(100, Math.max(2, (node.total_toffoli_eq / denom) * 100));
  return (
    <div style={{ marginLeft: node.name === 'root' ? 0 : 8, marginTop: 3 }}>
      <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 10, fontFamily: 'monospace', color: '#cfe0f3' }}>
        <span>{node.name}</span>
        <span>{node.total_toffoli_eq.toFixed(1)} T_eq ({node.total_ops} ops)</span>
      </div>
      <div style={{ height: 5, background: '#1a2330', borderRadius: 3, overflow: 'hidden' }}>
        <div style={{ width: `${pct}%`, height: '100%', background: 'linear-gradient(90deg, #38bdf8, #f59e0b)' }} />
      </div>
      {node.children.slice(0, 8).map((child, idx) => (
        <FlameChartView key={`${child.name}-${idx}`} node={child} rootTotal={rootTotal} />
      ))}
    </div>
  );
}

export function QuantumFullStackPanel({ mode, handedWorkload, onSendToFullStack, onSyncRigModality }: Props) {
  // Kickmix Compiler State
  const [kmMode, setKmMode] = useState<'invsqrt' | 'dqi' | 'dfthcsos' | 'submission_bundle' | 'verify_kmx'>('invsqrt');
  const [invBits, setInvBits] = useState<number>(10);
  const [compactPareto, setCompactPareto] = useState<boolean>(true);
  const [dqiShots, setDqiShots] = useState<number>(2048);
  const [dqiWeight, setDqiWeight] = useState<number>(2);
  const [numOrbitals, setNumOrbitals] = useState<number>(8);
  const [thcRank, setThcRank] = useState<number>(16);
  const [numLoaders, setNumLoaders] = useState<number>(4);
  const [kmxSource, setKmxSource] = useState<string>(DEFAULT_CUSTOM_KMX);
  const [runPeephole, setRunPeephole] = useState<boolean>(true);
  const [kmResp, setKmResp] = useState<LiveResponse | null>(null);
  const [kmBusy, setKmBusy] = useState<boolean>(false);

  // Full-Stack Physics-to-Cryo State
  const [modality, setModality] = useState<
    | 'superconducting_transmon'
    | 'fluxonium'
    | 'neutral_atom_rb87'
    | 'trapped_ion_yb171'
    | 'silicon_spin_28si'
    | 'photonic_soi'
  >('superconducting_transmon');
  const [codeFamily, setCodeFamily] = useState<'rotated_surface' | 'color_code_2d' | 'bivariate_bicycle_qldpc'>('rotated_surface');
  const [decoder, setDecoder] = useState<'erasure_aware_matching' | 'union_find'>('erasure_aware_matching');
  const [distance, setDistance] = useState<number>(5);
  const [rounds, setRounds] = useState<number>(5);
  const [demShots, setDemShots] = useState<number>(2000);
  const [wlName, setWlName] = useState<string>(handedWorkload?.name ?? 'invsqrt_sota');
  const [logicalQubits, setLogicalQubits] = useState<number>(handedWorkload?.logicalQubits ?? 36);
  const [toffoliEq, setToffoliEq] = useState<number>(handedWorkload?.toffoliEquivalent ?? 1700);
  const [reactionDepth, setReactionDepth] = useState<number>(handedWorkload?.reactionDepth ?? 120);
  const [numFactories, setNumFactories] = useState<number>(2);
  const [fsResp, setFsResp] = useState<LiveResponse | null>(null);
  const [fsBusy, setFsBusy] = useState<boolean>(false);

  useEffect(() => {
    if (handedWorkload) {
      setWlName(handedWorkload.name);
      setLogicalQubits(handedWorkload.logicalQubits);
      setToffoliEq(Math.round(handedWorkload.toffoliEquivalent));
      setReactionDepth(handedWorkload.reactionDepth);
    }
  }, [handedWorkload]);

  const runKickmix = async () => {
    setKmBusy(true);
    try {
      const resp = await kernelClient.dispatch('quantum', {
        kind: 'kickmixCompile',
        mode: kmMode,
        inputBits: invBits,
        compactPareto,
        dqiShots,
        dqiErrorWeight: dqiWeight,
        numOrbitals,
        thcRank,
        numAngleLoaders: numLoaders,
        angleBits: 10,
        kmxSource: kmMode === 'verify_kmx' ? kmxSource : undefined,
        runPeephole,
      });
      setKmResp(resp);
    } finally {
      setKmBusy(false);
    }
  };

  const runFullStack = async () => {
    setFsBusy(true);
    if (onSyncRigModality) {
      if (modality === 'photonic_soi') onSyncRigModality('mzi');
      else if (modality === 'neutral_atom_rb87' || modality === 'trapped_ion_yb171') onSyncRigModality('tweezer');
      else onSyncRigModality('fridge');
    }
    try {
      const resp = await kernelClient.dispatch('quantum', {
        kind: 'quantumFullStack',
        modality,
        codeFamily,
        decoder,
        distance,
        rounds,
        shots: demShots,
        workloadName: wlName,
        logicalQubits,
        toffoliEquivalent: toffoliEq,
        reactionDepth,
        targetAlgorithmError: 1e-3,
        numMagicFactories: numFactories,
      });
      setFsResp(resp);
    } finally {
      setFsBusy(false);
    }
  };

  if (mode === 'kickmix') {
    const data = (kmResp?.data ?? null) as Record<string, unknown> | null;
    const stats = (data?.stats ?? null) as Record<string, number> | null;
    const verification = (data?.verification ?? null) as Record<string, unknown> | null;
    const preflight = (data?.preflight ?? null) as Record<string, unknown> | null;
    const flame = (data?.flameChart ?? null) as FlameNode | null;

    return (
      <div data-testid="quantum-panel-kickmix">
        <div style={cardStyle}>
          <div style={{ fontSize: 11, fontWeight: 600, color: '#e2effc', marginBottom: 6 }}>
            Fault-Tolerant Kickmix Compiler &amp; Bit-Sliced Verifier (Pure Rust)
          </div>
          <div style={{ display: 'grid', gridTemplateColumns: 'repeat(3, 1fr)', gap: 4, marginBottom: 8 }}>
            <button data-testid="kickmix-mode-invsqrt" style={btnStyle(kmMode === 'invsqrt')} onClick={() => setKmMode('invsqrt')}>InvSqrt (Fusion)</button>
            <button data-testid="kickmix-mode-dqi" style={btnStyle(kmMode === 'dqi')} onClick={() => setKmMode('dqi')}>DQI (RS Decode)</button>
            <button data-testid="kickmix-mode-dfthcsos" style={btnStyle(kmMode === 'dfthcsos')} onClick={() => setKmMode('dfthcsos')}>DF-THC (FeMoCo)</button>
            <button data-testid="kickmix-mode-submission" style={btnStyle(kmMode === 'submission_bundle', '#10b981')} onClick={() => setKmMode('submission_bundle')}>Submission ZIP</button>
            <button data-testid="kickmix-mode-kmx" style={btnStyle(kmMode === 'verify_kmx', '#8b5cf6')} onClick={() => setKmMode('verify_kmx')}>Custom .kmx</button>
          </div>

          {kmMode === 'invsqrt' && (
            <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 6, marginBottom: 8 }}>
              <label style={{ fontSize: 10, color: '#9bb3cc' }}>
                Input Width (bits)
                <select style={inputStyle} value={invBits} onChange={(e) => setInvBits(Number(e.target.value))}>
                  <option value={10}>10-bit (Fast Exhaustive)</option>
                  <option value={22}>22-bit (Competition Domain 3.13M)</option>
                </select>
              </label>
              <label style={{ display: 'flex', alignItems: 'center', gap: 5, fontSize: 10, color: '#9bb3cc', alignSelf: 'end' }}>
                <input type="checkbox" checked={compactPareto} onChange={(e) => setCompactPareto(e.target.checked)} />
                Compact Pareto Search
              </label>
            </div>
          )}

          {kmMode === 'dqi' && (
            <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 6, marginBottom: 8 }}>
              <label style={{ fontSize: 10, color: '#9bb3cc' }}>
                Error Weight (t)
                <select style={inputStyle} value={dqiWeight} onChange={(e) => setDqiWeight(Number(e.target.value))}>
                  <option value={1}>t = 1 (Single Error)</option>
                  <option value={2}>t = 2 (PGZ / Artin-Schreier)</option>
                </select>
              </label>
              <label style={{ fontSize: 10, color: '#9bb3cc' }}>
                Shots (Floor: 1,375)
                <input
                  type="number"
                  style={inputStyle}
                  value={dqiShots}
                  min={64}
                  max={32768}
                  step={256}
                  onChange={(e) => setDqiShots(Number(e.target.value))}
                />
              </label>
            </div>
          )}

          {kmMode === 'dfthcsos' && (
            <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr 1fr', gap: 6, marginBottom: 8 }}>
              <label style={{ fontSize: 10, color: '#9bb3cc' }}>
                Orbitals
                <input type="number" style={inputStyle} value={numOrbitals} min={4} max={24} onChange={(e) => setNumOrbitals(Number(e.target.value))} />
              </label>
              <label style={{ fontSize: 10, color: '#9bb3cc' }}>
                THC Rank
                <input type="number" style={inputStyle} value={thcRank} min={4} max={64} onChange={(e) => setThcRank(Number(e.target.value))} />
              </label>
              <label style={{ fontSize: 10, color: '#9bb3cc' }}>
                ANGLE Loaders
                <input type="number" style={inputStyle} value={numLoaders} min={1} max={16} onChange={(e) => setNumLoaders(Number(e.target.value))} />
              </label>
            </div>
          )}

          {kmMode === 'verify_kmx' && (
            <div style={{ marginBottom: 8 }}>
              <textarea
                rows={7}
                style={{ ...inputStyle, fontFamily: 'monospace', fontSize: 10 }}
                value={kmxSource}
                onChange={(e) => setKmxSource(e.target.value)}
              />
              <label style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 10, color: '#9bb3cc', marginTop: 4 }}>
                <input type="checkbox" checked={runPeephole} onChange={(e) => setRunPeephole(e.target.checked)} />
                Run fail-closed peephole optimizer (cancel involutions &amp; merge Z_POW)
              </label>
            </div>
          )}

          <button
            data-testid="kickmix-run-btn"
            style={{ ...btnStyle(true, '#0ea5e9'), width: '100%', padding: '6px 8px', fontSize: 11 }}
            disabled={kmBusy}
            onClick={() => void runKickmix()}
          >
            {kmBusy ? 'Compiling & Verifying...' : `Compile & Verify (${kmMode})`}
          </button>
        </div>

        {kmResp && !kmResp.admitted && (
          <div style={{ ...cardStyle, borderColor: '#ef4444', color: '#fca5a5', fontSize: 11 }}>
            Refused: {kmResp.reason}
          </div>
        )}

        {kmResp?.admitted && data && (
          <div style={cardStyle} data-testid="kickmix-result">
            <div style={{ fontSize: 10, fontFamily: 'monospace', color: '#93c5fd', marginBottom: 6 }}>
              wire={String(data.wireFormatProvenance ?? preflight?.wire_format_provenance ?? 'INTERNAL_EP_KICKMIX_V1')}
              {' · '}solver={kmResp.provenance.solver}
            </div>

            {stats && (
              <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 4, fontSize: 10, fontFamily: 'monospace', color: '#dbeafe', marginBottom: 6 }}>
                <div>Logical Q: <b>{stats.num_qubits}</b></div>
                <div>Toffolis: <b>{stats.toffoli_count}</b></div>
                <div>T_eq Cost: <b>{Number(stats.toffoli_equivalent).toFixed(2)}</b></div>
                <div>Reaction Depth: <b>{stats.reaction_depth}</b></div>
                <div>HMR Uncomp: <b>{stats.hmr_count}</b></div>
                <div>Total Ops: <b>{stats.total_ops}</b></div>
              </div>
            )}

            {verification && (
              <div
                style={{
                  padding: 6,
                  borderRadius: 4,
                  marginBottom: 6,
                  fontSize: 10,
                  fontFamily: 'monospace',
                  background: verification.passed ? 'rgba(16,185,129,0.12)' : 'rgba(239,68,68,0.15)',
                  border: `1px solid ${verification.passed ? '#10b981' : '#ef4444'}`,
                  color: verification.passed ? '#a7f3d0' : '#fca5a5',
                }}
              >
                <div>
                  Verify: <b>{verification.passed ? 'PASS (0 errors)' : 'FAIL-CLOSED'}</b>
                  {' · '}shots={String(verification.shots_checked)}
                  {' · '}UCB={Number(verification.clopper_pearson_ucb ?? 0).toExponential(2)}
                </div>
                {verification.refusal_reason ? <div>reason: {String(verification.refusal_reason)}</div> : null}
                {data.costQTimesC ? <div>Cost (Q×C): {Number(data.costQTimesC).toFixed(1)}</div> : null}
                {verification.dqi_cost_r_q2_t ? <div>DQI Cost (R·Q²·T): {Number(verification.dqi_cost_r_q2_t).toFixed(1)}</div> : null}
              </div>
            )}

            {preflight && (
              <div style={{ fontSize: 10, fontFamily: 'monospace', color: '#a7f3d0', marginBottom: 6 }}>
                <div>ZIP Preflight: <b>{preflight.valid ? 'VALID' : 'REFUSED'}</b> ({String(preflight.archive_bytes)} B)</div>
                <div>SHA-256: {String(preflight.archive_sha256).slice(0, 24)}...</div>
                <div>NPZ Keys: {Array.isArray(preflight.npz_keys) ? preflight.npz_keys.join(', ') : ''}</div>
                <div>ANGLE Loaders: {String(preflight.dfthcsos_angle_count)} (max {String(preflight.dfthcsos_max_angle_qubits)}q / 128q cap)</div>
              </div>
            )}

            {data.mode === 'dfthcsos' && (
              <div style={{ fontSize: 10, fontFamily: 'monospace', color: '#dbeafe', marginBottom: 6 }}>
                <div>ANGLE Loaders: <b>{String(data.numAngleLoaders)}</b> · Max Q: <b>{String(data.maxAngleQubits)}/128</b></div>
                <div>Total ANGLE Toffolis: <b>{String(data.totalAngleToffolis)}</b> · NPZ: <b>{String(data.npzBytes)} B</b></div>
                <div>Spectral L1 Norm: <b>{Number(data.spectralL1Norm ?? 0).toFixed(4)}</b></div>
              </div>
            )}

            {stats && onSendToFullStack && (
              <button
                data-testid="kickmix-send-to-bridge"
                style={{ ...btnStyle(true, '#10b981'), width: '100%', marginBottom: 6 }}
                onClick={() =>
                  onSendToFullStack({
                    name: `${kmMode}_${stats.num_qubits}q`,
                    logicalQubits: stats.num_qubits,
                    toffoliEquivalent: stats.toffoli_equivalent,
                    reactionDepth: stats.reaction_depth,
                  })
                }
              >
                Send ({stats.num_qubits}q, {Number(stats.toffoli_equivalent).toFixed(0)} T_eq) → Full-Stack QPU Bridge
              </button>
            )}

            {flame && (
              <div style={{ borderTop: '1px solid #253345', paddingTop: 6, marginTop: 4 }}>
                <div style={{ fontSize: 10, fontWeight: 600, color: '#93c5fd', marginBottom: 2 }}>
                  Toffoli Flame Chart
                </div>
                <FlameChartView node={flame} rootTotal={flame.total_toffoli_eq} />
              </div>
            )}
          </div>
        )}
      </div>
    );
  }

  // mode === 'fullstack'
  const fsData = (fsResp?.data ?? null) as Record<string, unknown> | null;
  const profile = (fsData?.profile ?? null) as Record<string, unknown> | null;
  const cal = (fsData?.calibration ?? null) as Record<string, unknown> | null;
  const noise = (cal?.extracted_noise ?? null) as Record<string, unknown> | null;
  const cz2q = (noise?.cz_2q_report ?? null) as Record<string, number> | null;
  const iqRo = (noise?.readout_iq_report ?? null) as Record<string, number> | null;
  const dem = (fsData?.dem ?? null) as Record<string, unknown> | null;
  const fp = (fsData?.footprint ?? null) as Record<string, unknown> | null;
  const cult = (fp?.cultivation ?? null) as Record<string, unknown> | null;

  return (
    <div data-testid="quantum-panel-fullstack">
      <div style={cardStyle}>
        <div style={{ fontSize: 11, fontWeight: 600, color: '#e2effc', marginBottom: 6 }}>
          Full-Stack Quantum Architect (Physics → PTM → DEM QEC → Cultivation → Cryostat)
        </div>

        <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 6, marginBottom: 6 }}>
          <label style={{ fontSize: 10, color: '#9bb3cc' }}>
            Hardware Modality (6 Families)
            <select style={inputStyle} value={modality} onChange={(e) => setModality(e.target.value as typeof modality)}>
              <option value="superconducting_transmon">Transmon (04-Vault)</option>
              <option value="trapped_ion_yb171">Trapped-Ion 171Yb+ (04-Vault)</option>
              <option value="neutral_atom_rb87">Neutral Atom 87Rb (04-Vault)</option>
              <option value="photonic_soi">Photonic SOI (04-Vault)</option>
              <option value="fluxonium">Fluxonium (Literature)</option>
              <option value="silicon_spin_28si">Si-28 Spin 1.2K (Literature)</option>
            </select>
          </label>
          <label style={{ fontSize: 10, color: '#9bb3cc' }}>
            QEC Code Family
            <select style={inputStyle} value={codeFamily} onChange={(e) => setCodeFamily(e.target.value as typeof codeFamily)}>
              <option value="rotated_surface">Rotated Surface Code</option>
              <option value="color_code_2d">2D Color Code</option>
              <option value="bivariate_bicycle_qldpc">Bivariate Bicycle qLDPC</option>
            </select>
          </label>
          <label style={{ fontSize: 10, color: '#9bb3cc' }}>
            DEM Decoder
            <select style={inputStyle} value={decoder} onChange={(e) => setDecoder(e.target.value as typeof decoder)}>
              <option value="erasure_aware_matching">Erasure-Aware Matching</option>
              <option value="union_find">Union-Find (Real-Time)</option>
            </select>
          </label>
          <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 4 }}>
            <label style={{ fontSize: 10, color: '#9bb3cc' }}>
              Dist d
              <select style={inputStyle} value={distance} onChange={(e) => setDistance(Number(e.target.value))}>
                <option value={3}>3</option>
                <option value={5}>5</option>
                <option value={7}>7</option>
                <option value={9}>9</option>
              </select>
            </label>
            <label style={{ fontSize: 10, color: '#9bb3cc' }}>
              Rounds
              <input type="number" style={inputStyle} value={rounds} min={1} max={32} onChange={(e) => setRounds(Number(e.target.value))} />
            </label>
          </div>
        </div>

        <div style={{ fontSize: 10, color: '#93c5fd', fontWeight: 600, marginBottom: 4 }}>
          Logical Circuit Workload ({wlName})
        </div>
        <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr 1fr 1fr', gap: 4, marginBottom: 8 }}>
          <label style={{ fontSize: 9, color: '#9bb3cc' }}>
            Logical Q
            <input type="number" style={inputStyle} value={logicalQubits} min={1} onChange={(e) => setLogicalQubits(Number(e.target.value))} />
          </label>
          <label style={{ fontSize: 9, color: '#9bb3cc' }}>
            Toffoli_eq
            <input type="number" style={inputStyle} value={toffoliEq} min={0} onChange={(e) => setToffoliEq(Number(e.target.value))} />
          </label>
          <label style={{ fontSize: 9, color: '#9bb3cc' }}>
            React Depth
            <input type="number" style={inputStyle} value={reactionDepth} min={0} onChange={(e) => setReactionDepth(Number(e.target.value))} />
          </label>
          <label style={{ fontSize: 9, color: '#9bb3cc' }}>
            Factories
            <input type="number" style={inputStyle} value={numFactories} min={1} max={32} onChange={(e) => setNumFactories(Number(e.target.value))} />
          </label>
        </div>

        <button
          data-testid="fullstack-run-btn"
          style={{ ...btnStyle(true, '#10b981'), width: '100%', padding: '6px 8px', fontSize: 11 }}
          disabled={fsBusy}
          onClick={() => void runFullStack()}
        >
          {fsBusy ? 'Running 3-Level Calibration + DEM + Cryo Bridge...' : 'Run Full-Stack Calibration & Resource Bridge'}
        </button>
      </div>

      {fsResp && !fsResp.admitted && (
        <div style={{ ...cardStyle, borderColor: '#ef4444', color: '#fca5a5', fontSize: 11 }}>
          Refused: {fsResp.reason}
        </div>
      )}

      {fsResp?.admitted && profile && cal && noise && dem && fp && (
        <div style={cardStyle} data-testid="fullstack-result">
          <div style={{ fontSize: 10, fontFamily: 'monospace', color: '#93c5fd', marginBottom: 6 }}>
            <b>{String(profile.name)}</b> · {String(profile.provenance)}
          </div>

          <div style={{ fontSize: 10, fontFamily: 'monospace', color: '#dbeafe', marginBottom: 6 }}>
            <div style={{ color: '#38bdf8', fontWeight: 600 }}>1. Open-System 1Q/2Q Calibration &amp; Readout I/Q</div>
            <div>DRAG β={Number(cal.optimal_drag_beta).toFixed(2)} · Δf={Number(cal.optimal_carrier_detuning_mhz).toFixed(1)} MHz · F_1Q={(Number(noise.avg_gate_fidelity_1q) * 100).toFixed(3)}%</div>
            {cz2q && (
              <div>6-Lvl CZ: F_2Q={(Number(cz2q.cz_gate_fidelity) * 100).toFixed(3)}% · p_leak2Q={Number(cz2q.p_leakage_2q).toExponential(2)} · Δφ_ZZ={Number(cz2q.zz_phase_error_rad).toExponential(2)} rad</div>
            )}
            {iqRo && (
              <div>Readout I/Q: SNR={Number(iqRo.snr).toFixed(2)} · F_RO={(Number(iqRo.assignment_fidelity) * 100).toFixed(2)}% · P(0|1)={Number(iqRo.p_m0_given_1).toExponential(2)}</div>
            )}
            <div>p_2Q={Number(noise.p_2q_total).toExponential(2)} · p_erase={Number(noise.p_erasure).toExponential(2)} · T2*={Number(cal.ramsey_t2_star_us).toFixed(1)} µs</div>
          </div>

          <div style={{ fontSize: 10, fontFamily: 'monospace', color: '#dbeafe', marginBottom: 6 }}>
            <div style={{ color: '#a78bfa', fontWeight: 600 }}>2. Circuit-Level Multi-Round DEM QEC</div>
            <div>ε_L/cycle={Number(dem.logical_error_per_cycle).toExponential(2)} (95% CI [{Number(dem.wilson_95_low).toExponential(1)}, {Number(dem.wilson_95_high).toExponential(1)}])</div>
            <div>Patch: {String(dem.physical_qubits_patch)} phys → {String(dem.logical_qubits_patch)} log · Decoder latency: {Number(dem.estimated_decoder_latency_ns).toFixed(0)} ns</div>
          </div>

          <div
            style={{
              padding: 6,
              borderRadius: 4,
              fontSize: 10,
              fontFamily: 'monospace',
              background: fp.feasible ? 'rgba(16,185,129,0.12)' : 'rgba(239,68,68,0.15)',
              border: `1px solid ${fp.feasible ? '#10b981' : '#ef4444'}`,
              color: fp.feasible ? '#a7f3d0' : '#fca5a5',
            }}
          >
            <div style={{ fontWeight: 600 }}>
              3. FT Architecture &amp; Cryostat Bridge: {fp.feasible ? 'FEASIBLE' : 'FAIL-CLOSED REFUSED'}
            </div>
            {fp.feasible ? (
              <>
                <div>Code d={String(fp.surface_code_distance)} · Total Physical Qubits: <b>{Number(fp.total_physical_qubits).toLocaleString()}</b></div>
                <div>Data+Route: {Number(fp.data_and_routing_physical_qubits).toLocaleString()} · Magic Factories: {Number(fp.factory_physical_qubits).toLocaleString()}</div>
                {cult && (
                  <div>
                    Cultivation d_c={String(cult.cultivation_distance)} · 8T→CCZ: {cult.uses_8t_to_ccz_distillation ? 'YES' : 'Direct'} · ε_CCZ={Number(cult.ccz_output_infidelity).toExponential(2)}
                  </div>
                )}
                <div>Runtime: {(Number(fp.estimated_runtime_s) * 1e3).toFixed(2)} ms · MXC Load: {Number(fp.total_mxc_heat_load_mw).toFixed(2)} mW · Cryostats: {String(fp.cryostats_required)}</div>
              </>
            ) : (
              <div>{String(fp.refusal_reason ?? 'Above fault-tolerant threshold')}</div>
            )}
          </div>
        </div>
      )}
    </div>
  );
}