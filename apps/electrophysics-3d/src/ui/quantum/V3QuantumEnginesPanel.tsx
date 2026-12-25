import React, { useState } from 'react';
import { kernelClient, type LiveResponse } from '../../desktop/kernelClient.js';
import {
  STARTER_OPENQASM_CIRCUIT,
  STARTER_QEC_DEM_TEXT,
  buildQecDemDecodePayload,
  buildQuantumTrajectoryPayload,
  buildQuantumTranspilePayload,
  buildQuantumXebPayload,
  formatPanelRefusal,
} from '../../bays/cad/v3WorkbenchEnginesModel.mjs';

const boxStyle: React.CSSProperties = {
  background: 'rgba(15, 23, 42, 0.72)',
  border: '1px solid rgba(16, 185, 129, 0.3)',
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

const runBtn: React.CSSProperties = {
  background: '#059669',
  color: '#ffffff',
  border: 'none',
  borderRadius: 5,
  padding: '4px 9px',
  fontSize: 11,
  fontWeight: 600,
  cursor: 'pointer',
  marginRight: 6,
};

export function V3QuantumEnginesPanel(): React.ReactElement {
  const [qasm, setQasm] = useState(STARTER_OPENQASM_CIRCUIT);
  const [trajectories, setTrajectories] = useState('8');
  const [demText, setDemText] = useState(STARTER_QEC_DEM_TEXT);
  const [detectorEvents, setDetectorEvents] = useState('0');
  const [xebQubits, setXebQubits] = useState('3');
  const [xebDepths, setXebDepths] = useState('2, 6, 12');

  const [circuitResp, setCircuitResp] = useState<LiveResponse | null>(null);
  const [circuitRefusal, setCircuitRefusal] = useState<string | null>(null);
  const [demResp, setDemResp] = useState<LiveResponse | null>(null);
  const [demRefusal, setDemRefusal] = useState<string | null>(null);
  const [xebResp, setXebResp] = useState<LiveResponse | null>(null);
  const [xebRefusal, setXebRefusal] = useState<string | null>(null);

  const runTranspile = async () => {
    setCircuitRefusal(null);
    const payload = buildQuantumTranspilePayload(qasm);
    const res = await kernelClient.dispatch('quantum', {
      kind: 'quantumTranspile',
      qasmSource: payload.qasmSource,
    });
    setCircuitResp(res);
    setCircuitRefusal(formatPanelRefusal('quantumTranspile', res));
  };

  const runTrajectory = async () => {
    setCircuitRefusal(null);
    const payload = buildQuantumTrajectoryPayload(qasm, { numTrajectories: Number(trajectories) });
    const res = await kernelClient.dispatch('quantum', {
      kind: 'quantumTrajectory',
      qasmSource: payload.qasmSource,
      simConfig: payload.simConfig,
    });
    setCircuitResp(res);
    setCircuitRefusal(formatPanelRefusal('quantumTrajectory', res));
  };

  const runDemDecode = async () => {
    setDemRefusal(null);
    const payload = buildQecDemDecodePayload(demText, detectorEvents);
    const res = await kernelClient.dispatch('quantum', {
      kind: 'qecDemDecode',
      demText: payload.demText,
      detectorEvents: payload.detectorEvents,
    });
    setDemResp(res);
    setDemRefusal(formatPanelRefusal('qecDemDecode', res));
  };

  const runXeb = async () => {
    setXebRefusal(null);
    const payload = buildQuantumXebPayload({ numQubits: Number(xebQubits), depthsCsv: xebDepths });
    const res = await kernelClient.dispatch('quantum', {
      kind: 'quantumCalibrationFt',
      xeb: payload.xeb,
    });
    setXebResp(res);
    setXebRefusal(formatPanelRefusal('quantumCalibrationFt', res));
  };

  return (
    <div data-testid="v3-quantum-engines-panel">
      <div style={boxStyle}>
        <div style={{ fontSize: 10.5, fontWeight: 700, color: '#6ee7b7', marginBottom: 6 }}>
          DAG TRANSPILER &amp; NOISY TRAJECTORIES (quantumTranspile / quantumTrajectory)
        </div>
        <textarea
          data-testid="v3-qasm-editor"
          rows={5}
          style={{ ...inputStyle, resize: 'vertical', marginBottom: 6 }}
          value={qasm}
          onChange={(e) => setQasm(e.target.value)}
        />
        <div style={{ display: 'flex', alignItems: 'center', gap: 6, marginBottom: 6 }}>
          <label style={{ fontSize: 10, color: '#94a3b8' }}>
            Trajectories
            <input data-testid="v3-traj-count" type="number" style={{ ...inputStyle, width: 64, marginLeft: 4 }} value={trajectories} onChange={(e) => setTrajectories(e.target.value)} />
          </label>
          <button data-testid="v3-transpile-btn" style={runBtn} onClick={() => void runTranspile()}>
            Transpile DAG
          </button>
          <button data-testid="v3-trajectory-btn" style={runBtn} onClick={() => void runTrajectory()}>
            Run Trajectories
          </button>
        </div>
        {circuitRefusal && (
          <div data-testid="v3-quantum-circuit-refusal" style={{ color: '#fca5a5', fontSize: 10.5, fontFamily: 'monospace' }}>
            {circuitRefusal}
          </div>
        )}
        {circuitResp?.admitted && circuitResp.data && (
          <div data-testid="v3-quantum-circuit-result" style={{ color: '#a7f3d0', fontSize: 10.5, fontFamily: 'monospace' }}>
            mode={String(circuitResp.data.mode ?? '')} · solver={circuitResp.provenance.solver}
          </div>
        )}
      </div>

      <div style={boxStyle}>
        <div style={{ fontSize: 10.5, fontWeight: 700, color: '#6ee7b7', marginBottom: 6 }}>
          DETECTOR ERROR MODEL &amp; SPARSE BLOSSOM (qecDemDecode)
        </div>
        <textarea
          data-testid="v3-dem-editor"
          rows={3}
          style={{ ...inputStyle, resize: 'vertical', marginBottom: 6 }}
          value={demText}
          onChange={(e) => setDemText(e.target.value)}
        />
        <div style={{ display: 'flex', gap: 6, alignItems: 'center', marginBottom: 6 }}>
          <input data-testid="v3-dem-events" style={inputStyle} placeholder="Detector events CSV (e.g. 0)" value={detectorEvents} onChange={(e) => setDetectorEvents(e.target.value)} />
          <button data-testid="v3-dem-decode-btn" style={runBtn} onClick={() => void runDemDecode()}>
            Decode DEM
          </button>
        </div>
        {demRefusal && (
          <div data-testid="v3-dem-refusal" style={{ color: '#fca5a5', fontSize: 10.5, fontFamily: 'monospace' }}>
            {demRefusal}
          </div>
        )}
        {demResp?.admitted && demResp.data && (
          <div data-testid="v3-dem-result" style={{ color: '#a7f3d0', fontSize: 10.5, fontFamily: 'monospace' }}>
            detectors={String(demResp.data.numDetectors ?? 0)} · observableMask=
            {String((demResp.data.decodeResult as Record<string, unknown> | undefined)?.observableMask ?? 0)}
          </div>
        )}
      </div>

      <div style={boxStyle}>
        <div style={{ fontSize: 10.5, fontWeight: 700, color: '#6ee7b7', marginBottom: 6 }}>
          XEB CALIBRATION &amp; FAULT-TOLERANT COSTING (quantumCalibrationFt)
        </div>
        <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 6, marginBottom: 6 }}>
          <label style={{ fontSize: 10, color: '#94a3b8' }}>
            Qubits
            <input data-testid="v3-xeb-qubits" type="number" style={inputStyle} value={xebQubits} onChange={(e) => setXebQubits(e.target.value)} />
          </label>
          <label style={{ fontSize: 10, color: '#94a3b8' }}>
            Depths CSV
            <input data-testid="v3-xeb-depths" style={inputStyle} value={xebDepths} onChange={(e) => setXebDepths(e.target.value)} />
          </label>
        </div>
        <button data-testid="v3-xeb-run-btn" style={runBtn} onClick={() => void runXeb()}>
          Run XEB Calibration
        </button>
        {xebRefusal && (
          <div data-testid="v3-xeb-refusal" style={{ marginTop: 6, color: '#fca5a5', fontSize: 10.5, fontFamily: 'monospace' }}>
            {xebRefusal}
          </div>
        )}
        {xebResp?.admitted && xebResp.data && (
          <div data-testid="v3-xeb-result" style={{ marginTop: 6, color: '#a7f3d0', fontSize: 10.5, fontFamily: 'monospace' }}>
            mode={String(xebResp.data.mode ?? '')} · cycleFidelity=
            {Number((xebResp.data.xeb as Record<string, unknown> | undefined)?.fittedCycleFidelity ?? 0).toFixed(4)}
          </div>
        )}
      </div>
    </div>
  );
}