import React, { useState } from 'react';
import { kernelClient, type LiveResponse } from '../../desktop/kernelClient.js';
import {
  STARTER_DRC_RULES_SEXPR,
  buildDrcConstraintsPayload,
  buildPnsRoutePayload,
  formatPanelRefusal,
} from '../../bays/cad/v3WorkbenchEnginesModel.mjs';

const boxStyle: React.CSSProperties = {
  background: 'rgba(15, 23, 42, 0.72)',
  border: '1px solid rgba(245, 158, 11, 0.3)',
  borderRadius: 6,
  padding: 8,
  marginTop: 8,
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
  background: '#d97706',
  color: '#ffffff',
  border: 'none',
  borderRadius: 5,
  padding: '4px 9px',
  fontSize: 11,
  fontWeight: 600,
  cursor: 'pointer',
};

export function V3PcbEnginesPanel(): React.ReactElement {
  const [netName, setNetName] = useState('SPI_MOSI');
  const [x2Mm, setX2Mm] = useState('28');
  const [rulesText, setRulesText] = useState(STARTER_DRC_RULES_SEXPR);
  const [traceWidthMm, setTraceWidthMm] = useState('0.25');
  const [stackLayers, setStackLayers] = useState('8');
  const [targetZ0, setTargetZ0] = useState('50');
  const [targetZDiff, setTargetZDiff] = useState('100');
  const [backdrillMm, setBackdrillMm] = useState('0.2');

  const [pnsResp, setPnsResp] = useState<LiveResponse | null>(null);
  const [pnsRefusal, setPnsRefusal] = useState<string | null>(null);
  const [drcResp, setDrcResp] = useState<LiveResponse | null>(null);
  const [drcRefusal, setDrcRefusal] = useState<string | null>(null);
  const [stackResp, setStackResp] = useState<LiveResponse | null>(null);
  const [stackRefusal, setStackRefusal] = useState<string | null>(null);

  const runStackup = async () => {
    setStackRefusal(null);
    const res = await kernelClient.dispatch('board', {
      kind: 'pcbStackupAnalyze',
      copperLayers: Number(stackLayers),
      highSpeed: true,
      targetZ0Ohm: Number(targetZ0),
      targetZDiffOhm: Number(targetZDiff),
      backdrillStubMm: Number(backdrillMm),
    });
    setStackResp(res);
    setStackRefusal(formatPanelRefusal('pcbStackupAnalyze', res));
  };

  const runPns = async () => {
    setPnsRefusal(null);
    const payload = buildPnsRoutePayload({ net: netName, x2Mm: Number(x2Mm) });
    const res = await kernelClient.dispatch('board', {
      kind: 'pnsRoute',
      customRoute: payload.customRoute,
    });
    setPnsResp(res);
    setPnsRefusal(formatPanelRefusal('pnsRoute', res));
  };

  const runDrc = async () => {
    setDrcRefusal(null);
    const payload = buildDrcConstraintsPayload(rulesText, Number(traceWidthMm));
    const res = await kernelClient.dispatch('board', {
      kind: 'drcConstraints',
      customDrc: payload.customDrc,
    });
    setDrcResp(res);
    setDrcRefusal(formatPanelRefusal('drcConstraints', res));
  };

  return (
    <div data-testid="v3-pcb-engines-panel">
      <div style={boxStyle}>
        <div style={{ fontSize: 10.5, fontWeight: 700, color: '#fcd34d', marginBottom: 6 }}>
          PUSH-AND-SHOVE PCB ROUTER (pnsRoute)
        </div>
        <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 6, marginBottom: 6 }}>
          <label style={{ fontSize: 10, color: '#94a3b8' }}>
            Net Name
            <input data-testid="v3-pns-net" style={inputStyle} value={netName} onChange={(e) => setNetName(e.target.value)} />
          </label>
          <label style={{ fontSize: 10, color: '#94a3b8' }}>
            Target X2 (mm)
            <input data-testid="v3-pns-x2" type="number" style={inputStyle} value={x2Mm} onChange={(e) => setX2Mm(e.target.value)} />
          </label>
        </div>
        <button data-testid="v3-pns-run-btn" style={runBtn} onClick={() => void runPns()}>
          Route Custom PCB Trace
        </button>
        {pnsRefusal && (
          <div data-testid="v3-pns-refusal" style={{ marginTop: 6, color: '#fca5a5', fontSize: 10.5, fontFamily: 'monospace' }}>
            {pnsRefusal}
          </div>
        )}
        {pnsResp?.admitted && pnsResp.data && (
          <div data-testid="v3-pns-result" style={{ marginTop: 6, color: '#fde68a', fontSize: 10.5, fontFamily: 'monospace' }}>
            segments={String(pnsResp.data.resultingSegments ?? 0)} · teardrops={String(pnsResp.data.teardropCount ?? 0)}
          </div>
        )}
      </div>

      <div style={boxStyle}>
        <div style={{ fontSize: 10.5, fontWeight: 700, color: '#fcd34d', marginBottom: 6 }}>
          DECLARATIVE S-EXPRESSION DRC ENGINE (drcConstraints)
        </div>
        <label style={{ fontSize: 10, color: '#94a3b8', display: 'block', marginBottom: 4 }}>
          Test Trace Width (mm)
          <input data-testid="v3-drc-width" type="number" step="0.05" style={inputStyle} value={traceWidthMm} onChange={(e) => setTraceWidthMm(e.target.value)} />
        </label>
        <textarea
          data-testid="v3-drc-rules-editor"
          rows={5}
          style={{ ...inputStyle, resize: 'vertical', marginBottom: 6 }}
          value={rulesText}
          onChange={(e) => setRulesText(e.target.value)}
        />
        <button data-testid="v3-drc-run-btn" style={runBtn} onClick={() => void runDrc()}>
          Evaluate Custom DRC Rules
        </button>
        {drcRefusal && (
          <div data-testid="v3-drc-refusal" style={{ marginTop: 6, color: '#fca5a5', fontSize: 10.5, fontFamily: 'monospace' }}>
            {drcRefusal}
          </div>
        )}
        {drcResp?.admitted && drcResp.data && (
          <div data-testid="v3-drc-result" style={{ marginTop: 6, color: '#fde68a', fontSize: 10.5, fontFamily: 'monospace' }}>
            parsedRules={String(drcResp.data.parsedRuleCount ?? 0)} · violations=
            {String((drcResp.data.report as Record<string, unknown> | undefined)?.violations
              ? ((drcResp.data.report as { violations: unknown[] }).violations.length)
              : 0)}
          </div>
        )}
      </div>

      <div style={boxStyle}>
        <div style={{ fontSize: 10.5, fontWeight: 700, color: '#fcd34d', marginBottom: 6 }}>
          MULTILAYER STACKUP, DISPERSION & VIA-STUB STUDIO (pcbStackupAnalyze)
        </div>
        <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 6, marginBottom: 6 }}>
          <label style={{ fontSize: 10, color: '#94a3b8' }}>
            Copper Layers (2–16)
            <select data-testid="v3-stackup-layers" style={inputStyle} value={stackLayers} onChange={(e) => setStackLayers(e.target.value)}>
              <option value="2">2L</option>
              <option value="4">4L</option>
              <option value="6">6L</option>
              <option value="8">8L</option>
              <option value="12">12L</option>
              <option value="16">16L</option>
            </select>
          </label>
          <label style={{ fontSize: 10, color: '#94a3b8' }}>
            Target Z0 (ohm)
            <input data-testid="v3-stackup-z0" type="number" style={inputStyle} value={targetZ0} onChange={(e) => setTargetZ0(e.target.value)} />
          </label>
          <label style={{ fontSize: 10, color: '#94a3b8' }}>
            Target Zdiff (ohm)
            <input data-testid="v3-stackup-zdiff" type="number" style={inputStyle} value={targetZDiff} onChange={(e) => setTargetZDiff(e.target.value)} />
          </label>
          <label style={{ fontSize: 10, color: '#94a3b8' }}>
            Back-Drill Stub (mm)
            <input data-testid="v3-stackup-stub" type="number" step="0.05" style={inputStyle} value={backdrillMm} onChange={(e) => setBackdrillMm(e.target.value)} />
          </label>
        </div>
        <button data-testid="v3-stackup-run-btn" style={runBtn} onClick={() => void runStackup()}>
          Synthesize Stackup & Impedance
        </button>
        {stackRefusal && (
          <div data-testid="v3-stackup-refusal" style={{ marginTop: 6, color: '#fca5a5', fontSize: 10.5, fontFamily: 'monospace' }}>
            {stackRefusal}
          </div>
        )}
        {stackResp?.admitted && stackResp.data && (
          <div data-testid="v3-stackup-result" style={{ marginTop: 6, color: '#fde68a', fontSize: 10.5, fontFamily: 'monospace' }}>
            {String(stackResp.data.stackupName ?? '')} · w50=
            {Number((stackResp.data.singleEnded as { synthesizedWidthMm?: number } | undefined)?.synthesizedWidthMm ?? 0).toFixed(3)}mm ·
            wDiff={Number((stackResp.data.differential as { synthesizedWidthMm?: number } | undefined)?.synthesizedWidthMm ?? 0).toFixed(3)}mm ·
            huray10G={Number((stackResp.data.roughness10Ghz as { hurayFactor?: number } | undefined)?.hurayFactor ?? 1).toFixed(2)}x ·
            fStub={Number((stackResp.data.viaStub as { fStubAnalyticGhz?: number } | undefined)?.fStubAnalyticGhz ?? 0).toFixed(1)}GHz
          </div>
        )}
      </div>
    </div>
  );
}