import React, { useState } from 'react';
import { kernelClient, type LiveResponse } from '../../desktop/kernelClient.js';

const boxStyle: React.CSSProperties = {
  background: 'rgba(15, 23, 42, 0.72)',
  border: '1px solid rgba(56, 189, 248, 0.28)',
  borderRadius: 6,
  padding: 8,
  marginTop: 6,
};

const inputStyle: React.CSSProperties = {
  width: '100%',
  boxSizing: 'border-box',
  background: '#0a0f18',
  border: '1px solid #334155',
  borderRadius: 4,
  color: '#e2e8f0',
  fontSize: 11,
  fontFamily: 'monospace',
  padding: '4px 6px',
};

const btnStyle: React.CSSProperties = {
  background: '#0284c7',
  color: '#ffffff',
  border: 'none',
  borderRadius: 5,
  padding: '4px 9px',
  fontSize: 11,
  fontWeight: 600,
  cursor: 'pointer',
  marginRight: 6,
};

export function LogicHazardSynthPanel(): React.ReactElement {
  const [subTab, setSubTab] = useState<'hazard' | 'qm' | 'fsm'>('hazard');
  const [delayModel, setDelayModel] = useState<'inertial' | 'transport'>('inertial');
  const [orDelayPs, setOrDelayPs] = useState('10');
  const [qmVars, setQmVars] = useState('A, B, C, D');
  const [qmMinterms, setQmMinterms] = useState('0, 1, 2, 5, 6, 7, 8, 9, 10, 14');
  const [qmDontCares, setQmDontCares] = useState('');
  const [fsmInputsSeq, setFsmInputsSeq] = useState('0, 1, 0, 1, 1');
  const [resp, setResp] = useState<LiveResponse | null>(null);
  const [refusal, setRefusal] = useState<string | null>(null);

  const runStatic1Hazard = async () => {
    setRefusal(null);
    const orD = Math.max(1, Number(orDelayPs) || 10);
    const res = await kernelClient.dispatch('logic', {
      kind: 'logicHazardSynth',
      hazardSim: {
        gates: [
          { id: 'U_inv', kind: 'not', inputs: ['B'], output: 'nb', tPlhPs: 20, tPhlPs: 20, delayModel },
          { id: 'U_and1', kind: 'and', inputs: ['A', 'nb'], output: 'p1', tPlhPs: 10, tPhlPs: 10, delayModel },
          { id: 'U_and2', kind: 'and', inputs: ['B', 'C'], output: 'p2', tPlhPs: 10, tPhlPs: 10, delayModel },
          { id: 'U_or', kind: 'or', inputs: ['p1', 'p2'], output: 'Y', tPlhPs: orD, tPhlPs: orD, delayModel },
        ],
        initialInputs: { A: 1, B: 1, C: 1 },
        transitions: [{ timePs: 100, node: 'B', value: 0 }],
        observeNodes: ['Y', 'nb', 'p1', 'p2'],
        clockPeriodPs: 1000,
      },
    });
    setResp(res);
    setRefusal(res.admitted ? null : `REFUSED: ${res.reason ?? 'hazardSim failed'}`);
  };

  const runRingOscillator = async () => {
    setRefusal(null);
    const res = await kernelClient.dispatch('logic', {
      kind: 'logicHazardSynth',
      hazardSim: {
        gates: [
          { id: 'inv0', kind: 'not', inputs: ['n2'], output: 'n0', tPlhPs: 15, tPhlPs: 15, delayModel },
          { id: 'inv1', kind: 'not', inputs: ['n0'], output: 'n1', tPlhPs: 15, tPhlPs: 15, delayModel },
          { id: 'inv2', kind: 'not', inputs: ['n1'], output: 'n2', tPlhPs: 15, tPhlPs: 15, delayModel },
        ],
        initialInputs: {},
        transitions: [],
        observeNodes: ['n0', 'n1', 'n2'],
        clockPeriodPs: 1000,
      },
    });
    setResp(res);
    setRefusal(res.admitted ? null : `REFUSED: ${res.reason ?? 'oscillation sim failed'}`);
  };

  const runQmMinimize = async () => {
    setRefusal(null);
    const variables = qmVars.split(/[\s,]+/).map((s) => s.trim()).filter(Boolean);
    const minterms = qmMinterms.split(/[\s,]+/).map((s) => Number.parseInt(s.trim(), 10)).filter(Number.isInteger);
    const dontCares = qmDontCares.split(/[\s,]+/).map((s) => Number.parseInt(s.trim(), 10)).filter(Number.isInteger);
    const res = await kernelClient.dispatch('logic', {
      kind: 'logicHazardSynth',
      qmMinimize: {
        variables,
        minterms,
        dontCares,
        radix: 2,
        moduleName: 'qm_minimized_lut',
        outputName: 'y',
      },
    });
    setResp(res);
    setRefusal(res.admitted ? null : `REFUSED: ${res.reason ?? 'QM minimization failed'}`);
  };

  const runTrafficFsm = async () => {
    setRefusal(null);
    const seq = fsmInputsSeq.split(/[\s,]+/).map((s) => Number.parseInt(s.trim(), 10)).filter(Number.isInteger);
    const res = await kernelClient.dispatch('logic', {
      kind: 'logicHazardSynth',
      fsmSynth: {
        moduleName: 'traffic_controller',
        machineKind: 'moore',
        inputs: ['timer'],
        outputs: ['green', 'yellow', 'red'],
        initialState: 'GREEN',
        states: [
          { name: 'GREEN', outputs: { green: 1, yellow: 0, red: 0 } },
          { name: 'YELLOW', outputs: { green: 0, yellow: 1, red: 0 } },
          { name: 'RED', outputs: { green: 0, yellow: 0, red: 1 } },
        ],
        transitions: [
          { from: 'GREEN', to: 'GREEN', inputPattern: '0' },
          { from: 'GREEN', to: 'YELLOW', inputPattern: '1' },
          { from: 'YELLOW', to: 'YELLOW', inputPattern: '0' },
          { from: 'YELLOW', to: 'RED', inputPattern: '1' },
          { from: 'RED', to: 'RED', inputPattern: '0' },
          { from: 'RED', to: 'GREEN', inputPattern: '1' },
        ],
        testInputSequence: seq,
      },
    });
    setResp(res);
    setRefusal(res.admitted ? null : `REFUSED: ${res.reason ?? 'FSM synthesis failed'}`);
  };

  return (
    <div data-testid="v3-012-hazard-synth-panel" style={boxStyle}>
      <div style={{ display: 'flex', gap: 4, marginBottom: 6 }}>
        {(['hazard', 'qm', 'fsm'] as const).map((t) => (
          <button
            key={t}
            data-testid={`v3-012-subtab-${t}`}
            onClick={() => { setSubTab(t); setResp(null); setRefusal(null); }}
            style={{
              ...btnStyle,
              marginRight: 0,
              background: subTab === t ? '#0284c7' : '#1e293b',
              fontSize: 10,
              padding: '3px 7px',
            }}
          >
            {t === 'hazard' ? 'Hazard / Osc' : t === 'qm' ? 'QM / K-Map' : 'FSM Synth'}
          </button>
        ))}
      </div>

      {subTab === 'hazard' && (
        <div>
          <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 6, marginBottom: 6 }}>
            <label style={{ fontSize: 10, color: '#94a3b8' }}>
              Delay Model
              <select
                data-testid="v3-012-delay-model"
                style={inputStyle}
                value={delayModel}
                onChange={(e) => setDelayModel(e.target.value as 'inertial' | 'transport')}
              >
                <option value="inertial">Inertial</option>
                <option value="transport">Transport</option>
              </select>
            </label>
            <label style={{ fontSize: 10, color: '#94a3b8' }}>
              OR Gate Delay (ps)
              <input data-testid="v3-012-or-delay" type="number" style={inputStyle} value={orDelayPs} onChange={(e) => setOrDelayPs(e.target.value)} />
            </label>
          </div>
          <button data-testid="v3-012-run-hazard-btn" style={btnStyle} onClick={() => void runStatic1Hazard()}>
            Detect Static-1 Hazard (A!B+BC)
          </button>
          <button data-testid="v3-012-run-osc-btn" style={{ ...btnStyle, background: '#b45309' }} onClick={() => void runRingOscillator()}>
            Test Ring Oscillator
          </button>
        </div>
      )}

      {subTab === 'qm' && (
        <div>
          <label style={{ fontSize: 10, color: '#94a3b8', display: 'block', marginBottom: 4 }}>
            Variables (CSV)
            <input data-testid="v3-012-qm-vars" style={inputStyle} value={qmVars} onChange={(e) => setQmVars(e.target.value)} />
          </label>
          <label style={{ fontSize: 10, color: '#94a3b8', display: 'block', marginBottom: 4 }}>
            Minterms (CSV)
            <input data-testid="v3-012-qm-minterms" style={inputStyle} value={qmMinterms} onChange={(e) => setQmMinterms(e.target.value)} />
          </label>
          <label style={{ fontSize: 10, color: '#94a3b8', display: 'block', marginBottom: 6 }}>
            Don&apos;t-Cares (CSV)
            <input data-testid="v3-012-qm-dc" style={inputStyle} value={qmDontCares} onChange={(e) => setQmDontCares(e.target.value)} />
          </label>
          <button data-testid="v3-012-run-qm-btn" style={btnStyle} onClick={() => void runQmMinimize()}>
            Minimize (Quine-McCluskey + Petrick)
          </button>
        </div>
      )}

      {subTab === 'fsm' && (
        <div>
          <label style={{ fontSize: 10, color: '#94a3b8', display: 'block', marginBottom: 6 }}>
            Timer Input Sequence (CSV 0/1)
            <input data-testid="v3-012-fsm-seq" style={inputStyle} value={fsmInputsSeq} onChange={(e) => setFsmInputsSeq(e.target.value)} />
          </label>
          <button data-testid="v3-012-run-fsm-btn" style={btnStyle} onClick={() => void runTrafficFsm()}>
            Synthesize Moore Traffic FSM → Verilog
          </button>
        </div>
      )}

      {refusal && (
        <div data-testid="v3-012-refusal" style={{ marginTop: 6, color: '#fca5a5', fontSize: 10.5, fontFamily: 'monospace' }}>
          {refusal}
        </div>
      )}

      {resp?.admitted && resp.data && (
        <pre
          data-testid="v3-012-result"
          style={{
            marginTop: 6,
            padding: 6,
            maxHeight: 160,
            overflow: 'auto',
            background: '#090d14',
            border: '1px solid #2b3340',
            borderRadius: 4,
            color: '#bae6fd',
            fontSize: 9.5,
            fontFamily: 'monospace',
            whiteSpace: 'pre-wrap',
          }}
        >
          {JSON.stringify(resp.data, null, 2)}
        </pre>
      )}
    </div>
  );
}