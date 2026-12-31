import React, { useMemo, useState } from 'react';
import { kernelClient } from '../../desktop/kernelClient.js';
import type { LiveResponse } from '../../desktop/contracts.js';
import {
  HAMILTONIAN_PRESETS,
  QPU_PHYSICAL_PRESETS,
  validateHamiltonianDraft,
  validateQpuDesignDraft,
  type ArbitraryHamiltonianDraft,
  type PauliTermDraft,
  type QpuPhysicalDraft,
} from '../../bays/quantum/qpuDesignAndTopologyModel.mjs';

interface HamiltonianReportData {
  nQubits: number;
  hilbertDim: number;
  durationNs: number;
  steps: number;
  normFinal: number;
  energyExpectationGhz: number;
  zExpectations: number[];
  probabilities: number[];
  traceTimesNs: number[];
  traceP0: number[];
}

interface PerQubitCollisionData {
  qubitId: string;
  xMm: number;
  yMm: number;
  nominalFreqGhz: number;
  collisionRate: number;
  dominantNeighbor: string | null;
}

interface QpuYieldSignoffData {
  physicsBuildSuccess: {
    validationTier: string;
    predictedBuildSuccessPct: number;
    wilson95LowerPct: number;
    wilson95UpperPct: number;
    totalTrials?: number;
    unmodeledRiskDisclosures?: string[];
    quantumYieldAttribution?: {
      logicalSurvivalPct: number;
      collisionFreeYieldPct: number;
      pPhys: number;
      pTh: number;
      mxcQuenched: boolean;
      qualificationStatus: string;
      perQubitCollisions: PerQubitCollisionData[];
    };
  };
}

interface QpuPhysicalReportData {
  qubitId: string;
  cSigmaFf: number;
  ecMhz: number;
  ejGhz: number;
  ejOverEc: number;
  f01Ghz: number;
  anharmonicityMhz: number;
  fResonatorGhz: number;
  detuningGhz: number;
  couplingGMhz: number;
  dispersiveChiMhz: number;
  purcellT1Us: number;
  zzCrosstalkKhz: number;
  thermalPhotonsMxc: number;
  mxcTotalHeatLoadUw: number;
  mxcMarginUw: number;
  transmonRegimeOk: boolean;
  cryoBudgetOk: boolean;
  signoffPassed: boolean;
  warnings: string[];
}

const inputStyle: React.CSSProperties = {
  background: '#0c1118',
  color: '#dce8f5',
  border: '1px solid #2b3a4d',
  borderRadius: 4,
  padding: '3px 5px',
  fontSize: 11,
  fontFamily: 'monospace',
};

const btnStyle: React.CSSProperties = {
  background: '#172334',
  color: '#dce8f5',
  border: '1px solid #355070',
  borderRadius: 4,
  padding: '4px 8px',
  fontSize: 11,
  cursor: 'pointer',
};

const runBtnStyle: React.CSSProperties = {
  ...btnStyle,
  background: '#1b4965',
  borderColor: '#62b6cb',
  fontWeight: 600,
};

function cloneObj<T>(v: T): T {
  return JSON.parse(JSON.stringify(v)) as T;
}

export function PhysicalQpuAndHamiltonianPanel({
  mode,
}: {
  mode: 'qpu_design' | 'hamiltonian';
}): React.ReactElement {
  // --- Physical QPU Layout + EM + Cryo state ---
  const [qpuPresetId, setQpuPresetId] = useState<string>('si_transmon_16line');
  const [qpuDraft, setQpuDraft] = useState<QpuPhysicalDraft>(() =>
    cloneObj(QPU_PHYSICAL_PRESETS.si_transmon_16line.request),
  );
  const [qpuBusy, setQpuBusy] = useState(false);
  const [qpuErr, setQpuErr] = useState<string | null>(null);
  const [qpuResp, setQpuResp] = useState<LiveResponse | null>(null);
  const [yieldSigmaRnPct, setYieldSigmaRnPct] = useState<number>(1.5);
  const [yieldBusy, setYieldBusy] = useState(false);
  const [yieldResp, setYieldResp] = useState<LiveResponse | null>(null);

  // --- Arbitrary Pauli-String Hamiltonian state ---
  const [hamPresetId, setHamPresetId] = useState<string>('heisenberg_2q');
  const [hamDraft, setHamDraft] = useState<ArbitraryHamiltonianDraft>(() =>
    cloneObj(HAMILTONIAN_PRESETS.heisenberg_2q.request),
  );
  const [hamBusy, setHamBusy] = useState(false);
  const [hamErr, setHamErr] = useState<string | null>(null);
  const [hamResp, setHamResp] = useState<LiveResponse | null>(null);

  const qpuReport = useMemo<QpuPhysicalReportData | null>(() => {
    if (!qpuResp?.admitted || !qpuResp.data) return null;
    return qpuResp.data as unknown as QpuPhysicalReportData;
  }, [qpuResp]);

  const yieldReport = useMemo<QpuYieldSignoffData | null>(() => {
    if (!yieldResp?.admitted || !yieldResp.data) return null;
    return yieldResp.data as unknown as QpuYieldSignoffData;
  }, [yieldResp]);

  const runQpuYield = async () => {
    setYieldBusy(true);
    setQpuErr(null);
    try {
      const resp = await kernelClient.dispatch('quantum', {
        kind: 'qpuYieldSignoff',
        sigmaRn: yieldSigmaRnPct / 100,
        nTrials: 200,
        seed: 7401,
      });
      setYieldResp(resp);
      if (!resp.admitted) setQpuErr(resp.reason ?? 'QPU yield signoff refused fail-closed');
    } catch (e) {
      setQpuErr(e instanceof Error ? e.message : String(e));
    } finally {
      setYieldBusy(false);
    }
  };

  const hamReport = useMemo<HamiltonianReportData | null>(() => {
    if (!hamResp?.admitted || !hamResp.data) return null;
    return hamResp.data as unknown as HamiltonianReportData;
  }, [hamResp]);

  const selectQpuPreset = (id: string) => {
    const p = QPU_PHYSICAL_PRESETS[id];
    if (!p) return;
    setQpuPresetId(id);
    setQpuDraft(cloneObj(p.request));
    setQpuErr(null);
  };

  const runQpu = async () => {
    setQpuErr(null);
    const check = validateQpuDesignDraft(qpuDraft);
    if (!check.valid) {
      setQpuErr(`Fail-closed validation: ${check.errors.join(' | ')}`);
      return;
    }
    setQpuBusy(true);
    try {
      const resp = await kernelClient.dispatch('quantum', {
        kind: 'qpuDesignSim',
        ...qpuDraft,
      });
      setQpuResp(resp);
      if (!resp.admitted) setQpuErr(resp.reason ?? 'Physical QPU design refused fail-closed');
    } catch (e) {
      setQpuErr(e instanceof Error ? e.message : String(e));
    } finally {
      setQpuBusy(false);
    }
  };

  const selectHamPreset = (id: string) => {
    const p = HAMILTONIAN_PRESETS[id];
    if (!p) return;
    setHamPresetId(id);
    setHamDraft(cloneObj(p.request));
    setHamErr(null);
  };

  const runHam = async () => {
    setHamErr(null);
    const check = validateHamiltonianDraft(hamDraft);
    if (!check.valid) {
      setHamErr(`Fail-closed validation: ${check.errors.join(' | ')}`);
      return;
    }
    setHamBusy(true);
    try {
      const resp = await kernelClient.dispatch('quantum', {
        kind: 'arbitraryHamiltonianSim',
        ...hamDraft,
      });
      setHamResp(resp);
      if (!resp.admitted) setHamErr(resp.reason ?? 'Arbitrary Hamiltonian refused fail-closed');
    } catch (e) {
      setHamErr(e instanceof Error ? e.message : String(e));
    } finally {
      setHamBusy(false);
    }
  };

  if (mode === 'qpu_design') {
    const t = qpuDraft.transmon;
    const r = qpuDraft.resonator;
    const c = qpuDraft.cryo;
    const padVisW = Math.min(80, Math.max(24, t.padWUm / 8));
    const padVisH = Math.min(48, Math.max(16, t.padHUm / 6));
    const gapVis = Math.min(28, Math.max(6, t.padGapUm / 3));

    return (
      <div data-testid="wave9-qpu-design-panel" style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
        <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6, alignItems: 'center' }}>
          <select
            data-testid="wave9-qpu-preset"
            value={qpuPresetId}
            onChange={(e) => selectQpuPreset(e.target.value)}
            style={{ ...inputStyle, flex: 1, minWidth: 160 }}
          >
            {Object.values(QPU_PHYSICAL_PRESETS).map((p) => (
              <option key={p.id} value={p.id}>
                {p.title}
              </option>
            ))}
          </select>
          <button
            data-testid="wave9-run-qpu-design"
            disabled={qpuBusy}
            onClick={runQpu}
            style={runBtnStyle}
          >
            {qpuBusy ? 'Extracting EM...' : 'Extract EM & Cryo Budget'}
          </button>
          <button
            data-testid="wave9-export-qpu-gdsii"
            disabled={!(qpuResp?.admitted && typeof (qpuResp.data as Record<string, unknown> | null)?.gdsiiHex === 'string')}
            onClick={() => {
              const data = qpuResp?.admitted ? (qpuResp.data as Record<string, unknown> | null) : null;
              const hex = typeof data?.gdsiiHex === 'string' ? data.gdsiiHex : '';
              if (!hex) return;
              const bytes = new Uint8Array(hex.length / 2);
              for (let i = 0; i < bytes.length; i += 1) {
                bytes[i] = Number.parseInt(hex.slice(i * 2, i * 2 + 2), 16);
              }
              const blob = new Blob([bytes], { type: 'application/octet-stream' });
              const url = URL.createObjectURL(blob);
              const a = document.createElement('a');
              a.href = url;
              a.download = `${typeof data?.gdsiiCellName === 'string' ? data.gdsiiCellName : 'QPU_Q0'}.gds`;
              document.body.appendChild(a);
              a.click();
              a.remove();
              URL.revokeObjectURL(url);
            }}
            style={btnStyle}
          >
            Export GDSII (.gds)
          </button>
        </div>

        <div style={{ display: 'grid', gridTemplateColumns: 'repeat(3, minmax(0, 1fr))', gap: 5, fontSize: 10.5 }}>
          <label>
            Pad W (µm)
            <input
              type="number"
              value={t.padWUm}
              onChange={(e) => setQpuDraft({ ...qpuDraft, transmon: { ...t, padWUm: Number(e.target.value) } })}
              style={{ ...inputStyle, width: '100%' }}
            />
          </label>
          <label>
            Pad H (µm)
            <input
              type="number"
              value={t.padHUm}
              onChange={(e) => setQpuDraft({ ...qpuDraft, transmon: { ...t, padHUm: Number(e.target.value) } })}
              style={{ ...inputStyle, width: '100%' }}
            />
          </label>
          <label>
            JJ Ic (nA)
            <input
              type="number"
              value={t.jjIcNa}
              onChange={(e) => setQpuDraft({ ...qpuDraft, transmon: { ...t, jjIcNa: Number(e.target.value) } })}
              style={{ ...inputStyle, width: '100%' }}
            />
          </label>
          <label>
            CPW L (mm)
            <input
              type="number"
              step="0.1"
              value={r.lengthMm}
              onChange={(e) => setQpuDraft({ ...qpuDraft, resonator: { ...r, lengthMm: Number(e.target.value) } })}
              style={{ ...inputStyle, width: '100%' }}
            />
          </label>
          <label>
            Drive Lines
            <input
              type="number"
              min={1}
              value={c.driveLines}
              onChange={(e) => setQpuDraft({ ...qpuDraft, cryo: { ...c, driveLines: Number(e.target.value) } })}
              style={{ ...inputStyle, width: '100%' }}
            />
          </label>
          <label>
            Atten (dB)
            <input
              type="number"
              value={c.totalAttenuationDb}
              onChange={(e) =>
                setQpuDraft({ ...qpuDraft, cryo: { ...c, totalAttenuationDb: Number(e.target.value) } })
              }
              style={{ ...inputStyle, width: '100%' }}
            />
          </label>
        </div>

        <svg
          viewBox="0 0 260 95"
          style={{ width: '100%', height: 95, background: '#070b10', border: '1px solid #243040', borderRadius: 4 }}
        >
          <rect
            x={70 - padVisW / 2}
            y={47 - gapVis / 2 - padVisH}
            width={padVisW}
            height={padVisH}
            rx={3}
            fill="rgba(56,189,248,0.28)"
            stroke="#38bdf8"
            strokeWidth={1}
          />
          <rect
            x={70 - padVisW / 2}
            y={47 + gapVis / 2}
            width={padVisW}
            height={padVisH}
            rx={3}
            fill="rgba(56,189,248,0.28)"
            stroke="#38bdf8"
            strokeWidth={1}
          />
          <line x1={70} y1={47 - gapVis / 2} x2={70} y2={47 + gapVis / 2} stroke="#fbbf24" strokeWidth={1.6} />
          <line x1={65} y1={43} x2={75} y2={51} stroke="#fbbf24" strokeWidth={1.4} />
          <line x1={75} y1={43} x2={65} y2={51} stroke="#fbbf24" strokeWidth={1.4} />
          <polyline
            points="125,47 145,47 145,22 170,22 170,72 195,72 195,22 220,22 220,47 248,47"
            fill="none"
            stroke="#c084fc"
            strokeWidth={2}
          />
          <text x={70} y={90} textAnchor="middle" fontSize="8.5" fill="#93c5fd" fontFamily="monospace">
            {t.id} (AlOx JJ)
          </text>
          <text x={188} y={90} textAnchor="middle" fontSize="8.5" fill="#d8b4fe" fontFamily="monospace">
            CPW {r.lengthMm}mm ({c.mixingChamberMk} mK)
          </text>
        </svg>

        {qpuErr && (
          <div style={{ padding: 6, borderRadius: 4, background: '#3a161a', border: '1px solid #f85149', color: '#ffd8d5', fontSize: 11 }}>
            {qpuErr}
          </div>
        )}

        {qpuReport && (
          <div style={{ display: 'flex', flexDirection: 'column', gap: 5, fontSize: 10.5, fontFamily: 'monospace' }}>
            <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8 }}>
              <span style={{ color: qpuReport.signoffPassed ? '#7ee787' : '#ff7b72', fontWeight: 700 }}>
                QPU SIGNOFF: {qpuReport.signoffPassed ? 'PASS' : 'FAIL'}
              </span>
              <span style={{ color: '#a5d6ff' }}>f01={qpuReport.f01Ghz.toFixed(3)} GHz</span>
              <span style={{ color: '#a5d6ff' }}>α={qpuReport.anharmonicityMhz.toFixed(1)} MHz</span>
              <span style={{ color: '#a5d6ff' }}>EJ/EC={qpuReport.ejOverEc.toFixed(1)}</span>
            </div>
            <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8, color: '#cbd5e1' }}>
              <span>CΣ={qpuReport.cSigmaFf.toFixed(1)} fF</span>
              <span>f_r={qpuReport.fResonatorGhz.toFixed(3)} GHz</span>
              <span>g={qpuReport.couplingGMhz.toFixed(1)} MHz</span>
              <span>χ={qpuReport.dispersiveChiMhz.toFixed(2)} MHz</span>
              <span>T1_P={qpuReport.purcellT1Us.toFixed(1)} µs</span>
              <span>ZZ={qpuReport.zzCrosstalkKhz.toFixed(1)} kHz</span>
            </div>
            <div style={{ color: qpuReport.cryoBudgetOk ? '#7ee787' : '#ff7b72' }}>
              MXC Load: {qpuReport.mxcTotalHeatLoadUw.toFixed(2)} µW · Margin: {qpuReport.mxcMarginUw.toFixed(2)} µW ·
              n_th={qpuReport.thermalPhotonsMxc.toExponential(2)}
            </div>
            {qpuReport.warnings.length > 0 && (
              <div style={{ color: '#fca5a5' }}>Warnings: {qpuReport.warnings.join(' | ')}</div>
            )}
          </div>
        )}

        <div style={{ borderTop: '1px solid #243040', paddingTop: 6, display: 'flex', flexDirection: 'column', gap: 5 }}>
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6, alignItems: 'center', fontSize: 10.5 }}>
            <span style={{ color: '#93c5fd', fontWeight: 600 }}>Cryo-EM-JJ Yield Signoff</span>
            <label style={{ color: '#cbd5e1' }}>
              σ(Rₙ)/Rₙ %{' '}
              <input
                data-testid="v3-074-sigma-rn"
                type="number"
                step="0.5"
                min={0}
                max={10}
                value={yieldSigmaRnPct}
                onChange={(e) => setYieldSigmaRnPct(Number(e.target.value))}
                style={{ ...inputStyle, width: 52 }}
              />
            </label>
            <button
              data-testid="v3-074-run-qpu-yield"
              disabled={yieldBusy}
              onClick={() => void runQpuYield()}
              style={runBtnStyle}
            >
              {yieldBusy ? 'Running MC...' : 'Run QPU Yield'}
            </button>
          </div>
          {yieldReport?.physicsBuildSuccess.quantumYieldAttribution && (
            <div data-testid="v3-074-qpu-yield-summary" style={{ fontSize: 10, fontFamily: 'monospace', display: 'flex', flexDirection: 'column', gap: 4 }}>
              <div data-testid="build-success-epistemic-bundle" style={{ display: 'flex', flexWrap: 'wrap', gap: 8, color: '#a5d6ff' }}>
                <span style={{ color: '#fbbf24', fontWeight: 700 }}>
                  {yieldReport.physicsBuildSuccess.quantumYieldAttribution.qualificationStatus}
                </span>
                <span>
                  Yield={yieldReport.physicsBuildSuccess.predictedBuildSuccessPct.toFixed(1)}% [Wilson 95%{' '}
                  {yieldReport.physicsBuildSuccess.wilson95LowerPct.toFixed(1)}%,{' '}
                  {yieldReport.physicsBuildSuccess.wilson95UpperPct.toFixed(1)}%] · n={yieldReport.physicsBuildSuccess.totalTrials ?? 1} ·{' '}
                  {yieldReport.physicsBuildSuccess.validationTier} ·{' '}
                  {yieldReport.physicsBuildSuccess.unmodeledRiskDisclosures?.length ?? 2} unmodeled risk(s)
                </span>
                <span>
                  LogicalSurv={yieldReport.physicsBuildSuccess.quantumYieldAttribution.logicalSurvivalPct.toFixed(1)}%
                </span>
                {yieldReport.physicsBuildSuccess.quantumYieldAttribution.mxcQuenched && (
                  <span style={{ color: '#ff7b72', fontWeight: 700 }}>MXC QUENCH</span>
                )}
              </div>
              <div style={{ display: 'grid', gridTemplateColumns: 'repeat(3, minmax(0, 1fr))', gap: 3 }}>
                {yieldReport.physicsBuildSuccess.quantumYieldAttribution.perQubitCollisions.map((q) => (
                  <div
                    key={q.qubitId}
                    title={`(${q.xMm.toFixed(1)}, ${q.yMm.toFixed(1)}) mm · ${q.nominalFreqGhz.toFixed(2)} GHz`}
                    style={{
                      padding: '2px 4px',
                      borderRadius: 3,
                      border: '1px solid #243040',
                      background: q.collisionRate > 0.25 ? '#3a161a' : q.collisionRate > 0.05 ? '#332b12' : '#0d2219',
                      color: q.collisionRate > 0.25 ? '#fca5a5' : q.collisionRate > 0.05 ? '#fde68a' : '#86efac',
                    }}
                  >
                    {q.qubitId}: {(q.collisionRate * 100).toFixed(1)}%
                    {q.dominantNeighbor ? ` →${q.dominantNeighbor}` : ''}
                  </div>
                ))}
              </div>
            </div>
          )}
        </div>
      </div>
    );
  }

  // --- Mode: Arbitrary Pauli-String Hamiltonian Solver ---
  const tracePts =
    hamReport && hamReport.traceTimesNs.length > 1
      ? hamReport.traceTimesNs
          .map((t, i) => {
            const x = 10 + (t / Math.max(1e-9, hamReport.durationNs)) * 240;
            const y = 78 - (hamReport.traceP0[i] ?? 0) * 68;
            return `${x.toFixed(1)},${y.toFixed(1)}`;
          })
          .join(' ')
      : '';

  return (
    <div data-testid="wave9-hamiltonian-panel" style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
      <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6, alignItems: 'center' }}>
        <select
          data-testid="wave9-ham-preset"
          value={hamPresetId}
          onChange={(e) => selectHamPreset(e.target.value)}
          style={{ ...inputStyle, flex: 1, minWidth: 160 }}
        >
          {Object.values(HAMILTONIAN_PRESETS).map((p) => (
            <option key={p.id} value={p.id}>
              {p.title}
            </option>
          ))}
        </select>
        <button
          data-testid="wave9-run-hamiltonian"
          disabled={hamBusy}
          onClick={runHam}
          style={runBtnStyle}
        >
          {hamBusy ? 'Evolving RK4...' : 'Evolve Hamiltonian'}
        </button>
      </div>

      <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6, fontSize: 10.5, alignItems: 'center' }}>
        <label>
          Qubits:{' '}
          <input
            type="number"
            min={1}
            max={4}
            value={hamDraft.nQubits}
            onChange={(e) => setHamDraft({ ...hamDraft, nQubits: Number(e.target.value) })}
            style={{ ...inputStyle, width: 42 }}
          />
        </label>
        <label>
          T (ns):{' '}
          <input
            type="number"
            step="0.5"
            value={hamDraft.durationNs}
            onChange={(e) => setHamDraft({ ...hamDraft, durationNs: Number(e.target.value) })}
            style={{ ...inputStyle, width: 56 }}
          />
        </label>
        <label>
          Steps:{' '}
          <input
            type="number"
            min={10}
            max={4000}
            value={hamDraft.steps}
            onChange={(e) => setHamDraft({ ...hamDraft, steps: Number(e.target.value) })}
            style={{ ...inputStyle, width: 58 }}
          />
        </label>
        <button
          onClick={() => {
            const added: PauliTermDraft = { coeffGhz: 0.01, pauli: 'Z'.repeat(Math.max(1, hamDraft.nQubits)) };
            setHamDraft({ ...hamDraft, terms: [...hamDraft.terms, added] });
          }}
          style={btnStyle}
        >
          + Term
        </button>
      </div>

      <div style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
        {hamDraft.terms.map((term, idx) => (
          <div key={idx} style={{ display: 'flex', gap: 5, alignItems: 'center' }}>
            <input
              type="number"
              step="0.005"
              value={term.coeffGhz}
              onChange={(e) => {
                const terms = hamDraft.terms.map((it, i) =>
                  i === idx ? { ...it, coeffGhz: Number(e.target.value) } : it,
                );
                setHamDraft({ ...hamDraft, terms });
              }}
              style={{ ...inputStyle, width: 76 }}
            />
            <span style={{ fontSize: 10.5, color: '#94a3b8' }}>GHz ·</span>
            <input
              value={term.pauli}
              onChange={(e) => {
                const terms = hamDraft.terms.map((it, i) =>
                  i === idx ? { ...it, pauli: e.target.value.toUpperCase() } : it,
                );
                setHamDraft({ ...hamDraft, terms });
              }}
              style={{ ...inputStyle, width: 72 }}
            />
            {hamDraft.terms.length > 1 && (
              <button
                onClick={() => setHamDraft({ ...hamDraft, terms: hamDraft.terms.filter((_, i) => i !== idx) })}
                style={btnStyle}
              >
                ×
              </button>
            )}
          </div>
        ))}
      </div>

      {hamErr && (
        <div style={{ padding: 6, borderRadius: 4, background: '#3a161a', border: '1px solid #f85149', color: '#ffd8d5', fontSize: 11 }}>
          {hamErr}
        </div>
      )}

      {hamReport && (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 6, fontSize: 10.5, fontFamily: 'monospace' }}>
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8, color: '#a5d6ff' }}>
            <span>Norm={hamReport.normFinal.toFixed(6)}</span>
            <span>⟨H⟩={hamReport.energyExpectationGhz.toFixed(4)} GHz</span>
            <span>⟨Z⟩=[{hamReport.zExpectations.map((z) => z.toFixed(3)).join(', ')}]</span>
          </div>
          {tracePts && (
            <svg
              viewBox="0 0 260 88"
              style={{ width: '100%', height: 88, background: '#070b10', border: '1px solid #243040', borderRadius: 4 }}
            >
              <line x1={10} y1={78} x2={250} y2={78} stroke="#334155" strokeWidth={1} />
              <polyline points={tracePts} fill="none" stroke="#38bdf8" strokeWidth={1.8} />
              <text x={14} y={14} fontSize="8.5" fill="#93c5fd" fontFamily="monospace">
                P(|0…0⟩)(t) over 0..{hamReport.durationNs} ns
              </text>
            </svg>
          )}
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 5 }}>
            {hamReport.probabilities.map((prob, idx) => (
              <span
                key={idx}
                style={{
                  padding: '2px 5px',
                  borderRadius: 3,
                  background: prob > 0.05 ? '#12263a' : '#0c1118',
                  border: '1px solid #243040',
                  color: prob > 0.05 ? '#7ee787' : '#8da2ba',
                }}
              >
                |{idx.toString(2).padStart(hamReport.nQubits, '0')}⟩={prob.toFixed(3)}
              </span>
            ))}
          </div>
        </div>
      )}
    </div>
  );
}