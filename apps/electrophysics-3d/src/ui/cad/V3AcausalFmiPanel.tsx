import React, { useState } from 'react';
import { kernelClient, type LiveResponse } from '../../desktop/kernelClient.js';
import {
  STARTER_ACAUSAL_EQUATION,
  buildAcausalDaePayload,
  buildFmiCoSimPayload,
  formatPanelRefusal,
} from '../../bays/cad/v3WorkbenchEnginesModel.mjs';

const boxStyle: React.CSSProperties = {
  background: 'rgba(15, 23, 42, 0.72)',
  border: '1px solid rgba(168, 85, 247, 0.32)',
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
  background: '#7c3aed',
  color: '#ffffff',
  border: 'none',
  borderRadius: 5,
  padding: '4px 10px',
  fontSize: 11,
  fontWeight: 600,
  cursor: 'pointer',
};

export function V3AcausalFmiPanel({ mode }: { mode: 'acausal_dae' | 'fmi_cosim' }): React.ReactElement {
  const [equation, setEquation] = useState(STARTER_ACAUSAL_EQUATION);
  const [rOhm, setROhm] = useState('1000');
  const [cF, setCF] = useState('0.001');
  const [tEndS, setTEndS] = useState('1.0');
  const [sourceText, setSourceText] = useState('');
  const [fmiXml, setFmiXml] = useState('');
  const [resp, setResp] = useState<LiveResponse | null>(null);
  const [refusal, setRefusal] = useState<string | null>(null);

  const runDae = async () => {
    setRefusal(null);
    if (sourceText.trim().length > 0) {
      const res = await kernelClient.dispatch('silicon', {
        kind: 'acausalDaeCompile',
        sourceText,
        tEndS: Number(tEndS),
        dtS: Math.min(0.002, Math.max(1e-5, Number(tEndS) / 500)),
      });
      setResp(res);
      setRefusal(formatPanelRefusal('acausalDaeCompile', res));
      return;
    }
    const payload = buildAcausalDaePayload({
      equation,
      rOhm: Number(rOhm),
      cF: Number(cF),
      tEndS: Number(tEndS),
    });
    const res = await kernelClient.dispatch('silicon', {
      kind: 'acausalDaeCompile',
      spec: payload.spec,
      options: payload.options,
    });
    setResp(res);
    setRefusal(formatPanelRefusal('acausalDaeCompile', res));
  };

  const runFmi = async () => {
    setRefusal(null);
    const payload = buildFmiCoSimPayload({
      modelDescriptionXml: fmiXml.trim() ? fmiXml : undefined,
      equation,
      rOhm: Number(rOhm),
      cF: Number(cF),
      tEndS: Number(tEndS),
    });
    const res = await kernelClient.dispatch('silicon', {
      kind: 'fmiCoSim',
      modelDescriptionXml: payload.modelDescriptionXml,
      customSpec: payload.customSpec,
      tEndS: payload.tEndS,
      stepSizeS: payload.stepSizeS,
      integrator: payload.integrator,
      probeVariables: payload.probeVariables,
    });
    setResp(res);
    setRefusal(formatPanelRefusal('fmiCoSim', res));
  };

  return (
    <div data-testid={`v3-${mode}-panel`} style={boxStyle}>
      <div style={{ fontSize: 10.5, fontWeight: 700, color: '#d8b4fe', marginBottom: 6 }}>
        {mode === 'acausal_dae'
          ? 'ACAUSAL DAE COMPILER & INTEGRATOR (acausalDaeCompile)'
          : 'FMI 2.0 CO-SIMULATION & XML VERIFIER (fmiCoSim)'}
      </div>
      <label style={{ fontSize: 10, color: '#94a3b8', display: 'block', marginBottom: 6 }}>
        Acausal Differential-Algebraic Equation
        <input
          data-testid="v3-acausal-eq-input"
          style={inputStyle}
          value={equation}
          onChange={(e) => setEquation(e.target.value)}
        />
      </label>
      <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr 1fr', gap: 6, marginBottom: 6 }}>
        <label style={{ fontSize: 10, color: '#94a3b8' }}>
          R (Ohm)
          <input data-testid="v3-acausal-r" type="number" style={inputStyle} value={rOhm} onChange={(e) => setROhm(e.target.value)} />
        </label>
        <label style={{ fontSize: 10, color: '#94a3b8' }}>
          C (F)
          <input data-testid="v3-acausal-c" type="number" step="0.0001" style={inputStyle} value={cF} onChange={(e) => setCF(e.target.value)} />
        </label>
        <label style={{ fontSize: 10, color: '#94a3b8' }}>
          t_end (s)
          <input data-testid="v3-acausal-tend" type="number" step="0.1" style={inputStyle} value={tEndS} onChange={(e) => setTEndS(e.target.value)} />
        </label>
      </div>
      {mode === 'acausal_dae' && (
        <label style={{ fontSize: 10, color: '#94a3b8', display: 'block', marginBottom: 6 }}>
          Hierarchical Acausal Language Editor (optional — 7 SI domains, connect, for, when/reinit)
          <textarea
            data-testid="v3-acausal-lang-editor"
            rows={4}
            style={{ ...inputStyle, resize: 'vertical' }}
            placeholder="model Rc(param R: Ohm = 1000.0, param C: F = 0.001) { var v: V = 5.0; equation { R * C * der(v) + v = 0.0 [V]; } }"
            value={sourceText}
            onChange={(e) => setSourceText(e.target.value)}
          />
        </label>
      )}
      {mode === 'fmi_cosim' && (
        <label style={{ fontSize: 10, color: '#94a3b8', display: 'block', marginBottom: 6 }}>
          Optional FMI 2.0 modelDescription.xml (leave blank to step custom acausal equation)
          <textarea
            data-testid="v3-fmi-xml-editor"
            rows={3}
            style={{ ...inputStyle, resize: 'vertical' }}
            placeholder="<fmiModelDescription fmiVersion=&quot;2.0&quot; ...>"
            value={fmiXml}
            onChange={(e) => setFmiXml(e.target.value)}
          />
        </label>
      )}
      <button
        data-testid={mode === 'acausal_dae' ? 'v3-acausal-run-btn' : 'v3-fmi-run-btn'}
        style={runBtn}
        onClick={() => void (mode === 'acausal_dae' ? runDae() : runFmi())}
      >
        {mode === 'acausal_dae' ? 'Compile & Integrate DAE' : 'Run FMI 2.0 Co-Sim'}
      </button>
      {refusal && (
        <div
          data-testid="v3-acausal-fmi-refusal"
          style={{
            marginTop: 6,
            padding: 6,
            borderRadius: 4,
            background: 'rgba(239, 68, 68, 0.14)',
            border: '1px solid #ef4444',
            color: '#fca5a5',
            fontSize: 10.5,
            fontFamily: 'monospace',
          }}
        >
          {refusal}
        </div>
      )}
      {resp?.admitted && resp.data && (
        <div data-testid="v3-acausal-fmi-result" style={{ marginTop: 6, color: '#e9d5ff', fontSize: 10.5, fontFamily: 'monospace' }}>
          solver={resp.provenance.solver} · finalValues={JSON.stringify(resp.data.finalValues ?? resp.data.modelName ?? {})}
        </div>
      )}
    </div>
  );
}