import React, { useState } from 'react';
import { kernelClient } from '../../desktop/kernelClient.js';
import type { LiveResponse } from '../../desktop/contracts.js';

interface Props {
  onSyncRigModality?: (rig: 'fridge' | 'mzi' | 'tweezer') => void;
}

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

function btnStyle(active: boolean, accent = 'var(--ep-accent)'): React.CSSProperties {
  return {
    background: active ? 'rgba(56, 189, 248, 0.14)' : 'var(--ep-bg-panel)',
    color: active ? '#e0f2fe' : 'var(--ep-text-secondary)',
    border: `1px solid ${active ? accent : 'var(--ep-border-hairline)'}`,
    borderRadius: 4,
    padding: '4px 6px',
    fontSize: 10,
    fontWeight: active ? 600 : 400,
    cursor: 'pointer',
  };
}

export function QuantumFullStackPanel({ onSyncRigModality }: Props) {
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
  const [wlName, setWlName] = useState<string>('ft_qpu_workload');
  const [logicalQubits, setLogicalQubits] = useState<number>(36);
  const [toffoliEq, setToffoliEq] = useState<number>(1700);
  const [reactionDepth, setReactionDepth] = useState<number>(120);
  const [numFactories, setNumFactories] = useState<number>(2);
  const [fsResp, setFsResp] = useState<LiveResponse | null>(null);
  const [fsBusy, setFsBusy] = useState<boolean>(false);

  // V3-081 Spacetime QEC Detector-Slice & Lattice-Surgery Inspector State
  const [lsDistance, setLsDistance] = useState<number>(3);
  const [lsBrokenHook, setLsBrokenHook] = useState<boolean>(false);
  const [lsSliceT, setLsSliceT] = useState<number>(1);
  const [lsSceneResp, setLsSceneResp] = useState<LiveResponse | null>(null);
  const [lsCompResp, setLsCompResp] = useState<LiveResponse | null>(null);
  const [lsBusy, setLsBusy] = useState<boolean>(false);

  const runLatticeSurgeryInspector = async () => {
    setLsBusy(true);
    try {
      const [sceneResp, compResp] = await Promise.all([
        kernelClient.dispatch('quantum', {
          kind: 'quantumLatticeSurgery',
          mode: 'spacetime_scene',
          distance: lsDistance,
          rounds: lsDistance,
          brokenHookSchedule: lsBrokenHook,
        }),
        kernelClient.dispatch('quantum', {
          kind: 'quantumLatticeSurgery',
          mode: 'cnot_t_compile',
          distance: lsDistance,
        }),
      ]);
      setLsSceneResp(sceneResp);
      setLsCompResp(compResp);
      setLsSliceT(1);
    } finally {
      setLsBusy(false);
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
                <div>Data+Route: {Number(fp.data_and_routing_physical_qubits).toLocaleString()} · Magic-State Factories: {Number(fp.factory_physical_qubits).toLocaleString()}</div>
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

      {/* Interactive Spacetime QEC Detector-Slice & Lattice-Surgery Volume Inspector */}
      <div style={cardStyle} data-testid="quantum-spacetime-surgery-inspector">
        <div style={{ fontSize: 11, fontWeight: 600, color: '#e2effc', marginBottom: 6 }}>
          Spacetime QEC Error-Chain &amp; Lattice-Surgery Volume Inspector
        </div>
        <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 6, marginBottom: 6 }}>
          <label style={{ fontSize: 10, color: '#9bb3cc' }}>
            Code Distance d
            <select style={inputStyle} value={lsDistance} onChange={(e) => setLsDistance(Number(e.target.value))}>
              <option value={3}>d = 3</option>
              <option value={5}>d = 5</option>
            </select>
          </label>
          <label style={{ fontSize: 10, color: '#9bb3cc' }}>
            CX Schedule
            <select
              style={inputStyle}
              value={lsBrokenHook ? 'broken' : 'valid'}
              onChange={(e) => setLsBrokenHook(e.target.value === 'broken')}
            >
              <option value="valid">Valid N/Z (Full d)</option>
              <option value="broken">Broken Hook (d − 1)</option>
            </select>
          </label>
        </div>
        <button
          data-testid="spacetime-surgery-run-btn"
          style={{ ...btnStyle(true, '#6366f1'), width: '100%', padding: '5px 8px', fontSize: 11, marginBottom: 6 }}
          disabled={lsBusy}
          onClick={() => void runLatticeSurgeryInspector()}
        >
          {lsBusy ? 'Verifying Distance & Compiling Surgery...' : 'Inspect Spacetime Slice & Compile CNOT+T Surgery'}
        </button>

        {(() => {
          const scene = (lsSceneResp?.admitted ? lsSceneResp.data : null) as {
            codeName?: string;
            effectiveDistance?: number;
            hookErrorDetected?: boolean;
            detectors?: Array<{ id: number; x: number; y: number; t: number; lit: boolean }>;
            errorEdges?: Array<{ id: number; u: number; v: number | null; isHookError: boolean; coord: number[] }>;
            slices?: Array<{ t: number; numDetectors: number; numLit: number; numHookEdges: number }>;
          } | null;
          const comp = (lsCompResp?.admitted ? lsCompResp.data : null) as {
            qPatches?: number;
            tCycles?: number;
            spacetimeVolumePatchCycles?: number;
            spacetimeVolumeD3Blocks?: number;
            routingCollisions?: number;
            stabilizerFlowValid?: boolean;
          } | null;
          if (!scene && !comp) return null;
          const maxSlice = scene?.slices?.length ? scene.slices[scene.slices.length - 1].t : 1;
          const clampedT = Math.min(lsSliceT, maxSlice);
          const sliceDets = (scene?.detectors ?? []).filter((d) => Math.round(d.t) === clampedT);
          const detById = new Map((scene?.detectors ?? []).map((d) => [d.id, d]));
          const sliceEdges = (scene?.errorEdges ?? []).filter((e) => Math.round(e.coord[2] ?? 0) === clampedT);
          const scale = 30;
          const pad = 28;
          const svgSize = pad * 2 + lsDistance * scale;

          return (
            <div style={{ fontSize: 10, fontFamily: 'monospace', color: '#dbeafe' }}>
              {scene && (
                <div style={{ marginBottom: 6 }}>
                  <div style={{ color: scene.hookErrorDetected ? '#fca5a5' : '#86efac', fontWeight: 600 }}>
                    {scene.hookErrorDetected
                      ? `HOOK ERROR DETECTED: d_eff=${scene.effectiveDistance} < ${lsDistance}`
                      : `Schedule Verified: d_eff=${scene.effectiveDistance} == ${lsDistance}`}
                  </div>
                  <label style={{ display: 'block', marginTop: 4, color: '#9bb3cc' }}>
                    Time Slice t = {clampedT} ({sliceDets.length} detectors)
                    <input
                      type="range"
                      min={0}
                      max={Math.max(1, maxSlice)}
                      value={clampedT}
                      onChange={(e) => setLsSliceT(Number(e.target.value))}
                      style={{ width: '100%' }}
                    />
                  </label>
                  <svg
                    width="100%"
                    viewBox={`0 0 ${svgSize} ${svgSize}`}
                    style={{ background: '#080c12', border: '1px solid #253345', borderRadius: 4, marginTop: 4 }}
                  >
                    {sliceEdges.map((edge) => {
                      const u = detById.get(edge.u);
                      const v = edge.v !== null ? detById.get(edge.v) : null;
                      if (!u || !v) return null;
                      return (
                        <line
                          key={edge.id}
                          x1={pad + (u.x + 0.5) * scale}
                          y1={pad + (u.y + 0.5) * scale}
                          x2={pad + (v.x + 0.5) * scale}
                          y2={pad + (v.y + 0.5) * scale}
                          stroke={edge.isHookError ? '#ef4444' : '#334155'}
                          strokeWidth={edge.isHookError ? 3 : 1}
                        />
                      );
                    })}
                    {sliceDets.map((d) => (
                      <circle
                        key={d.id}
                        cx={pad + (d.x + 0.5) * scale}
                        cy={pad + (d.y + 0.5) * scale}
                        r={d.lit ? 6 : 4}
                        fill={d.lit ? '#f97316' : '#38bdf8'}
                        stroke={d.lit ? '#fef08a' : '#0f172a'}
                        strokeWidth={1.2}
                      />
                    ))}
                  </svg>
                </div>
              )}
              {comp && (
                <div
                  style={{
                    padding: 5,
                    borderRadius: 4,
                    background: comp.stabilizerFlowValid ? 'rgba(99,102,241,0.14)' : 'rgba(239,68,68,0.15)',
                    border: `1px solid ${comp.stabilizerFlowValid ? '#6366f1' : '#ef4444'}`,
                  }}
                >
                  <div>Patches Q={comp.qPatches} · Cycles T={comp.tCycles} · Volume V={comp.spacetimeVolumePatchCycles} ({Number(comp.spacetimeVolumeD3Blocks).toFixed(2)} d³)</div>
                  <div>Collisions: {comp.routingCollisions} · Stabilizer Flow: {comp.stabilizerFlowValid ? 'VALID' : 'FAILED'}</div>
                </div>
              )}
            </div>
          );
        })()}
      </div>
    </div>
  );
}