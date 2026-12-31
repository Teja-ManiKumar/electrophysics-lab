import React, { useEffect, useRef, useState } from 'react';
import { worldRef } from '../../worldRef.js';
import { kernelClient, type KernelStatus, type LiveResponse } from '../../desktop/kernelClient.js';
import {
  quantumClient,
  type MpsProgressUpdate,
  type QuantumModality,
} from '../../physics/quantumClient.js';
import { flashToast, store } from '../../state/store.js';
import { PhysicalQpuAndHamiltonianPanel } from './PhysicalQpuAndHamiltonianPanel.js';
import { QuantumFullStackPanel } from './QuantumFullStackPanel.js';
import { V3QuantumEnginesPanel } from './V3QuantumEnginesPanel.js';

type QuantumStudioTab = 'qasm' | 'hybrid' | 'qec' | 'mps' | 'qpu_design' | 'hamiltonian' | 'fullstack' | 'v3_stack';

const QASM_PRESETS: Record<string, { label: string; qasm: string; seed: number; fidelity: number }> = {
  bell: {
    label: 'Bell (QASM 2.0)',
    seed: 7,
    fidelity: 1.0,
    qasm: [
      'OPENQASM 2.0;',
      'qreg q[2];',
      'creg c[2];',
      'h q[0];',
      'cx q[0], q[1];',
      'measure q[0] -> c[0];',
      'measure q[1] -> c[1];',
    ].join('\n'),
  },
  ghz: {
    label: 'GHZ-3 (QASM 2.0)',
    seed: 13,
    fidelity: 1.0,
    qasm: [
      'OPENQASM 2.0;',
      'qreg q[3];',
      'creg c[3];',
      'h q[0];',
      'cx q[0], q[1];',
      'cx q[1], q[2];',
      'measure q[0] -> c[0];',
      'measure q[1] -> c[1];',
      'measure q[2] -> c[2];',
    ].join('\n'),
  },
  drag: {
    label: 'DRAG π-Pulse (QASM 3.0)',
    seed: 11,
    fidelity: 0.99,
    qasm: [
      'OPENQASM 3.0;',
      'qubit[1] q;',
      'bit[1] c;',
      'pulse { drag q[0], 20.0, 5.0, 0.25, 25.0; }',
      'c[0] = measure q[0];',
    ].join('\n'),
  },
  refuse7q: {
    label: 'Dense 7q Refusal',
    seed: 7,
    fidelity: 0.99,
    qasm: ['OPENQASM 2.0;', 'qreg q[7];', 'creg c[7];', 'h q[0];'].join('\n'),
  },
  malformed: {
    label: 'Malformed QASM',
    seed: 7,
    fidelity: 0.99,
    qasm: ['OPENQASM 2.0;', 'qreg q[2];', 'bogus_gate q[0];'].join('\n'),
  },
};

const panelBox: React.CSSProperties = {
  background: 'var(--ep-bg-elevated)',
  border: '1px solid var(--ep-border-hairline)',
  borderRadius: 'var(--ep-radius-md)',
  padding: 10,
  marginBottom: 12,
  fontFamily: 'var(--ep-font-sans)',
};

const labelStyle: React.CSSProperties = {
  color: 'var(--ep-text-secondary)',
  fontSize: 10,
  fontWeight: 600,
  letterSpacing: '0.06em',
  marginBottom: 6,
  fontFamily: 'var(--ep-font-sans)',
};

const smallBtn = (active: boolean, _color = '#38bdf8'): React.CSSProperties => ({
  background: active ? 'rgba(56, 189, 248, 0.14)' : 'var(--ep-bg-panel)',
  color: active ? '#e0f2fe' : 'var(--ep-text-secondary)',
  border: active ? '1px solid rgba(56, 189, 248, 0.55)' : '1px solid var(--ep-border-hairline)',
  borderRadius: 'var(--ep-radius-sm)',
  padding: '4px 7px',
  fontSize: 10.5,
  fontFamily: 'var(--ep-font-sans)',
  fontWeight: active ? 600 : 500,
  cursor: 'pointer',
});

const inputStyle: React.CSSProperties = {
  background: 'var(--ep-bg-input)',
  color: 'var(--ep-text-primary)',
  border: '1px solid var(--ep-border-strong)',
  borderRadius: 'var(--ep-radius-sm)',
  padding: '3px 6px',
  fontSize: 11,
  fontFamily: 'var(--ep-font-mono)',
  fontVariantNumeric: 'tabular-nums',
  width: 68,
};

function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return '0 B';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MiB`;
}

export function QuantumStudio() {
  const savedQ = store.get().studioConfigs?.quantum;
  const [tab, setTab] = useState<QuantumStudioTab>(savedQ?.tab ?? 'qasm');
  const [modality, setModality] = useState<QuantumModality>(store.get().bay1Mode ?? savedQ?.modality ?? 'fridge');
  const [kernelStatus, setKernelStatus] = useState<KernelStatus>(() => kernelClient.getStatus());

  // Tab 1: OpenQASM 2/3 + DRAG IDE
  const [qasmPreset, setQasmPreset] = useState<string>(savedQ?.qasmPreset ?? 'bell');
  const [qasmSource, setQasmSource] = useState<string>(savedQ?.qasmSource ?? QASM_PRESETS.bell.qasm);
  const [qasmSeed, setQasmSeed] = useState<number>(savedQ?.qasmSeed ?? 7);
  const [qasmFidelity, setQasmFidelity] = useState<number>(savedQ?.qasmFidelity ?? 1.0);
  const [qasmResp, setQasmResp] = useState<LiveResponse | null>(null);
  const [qasmBusy, setQasmBusy] = useState<boolean>(false);

  // Tab 2: Hybrid RV32IM Feedback
  const [hybridProgram, setHybridProgram] = useState<'feedback' | 'bell' | 'ghz'>(savedQ?.hybridProgram ?? 'feedback');
  const [hybridQubits, setHybridQubits] = useState<number>(savedQ?.hybridQubits ?? 2);
  const [hybridClockMhz, setHybridClockMhz] = useState<number>(savedQ?.hybridClockMhz ?? 500);
  const [hybridDriveUw, setHybridDriveUw] = useState<number>(savedQ?.hybridDriveUw ?? 1.0);
  const [hybridSeed, setHybridSeed] = useState<number>(savedQ?.hybridSeed ?? 0);
  const [hybridResp, setHybridResp] = useState<LiveResponse | null>(null);
  const [hybridBusy, setHybridBusy] = useState<boolean>(false);

  // Tab 3: 500-Qubit Surface-Code QEC
  const [qecDistance, setQecDistance] = useState<number>(savedQ?.qecDistance ?? 5);
  const [qecFrameQubits, setQecFrameQubits] = useState<number>(savedQ?.qecFrameQubits ?? 500);
  const [qecDecoder, setQecDecoder] = useState<'mwpm' | 'union_find' | 'lookup'>(savedQ?.qecDecoder ?? 'mwpm');
  const [qecP, setQecP] = useState<number>(savedQ?.qecP ?? 0.02);
  const [qecTrials, setQecTrials] = useState<number>(savedQ?.qecTrials ?? 64);
  const [qecSeed, setQecSeed] = useState<number>(savedQ?.qecSeed ?? 7);
  const [qecResp, setQecResp] = useState<LiveResponse | null>(null);
  const [qecBusy, setQecBusy] = useState<boolean>(false);

  // Tab 4: Offline MPS
  const [mpsQubits, setMpsQubits] = useState<number>(savedQ?.mpsQubits ?? 20);
  const [mpsChiMax, setMpsChiMax] = useState<number>(savedQ?.mpsChiMax ?? 4);
  const [mpsCircuit, setMpsCircuit] = useState<'ghz' | 'random' | 'product'>(savedQ?.mpsCircuit ?? 'ghz');
  const [mpsLayers, setMpsLayers] = useState<number>(savedQ?.mpsLayers ?? 2);
  const [mpsSeed, setMpsSeed] = useState<number>(savedQ?.mpsSeed ?? 7);
  const qOpenedSeqRef = useRef<number>(store.get().projectStatus?.seq ?? 0);
  useEffect(() => {
    const nextCfg = {
      tab, modality, qasmPreset, qasmSource, qasmSeed, qasmFidelity,
      hybridProgram, hybridQubits, hybridClockMhz, hybridDriveUw, hybridSeed,
      qecDistance, qecFrameQubits, qecDecoder, qecP, qecTrials, qecSeed,
      mpsQubits, mpsChiMax, mpsCircuit, mpsLayers, mpsSeed,
    };
    const cur = store.get().studioConfigs ?? {};
    if (JSON.stringify(cur.quantum) !== JSON.stringify(nextCfg)) {
      store.set({ studioConfigs: { ...cur, quantum: nextCfg } });
    }
  }, [
    tab, modality, qasmPreset, qasmSource, qasmSeed, qasmFidelity,
    hybridProgram, hybridQubits, hybridClockMhz, hybridDriveUw, hybridSeed,
    qecDistance, qecFrameQubits, qecDecoder, qecP, qecTrials, qecSeed,
    mpsQubits, mpsChiMax, mpsCircuit, mpsLayers, mpsSeed,
  ]);
  useEffect(() => store.subscribe(() => {
    const st = store.get();
    if (st.projectStatus?.kind === 'opened' && st.projectStatus.seq !== qOpenedSeqRef.current) {
      qOpenedSeqRef.current = st.projectStatus.seq;
      const cfg = st.studioConfigs?.quantum;
      if (!cfg) return;
      setTab(cfg.tab);
      setModality(cfg.modality);
      setQasmPreset(cfg.qasmPreset);
      setQasmSource(cfg.qasmSource);
      setQasmSeed(cfg.qasmSeed);
      setQasmFidelity(cfg.qasmFidelity);
      setHybridProgram(cfg.hybridProgram);
      setHybridQubits(cfg.hybridQubits);
      setHybridClockMhz(cfg.hybridClockMhz);
      setHybridDriveUw(cfg.hybridDriveUw);
      setHybridSeed(cfg.hybridSeed);
      setQecDistance(cfg.qecDistance);
      setQecFrameQubits(cfg.qecFrameQubits);
      setQecDecoder(cfg.qecDecoder);
      setQecP(cfg.qecP);
      setQecTrials(cfg.qecTrials);
      setQecSeed(cfg.qecSeed);
      setMpsQubits(cfg.mpsQubits);
      setMpsChiMax(cfg.mpsChiMax);
      setMpsCircuit(cfg.mpsCircuit);
      setMpsLayers(cfg.mpsLayers);
      setMpsSeed(cfg.mpsSeed);
    }
  }), []);
  const [mpsProgress, setMpsProgress] = useState<MpsProgressUpdate | null>(null);
  const [mpsResp, setMpsResp] = useState<LiveResponse | null>(null);
  const [mpsBusy, setMpsBusy] = useState<boolean>(false);

  useEffect(() => kernelClient.subscribe(setKernelStatus), []);

  // Keep QuantumStudio modality pill strictly synchronized with BAY 1 MODE in InspectorPanels.
  useEffect(() => {
    const syncFromStore = () => {
      const m = store.get().bay1Mode;
      setModality((prev) => (prev === m ? prev : m));
    };
    syncFromStore();
    return store.subscribe(syncFromStore);
  }, []);

  const syncModality = (m: QuantumModality) => {
    setModality(m);
    store.set({ bay1Mode: m });
    worldRef.current?.bay1.setMode(m);
  };

  const runQasm = async (override?: { qasm?: string; seed?: number; fidelity?: number }) => {
    setQasmBusy(true);
    try {
      const { response } = await quantumClient.runQasmStudio({
        qasm: override?.qasm ?? qasmSource,
        seed: override?.seed ?? qasmSeed,
        readoutFidelity: override?.fidelity ?? qasmFidelity,
        modality,
      });
      setQasmResp(response);
      if (response.admitted && response.data) {
        const d = response.data;
        worldRef.current?.bay1.applyStudioTelemetry({
          mode: 'qasm',
          requestId: response.requestId,
          provenance: response.provenance.badge,
          blochVectors: d.blochVectors as number[][] | undefined,
          purity: typeof d.purity === 'number' ? d.purity : undefined,
        });
        flashToast(`QASM executed (${String(d.nQubits)}q, seed ${override?.seed ?? qasmSeed})`);
      } else {
        flashToast(`QASM refused: ${response.reason ?? 'unknown'}`);
      }
    } finally {
      setQasmBusy(false);
    }
  };

  const runHybrid = async (override?: {
    program?: 'feedback' | 'bell' | 'ghz';
    seed?: number;
    driveUw?: number;
  }) => {
    setHybridBusy(true);
    try {
      const prog = override?.program ?? hybridProgram;
      const seed = override?.seed ?? hybridSeed;
      const driveUw = override?.driveUw ?? hybridDriveUw;
      const { response } = await quantumClient.runHybridStudio({
        program: prog,
        nQubits: prog === 'ghz' ? Math.max(2, hybridQubits) : 2,
        clockMhz: hybridClockMhz,
        drivePowerW: driveUw * 1e-6,
        seed,
        readoutFidelity: 1.0,
        modality,
      });
      setHybridResp(response);
      if (response.admitted && response.data) {
        const d = response.data;
        worldRef.current?.bay1.applyStudioTelemetry({
          mode: 'hybrid',
          requestId: response.requestId,
          provenance: response.provenance.badge,
          blochVectors: d.blochVectors as number[][] | undefined,
          purity: typeof d.purity === 'number' ? d.purity : undefined,
          stageTempK: typeof d.stageTempK === 'number' ? d.stageTempK : undefined,
        });
        flashToast(`Hybrid RV32IM '${prog}' completed (seed ${seed})`);
      } else {
        flashToast(`Hybrid refused: ${response.reason ?? 'unknown'}`);
      }
    } finally {
      setHybridBusy(false);
    }
  };

  const runQec = async (override?: { distance?: number; nQubits?: number; decoder?: 'mwpm' | 'union_find' | 'lookup' }) => {
    setQecBusy(true);
    try {
      const distance = override?.distance ?? qecDistance;
      const nQubits = override?.nQubits ?? qecFrameQubits;
      const decoder = override?.decoder ?? qecDecoder;
      const { response } = await quantumClient.runQecStudio({
        code: 'rotated_surface',
        distance,
        nQubits,
        decoder,
        p: qecP,
        trials: qecTrials,
        seed: qecSeed,
        modality,
      });
      setQecResp(response);
      if (response.admitted && response.data) {
        const d = response.data;
        const zSyn = Array.isArray(d.zSyndrome) ? (d.zSyndrome as number[]) : [];
        const xSyn = Array.isArray(d.xSyndrome) ? (d.xSyndrome as number[]) : [];
        const pop = zSyn.reduce((a, b) => a + (b ? 1 : 0), 0) + xSyn.reduce((a, b) => a + (b ? 1 : 0), 0);
        worldRef.current?.bay1.applyStudioTelemetry({
          mode: 'qec',
          requestId: response.requestId,
          provenance: response.provenance.badge,
          qecFrameQubits: Number(d.frameQubits ?? nQubits),
          qecSyndromePopcount: pop,
        });
        flashToast(`QEC d=${distance} (${String(d.frameQubits)}q frame) decoded via ${decoder}`);
      } else {
        flashToast(`QEC refused: ${response.reason ?? 'unknown'}`);
      }
    } finally {
      setQecBusy(false);
    }
  };

  const runMps = async (override?: {
    nQubits?: number;
    chiMax?: number;
    circuit?: 'ghz' | 'random' | 'product';
    layers?: number;
    seed?: number;
    stepDelayMs?: number;
  }) => {
    setMpsBusy(true);
    try {
      const nQubits = override?.nQubits ?? mpsQubits;
      const chiMax = override?.chiMax ?? mpsChiMax;
      const circuit = override?.circuit ?? mpsCircuit;
      const layers = override?.layers ?? mpsLayers;
      const seed = override?.seed ?? mpsSeed;
      const { response, cancelled } = await quantumClient.runMpsOffline(
        {
          nQubits,
          chiMax,
          circuit,
          layers,
          seed,
          modality,
          stepDelayMs: override?.stepDelayMs,
        },
        (upd) => setMpsProgress(upd),
      );
      if (!cancelled) {
        setMpsResp(response);
        if (response.admitted && response.data) {
          const d = response.data;
          worldRef.current?.bay1.applyStudioTelemetry({
            mode: 'mps',
            requestId: response.requestId,
            provenance: response.provenance.badge,
            mpsBondMax: Number(d.maxBondDim ?? 1),
            mpsTruncationNorm: Number(d.truncationErrorNorm ?? 0),
          });
          flashToast(`Offline MPS (${nQubits}q, χ=${chiMax}) complete`);
        } else {
          flashToast(`MPS refused: ${response.reason ?? 'unknown'}`);
        }
      } else {
        flashToast('Offline MPS job cancelled');
      }
    } finally {
      setMpsBusy(false);
    }
  };

  const cancelMps = () => {
    if (quantumClient.cancelMps()) {
      setMpsBusy(false);
      setMpsProgress((prev) =>
        prev
          ? { ...prev, status: 'cancelled' }
          : { jobId: 0, status: 'cancelled', completedSteps: 0, totalSteps: mpsLayers, response: null },
      );
    }
  };

  const activeResp =
    tab === 'qasm' ? qasmResp : tab === 'hybrid' ? hybridResp : tab === 'qec' ? qecResp : mpsResp;

  return (
    <div style={panelBox} data-testid="quantum-studio">
      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 6 }}>
        <div style={labelStyle}>QUANTUM LAB STUDIO</div>
        <span
          data-testid="quantum-studio-backend-badge"
          style={{
            fontSize: 9.5,
            fontFamily: 'var(--ep-font-mono)',
            fontVariantNumeric: 'tabular-nums',
            padding: '2px 6px',
            borderRadius: 4,
            background: kernelStatus.state === 'ready' ? 'var(--ep-accent-soft)' : 'var(--ep-err-soft)',
            color: kernelStatus.state === 'ready' ? 'var(--ep-accent-text)' : 'var(--ep-err)',
            border: kernelStatus.state === 'ready' ? '1px solid var(--ep-accent-border)' : '1px solid var(--ep-err-border)',
          }}
        >
          {kernelStatus.label}
        </span>
      </div>

      {/* Modality selector */}
      <div style={{ display: 'grid', gridTemplateColumns: 'repeat(3, 1fr)', gap: 3, padding: 3, background: 'var(--ep-bg-void)', border: '1px solid var(--ep-border-hairline)', borderRadius: 6, marginBottom: 8 }}>
        {(['fridge', 'mzi', 'tweezer'] as QuantumModality[]).map((m) => (
          <button
            key={m}
            data-testid={`quantum-modality-${m}`}
            style={{
              ...smallBtn(modality === m),
              background: modality === m ? 'rgba(56, 189, 248, 0.14)' : 'transparent',
              color: modality === m ? '#e0f2fe' : 'var(--ep-text-secondary)',
              border: modality === m ? '1px solid rgba(56, 189, 248, 0.55)' : '1px solid transparent',
              fontSize: 10.5,
              padding: '4px 4px',
            }}
            onClick={() => syncModality(m)}
          >
            {m === 'fridge' ? 'Transmon Cryo' : m === 'mzi' ? 'Photonic MZI' : 'Neutral Atom'}
          </button>
        ))}
      </div>

      {/* Mode tabs */}
      <div style={{ display: 'grid', gridTemplateColumns: 'repeat(4, 1fr)', gap: 4, marginBottom: 8 }}>
        <button data-testid="quantum-tab-qasm" style={smallBtn(tab === 'qasm')} onClick={() => setTab('qasm')}>
          QASM / DRAG
        </button>
        <button data-testid="quantum-tab-hybrid" style={smallBtn(tab === 'hybrid')} onClick={() => setTab('hybrid')}>
          Hybrid RV32IM
        </button>
        <button data-testid="quantum-tab-qec" style={smallBtn(tab === 'qec')} onClick={() => setTab('qec')}>
          500q QEC
        </button>
        <button data-testid="quantum-tab-mps" style={smallBtn(tab === 'mps')} onClick={() => setTab('mps')}>
          Offline MPS
        </button>
        <button data-testid="quantum-tab-qpu-design" style={smallBtn(tab === 'qpu_design')} onClick={() => setTab('qpu_design')}>
          Physical QPU
        </button>
        <button data-testid="quantum-tab-hamiltonian" style={smallBtn(tab === 'hamiltonian')} onClick={() => setTab('hamiltonian')}>
          Hamiltonian
        </button>
        <button data-testid="quantum-tab-fullstack" style={smallBtn(tab === 'fullstack', '#10b981')} onClick={() => setTab('fullstack')}>
          Full-Stack QPU
        </button>
        <button data-testid="quantum-tab-v3-stack" style={smallBtn(tab === 'v3_stack', '#059669')} onClick={() => setTab('v3_stack')}>
          V3 Comp/QEC/FT
        </button>
      </div>

      {/* Live admission / provenance strip */}
      <div
        data-testid="quantum-studio-status"
        style={{
          fontSize: 10,
          fontFamily: 'var(--ep-font-mono)',
          fontVariantNumeric: 'tabular-nums',
          color: activeResp && !activeResp.admitted ? 'var(--ep-err)' : 'var(--ep-accent-text)',
          background: 'var(--ep-bg-input)',
          border: `1px solid ${activeResp && !activeResp.admitted ? 'var(--ep-err-border)' : 'var(--ep-border-hairline)'}`,
          borderRadius: 5,
          padding: '5px 7px',
          marginBottom: 8,
        }}
      >
        <div>
          Badge:{' '}
          <strong data-testid="quantum-provenance-badge">
            {activeResp ? activeResp.provenance.badge : 'SIMULATED_NOISY_QUANTUM'}
          </strong>{' '}
          · Solver: {activeResp ? activeResp.provenance.solver : 'ready'}
        </div>
        {activeResp && (
          <div>
            reqId: {activeResp.requestId} · admitted: {String(activeResp.admitted)}
          </div>
        )}
        {activeResp && !activeResp.admitted && (
          <div data-testid="quantum-refusal-reason" style={{ color: '#ff8a8a', marginTop: 3 }}>
            REFUSED: {activeResp.reason}
          </div>
        )}
      </div>

      {/* TAB 1: OpenQASM 2/3 & DRAG IDE */}
      {tab === 'qasm' && (
        <div data-testid="quantum-panel-qasm">
          <div style={{ display: 'flex', gap: 4, flexWrap: 'wrap', marginBottom: 6 }}>
            {Object.entries(QASM_PRESETS).map(([key, preset]) => (
              <button
                key={key}
                data-testid={`qasm-preset-${key}`}
                style={smallBtn(qasmPreset === key)}
                onClick={() => {
                  setQasmPreset(key);
                  setQasmSource(preset.qasm);
                  setQasmSeed(preset.seed);
                  setQasmFidelity(preset.fidelity);
                }}
              >
                {preset.label}
              </button>
            ))}
          </div>
          <textarea
            data-testid="qasm-editor"
            rows={8}
            value={qasmSource}
            onChange={(e) => setQasmSource(e.target.value)}
            style={{
              width: '100%',
              boxSizing: 'border-box',
              minHeight: 132,
              lineHeight: 1.48,
              background: '#101114',
              color: '#dff3ff',
              border: '1px solid rgba(98, 208, 255, 0.3)',
              borderRadius: 5,
              padding: '8px 10px',
              fontSize: 10.5,
              fontFamily: 'var(--ep-font-mono)',
              fontVariantNumeric: 'tabular-nums',
              resize: 'vertical',
            }}
          />
          <div style={{ display: 'flex', gap: 6, alignItems: 'center', marginTop: 6, flexWrap: 'wrap' }}>
            <label style={{ color: '#aeb9c8', fontSize: 10.5 }}>
              seed{' '}
              <input
                data-testid="qasm-seed"
                type="number"
                value={qasmSeed}
                onChange={(e) => setQasmSeed(Number(e.target.value) || 0)}
                style={inputStyle}
              />
            </label>
            <label style={{ color: '#aeb9c8', fontSize: 10.5 }}>
              roFid{' '}
              <input
                data-testid="qasm-fidelity"
                type="number"
                step="0.01"
                min="0"
                max="1"
                value={qasmFidelity}
                onChange={(e) => setQasmFidelity(Number(e.target.value))}
                style={inputStyle}
              />
            </label>
            <button data-testid="qasm-run-btn" style={{ background: 'var(--ep-accent)', color: '#081018', border: '1px solid var(--ep-accent)', borderRadius: 5, padding: '5px 12px', fontSize: 11.5, fontFamily: 'var(--ep-font-sans)', fontWeight: 700, cursor: 'pointer' }} disabled={qasmBusy} onClick={() => void runQasm()}>
              {qasmBusy ? 'Running…' : 'Compile & Run'}
            </button>
          </div>
          {qasmResp?.admitted && qasmResp.data && (
            <div
              data-testid="qasm-result"
              style={{ marginTop: 8, fontSize: 10.5, fontFamily: 'var(--ep-font-mono)', fontVariantNumeric: 'tabular-nums', color: 'var(--ep-accent-text)', lineHeight: 1.55 }}
            >
              <div>
                qubits: {String(qasmResp.data.nQubits)} · stmts: {String(qasmResp.data.statementCount)} · cycles:{' '}
                {String(qasmResp.data.cycles)}
              </div>
              <div data-testid="qasm-bits">
                bits: [{Array.isArray(qasmResp.data.bits) ? (qasmResp.data.bits as number[]).join(', ') : ''}] ·
                measurements: {String(qasmResp.data.measurements)}
              </div>
              <div>
                purity: {typeof qasmResp.data.purity === 'number' ? qasmResp.data.purity.toFixed(4) : '—'}
              </div>
              {Array.isArray(qasmResp.data.pulseFidelities) &&
                (qasmResp.data.pulseFidelities as Array<Record<string, unknown>>).length > 0 && (
                  <div data-testid="qasm-drag-fidelity" style={{ color: '#8ef0b2' }}>
                    DRAG X-fidelity:{' '}
                    {(
                      Number(
                        (qasmResp.data.pulseFidelities as Array<Record<string, unknown>>)[0].average_fidelity_vs_x ??
                          (qasmResp.data.pulseFidelities as Array<Record<string, unknown>>)[0].averageFidelityVsX ??
                          0,
                      ) * 100
                    ).toFixed(2)}
                    %
                  </div>
                )}
              {Array.isArray(qasmResp.data.blochVectors) && (
                <div data-testid="qasm-bloch">
                  {(qasmResp.data.blochVectors as number[][]).map((v, i) => (
                    <div key={i}>
                      q{i}: ({v[0].toFixed(3)}, {v[1].toFixed(3)}, {v[2].toFixed(3)})
                    </div>
                  ))}
                </div>
              )}
            </div>
          )}
        </div>
      )}

      {/* TAB 2: Hybrid RV32IM Measurement Feedback */}
      {tab === 'hybrid' && (
        <div data-testid="quantum-panel-hybrid">
          <div style={{ display: 'flex', gap: 4, flexWrap: 'wrap', marginBottom: 6 }}>
            {(['feedback', 'bell', 'ghz'] as const).map((prog) => (
              <button
                key={prog}
                data-testid={`hybrid-prog-${prog}`}
                style={smallBtn(hybridProgram === prog, '#8ef0b2')}
                onClick={() => setHybridProgram(prog)}
              >
                {prog === 'feedback' ? 'Conditional Feedback' : prog === 'bell' ? 'Bell Control' : 'GHZ Control'}
              </button>
            ))}
          </div>
          <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap', alignItems: 'center', marginBottom: 6 }}>
            <label style={{ color: '#aeb9c8', fontSize: 10.5 }}>
              seed{' '}
              <input
                data-testid="hybrid-seed"
                type="number"
                value={hybridSeed}
                onChange={(e) => setHybridSeed(Number(e.target.value) || 0)}
                style={inputStyle}
              />
            </label>
            <label style={{ color: '#aeb9c8', fontSize: 10.5 }}>
              clk(MHz){' '}
              <input
                data-testid="hybrid-clock"
                type="number"
                value={hybridClockMhz}
                onChange={(e) => setHybridClockMhz(Number(e.target.value) || 500)}
                style={inputStyle}
              />
            </label>
            <label style={{ color: '#aeb9c8', fontSize: 10.5 }}>
              drive(µW){' '}
              <input
                data-testid="hybrid-drive-uw"
                type="number"
                step="0.5"
                value={hybridDriveUw}
                onChange={(e) => setHybridDriveUw(Number(e.target.value) || 1)}
                style={inputStyle}
              />
            </label>
            {hybridProgram === 'ghz' && (
              <label style={{ color: '#aeb9c8', fontSize: 10.5 }}>
                nQ{' '}
                <input
                  data-testid="hybrid-qubits"
                  type="number"
                  min="2"
                  max="6"
                  value={hybridQubits}
                  onChange={(e) => setHybridQubits(Number(e.target.value) || 3)}
                  style={{ ...inputStyle, width: 48 }}
                />
              </label>
            )}
          </div>
          <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
            <button
              data-testid="hybrid-run-btn"
              style={smallBtn(true, '#8ef0b2')}
              disabled={hybridBusy}
              onClick={() => void runHybrid()}
            >
              {hybridBusy ? 'Running…' : 'Run Hybrid Loop'}
            </button>
            <button
              data-testid="hybrid-quench-test-btn"
              style={smallBtn(false, '#ff9d7a')}
              disabled={hybridBusy}
              onClick={() => void runHybrid({ driveUw: 500000 })}
            >
              Test 15 mK Quench
            </button>
          </div>
          {hybridResp?.admitted && hybridResp.data && (
            <div
              data-testid="hybrid-result"
              style={{ marginTop: 8, fontSize: 10.5, fontFamily: 'var(--ep-font-mono)', fontVariantNumeric: 'tabular-nums', color: 'var(--ep-accent-text)', lineHeight: 1.55 }}
            >
              <div data-testid="hybrid-outcome">
                bits: [
                {Array.isArray(hybridResp.data.classicalBits)
                  ? (hybridResp.data.classicalBits as Array<number | null>)
                      .map((b) => (b === null ? '-' : String(b)))
                      .join(', ')
                  : ''}
                ] · schedules: {String(hybridResp.data.schedulesExecuted)} · meas:{' '}
                {String(hybridResp.data.totalMeasurements)}
              </div>
              <div data-testid="hybrid-timing">
                RV32IM: {String(hybridResp.data.retiredInstructions)} inst · {String(hybridResp.data.controlLatencyCycles)}{' '}
                cyc · {(Number(hybridResp.data.controlLatencyS ?? 0) * 1e9).toFixed(1)} ns idle (T1/T2)
              </div>
              <div data-testid="hybrid-thermal" style={{ color: '#9fd8ff' }}>
                Cryo 15 mK: T={((Number(hybridResp.data.stageTempK ?? 0)) * 1000).toFixed(2)} mK · Q_load=
                {(Number(hybridResp.data.heatLoadW ?? 0) * 1e6).toFixed(3)} µW / budget{' '}
                {(Number(hybridResp.data.heatBudgetW ?? 0) * 1e3).toFixed(1)} mW
              </div>
              <div>
                purity: {Number(hybridResp.data.purity ?? 0).toFixed(4)} · events:{' '}
                {Array.isArray(hybridResp.data.events) ? (hybridResp.data.events as unknown[]).length : 0}
              </div>
            </div>
          )}
        </div>
      )}

      {/* TAB 3: 500-Qubit Surface-Code QEC Visualizer */}
      {tab === 'qec' && (
        <div data-testid="quantum-panel-qec">
          <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap', alignItems: 'center', marginBottom: 6 }}>
            <label style={{ color: '#aeb9c8', fontSize: 10.5 }}>
              d{' '}
              <select
                data-testid="qec-distance"
                value={qecDistance}
                onChange={(e) => setQecDistance(Number(e.target.value))}
                style={inputStyle}
              >
                <option value={3}>3</option>
                <option value={5}>5</option>
                <option value={7}>7</option>
              </select>
            </label>
            <label style={{ color: '#aeb9c8', fontSize: 10.5 }}>
              frameQ{' '}
              <input
                data-testid="qec-frame-qubits"
                type="number"
                min={17}
                max={500}
                value={qecFrameQubits}
                onChange={(e) => setQecFrameQubits(Number(e.target.value) || 500)}
                style={inputStyle}
              />
            </label>
            <label style={{ color: '#aeb9c8', fontSize: 10.5 }}>
              decoder{' '}
              <select
                data-testid="qec-decoder"
                value={qecDecoder}
                onChange={(e) => setQecDecoder(e.target.value as 'mwpm' | 'union_find' | 'lookup')}
                style={{ ...inputStyle, width: 92 }}
              >
                <option value="mwpm">MWPM</option>
                <option value="union_find">Union-Find</option>
                <option value="lookup">Lookup</option>
              </select>
            </label>
            <label style={{ color: '#aeb9c8', fontSize: 10.5 }}>
              p{' '}
              <input
                data-testid="qec-p"
                type="number"
                step="0.005"
                min="0"
                max="0.5"
                value={qecP}
                onChange={(e) => setQecP(Number(e.target.value))}
                style={inputStyle}
              />
            </label>
            <label style={{ color: '#aeb9c8', fontSize: 10.5 }}>
              trials{' '}
              <input
                data-testid="qec-trials"
                type="number"
                min="1"
                max="256"
                value={qecTrials}
                onChange={(e) => setQecTrials(Number(e.target.value) || 64)}
                style={{ ...inputStyle, width: 54 }}
              />
            </label>
            <label style={{ color: '#aeb9c8', fontSize: 10.5 }}>
              seed{' '}
              <input
                data-testid="qec-seed"
                type="number"
                value={qecSeed}
                onChange={(e) => setQecSeed(Number(e.target.value) || 0)}
                style={{ ...inputStyle, width: 54 }}
              />
            </label>
          </div>
          <button
            data-testid="qec-run-btn"
            style={smallBtn(true, '#ff6d8a')}
            disabled={qecBusy}
            onClick={() => void runQec()}
          >
            {qecBusy ? 'Decoding…' : 'Run 500q Pauli-Frame + Surface QEC'}
          </button>

          {qecResp?.admitted && qecResp.data && (
            <div data-testid="qec-result" style={{ marginTop: 8, fontSize: 10.5, fontFamily: 'var(--ep-font-mono)', fontVariantNumeric: 'tabular-nums', color: 'var(--ep-accent-text)' }}>
              <div data-testid="qec-frame-summary">
                frame: {String(qecResp.data.frameQubits)}q ({formatBytes(Number(qecResp.data.workingSetBytes ?? 0))}) ·
                denseAllocated: {String(qecResp.data.denseAllocated)}
              </div>
              <div data-testid="qec-decoder-summary">
                d={String(qecResp.data.distance)} ({String(qecResp.data.decoder)}) · p_L=
                {(Number(qecResp.data.logicalErrorRate ?? 0) * 100).toFixed(2)}% · corr(X/Z)=
                {String(qecResp.data.xCorrectionWeight)}/{String(qecResp.data.zCorrectionWeight)} · failed:{' '}
                {String(qecResp.data.trialFailed)}
              </div>
              <div>
                500q frame faults: X={String(qecResp.data.frameXErrors)} · Z={String(qecResp.data.frameZErrors)}
              </div>
              <div style={{ marginTop: 6 }}>
                <div style={{ color: '#8fa0b4', fontSize: 9.5, marginBottom: 3 }}>
                  Z-syndrome ({Array.isArray(qecResp.data.zSyndrome) ? (qecResp.data.zSyndrome as number[]).length : 0}) &amp;
                  X-syndrome ({Array.isArray(qecResp.data.xSyndrome) ? (qecResp.data.xSyndrome as number[]).length : 0})
                </div>
                <div
                  data-testid="qec-syndrome-grid"
                  style={{ display: 'flex', flexWrap: 'wrap', gap: 3, maxWidth: 260 }}
                >
                  {(Array.isArray(qecResp.data.zSyndrome) ? (qecResp.data.zSyndrome as number[]) : []).map((bit, i) => (
                    <span
                      key={`z-${i}`}
                      title={`Z-check ${i}: ${bit}`}
                      style={{
                        width: 14,
                        height: 14,
                        display: 'inline-flex',
                        alignItems: 'center',
                        justifyContent: 'center',
                        fontSize: 8.5,
                        borderRadius: 3,
                        background: bit ? '#ff5c7c' : 'rgba(60, 120, 170, 0.25)',
                        color: bit ? '#091018' : '#7ba6c7',
                        border: '1px solid rgba(98, 208, 255, 0.25)',
                      }}
                    >
                      Z
                    </span>
                  ))}
                  {(Array.isArray(qecResp.data.xSyndrome) ? (qecResp.data.xSyndrome as number[]) : []).map((bit, i) => (
                    <span
                      key={`x-${i}`}
                      title={`X-check ${i}: ${bit}`}
                      style={{
                        width: 14,
                        height: 14,
                        display: 'inline-flex',
                        alignItems: 'center',
                        justifyContent: 'center',
                        fontSize: 8.5,
                        borderRadius: 3,
                        background: bit ? '#ffd166' : 'rgba(60, 170, 120, 0.22)',
                        color: bit ? '#091018' : '#7bc7a6',
                        border: '1px solid rgba(142, 240, 178, 0.25)',
                      }}
                    >
                      X
                    </span>
                  ))}
                </div>
              </div>
            </div>
          )}
        </div>
      )}

      {/* TAB 4: Offline MPS Runner */}
      {tab === 'mps' && (
        <div data-testid="quantum-panel-mps">
          <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap', alignItems: 'center', marginBottom: 6 }}>
            <label style={{ color: '#aeb9c8', fontSize: 10.5 }}>
              nQ{' '}
              <input
                data-testid="mps-qubits"
                type="number"
                min={2}
                max={600}
                value={mpsQubits}
                onChange={(e) => setMpsQubits(Number(e.target.value) || 2)}
                style={inputStyle}
              />
            </label>
            <label style={{ color: '#aeb9c8', fontSize: 10.5 }}>
              χ_max{' '}
              <input
                data-testid="mps-chi"
                type="number"
                min={1}
                max={128}
                value={mpsChiMax}
                onChange={(e) => setMpsChiMax(Number(e.target.value) || 2)}
                style={{ ...inputStyle, width: 54 }}
              />
            </label>
            <label style={{ color: '#aeb9c8', fontSize: 10.5 }}>
              circuit{' '}
              <select
                data-testid="mps-circuit"
                value={mpsCircuit}
                onChange={(e) => setMpsCircuit(e.target.value as 'ghz' | 'random' | 'product')}
                style={{ ...inputStyle, width: 82 }}
              >
                <option value="ghz">GHZ</option>
                <option value="random">Random</option>
                <option value="product">Product</option>
              </select>
            </label>
            <label style={{ color: '#aeb9c8', fontSize: 10.5 }}>
              layers{' '}
              <input
                data-testid="mps-layers"
                type="number"
                min={1}
                max={8}
                value={mpsLayers}
                onChange={(e) => setMpsLayers(Number(e.target.value) || 1)}
                style={{ ...inputStyle, width: 48 }}
              />
            </label>
            <label style={{ color: '#aeb9c8', fontSize: 10.5 }}>
              seed{' '}
              <input
                data-testid="mps-seed"
                type="number"
                value={mpsSeed}
                onChange={(e) => setMpsSeed(Number(e.target.value) || 0)}
                style={{ ...inputStyle, width: 54 }}
              />
            </label>
          </div>

          <div style={{ display: 'flex', gap: 5, flexWrap: 'wrap' }}>
            <button
              data-testid="mps-run-btn"
              style={smallBtn(true, '#c084fc')}
              disabled={mpsBusy}
              onClick={() => void runMps()}
            >
              {mpsBusy ? 'Running MPS…' : 'Run Offline MPS'}
            </button>
            <button
              data-testid="mps-cancel-btn"
              style={smallBtn(mpsBusy, '#ff9d7a')}
              disabled={!mpsBusy}
              onClick={cancelMps}
            >
              Cancel
            </button>
            <button
              data-testid="mps-overbudget-btn"
              style={smallBtn(false, '#ff6d8a')}
              disabled={mpsBusy}
              onClick={() => void runMps({ nQubits: 600, chiMax: 64, circuit: 'ghz', layers: 1 })}
            >
              Test Over-Budget (600q)
            </button>
          </div>

          {mpsProgress && (
            <div data-testid="mps-progress" style={{ marginTop: 6, fontSize: 10, fontFamily: 'var(--ep-font-mono)', fontVariantNumeric: 'tabular-nums', color: '#d8b4fe' }}>
              job #{mpsProgress.jobId}: <strong>{mpsProgress.status.toUpperCase()}</strong> ({mpsProgress.completedSteps}/
              {mpsProgress.totalSteps} layers)
            </div>
          )}

          {mpsResp?.admitted && mpsResp.data && (
            <div
              data-testid="mps-result"
              style={{ marginTop: 6, fontSize: 10.5, fontFamily: 'var(--ep-font-mono)', fontVariantNumeric: 'tabular-nums', color: 'var(--ep-accent-text)', lineHeight: 1.55 }}
            >
              <div>
                {String(mpsResp.data.nQubits)}q · χ_max={String(mpsResp.data.chiMax)} · maxBond=
                {String(mpsResp.data.maxBondDim)} · mem={formatBytes(Number(mpsResp.data.workingSetBytes ?? 0))}
              </div>
              <div data-testid="mps-truncation">
                truncations: {String(mpsResp.data.truncations)} · errNorm=
                {Number(mpsResp.data.truncationErrorNorm ?? 0).toExponential(2)} · prov=
                {String(mpsResp.data.mpsProvenance)}
              </div>
              <div data-testid="mps-sample">
                sample: {Array.isArray(mpsResp.data.sampledBits) ? (mpsResp.data.sampledBits as number[]).join('') : ''}
              </div>
            </div>
          )}
        </div>
      )}

      {(tab === 'qpu_design' || tab === 'hamiltonian') && (
        <PhysicalQpuAndHamiltonianPanel mode={tab} />
      )}

      {tab === 'fullstack' && (
        <QuantumFullStackPanel
          onSyncRigModality={(rig) => {
            setModality(rig);
          }}
        />
      )}

      {tab === 'v3_stack' && <V3QuantumEnginesPanel />}
    </div>
  );
}
