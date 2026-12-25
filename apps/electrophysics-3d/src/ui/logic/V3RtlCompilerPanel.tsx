import React, { useState } from 'react';
import { kernelClient, type LiveResponse } from '../../desktop/kernelClient.js';
import {
  STARTER_VERILOG_RTL,
  buildRtlCompilePayload,
  formatPanelRefusal,
} from '../../bays/cad/v3WorkbenchEnginesModel.mjs';

const boxStyle: React.CSSProperties = {
  background: 'rgba(15, 23, 42, 0.72)',
  border: '1px solid rgba(56, 189, 248, 0.25)',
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

export function V3RtlCompilerPanel(): React.ReactElement {
  const [verilog, setVerilog] = useState(STARTER_VERILOG_RTL);
  const [topModule, setTopModule] = useState('custom_alu4');
  const [clockPeriodPs, setClockPeriodPs] = useState('1000');
  const [busy, setBusy] = useState(false);
  const [resp, setResp] = useState<LiveResponse | null>(null);
  const [refusal, setRefusal] = useState<string | null>(null);

  const runRtlCompile = async () => {
    setBusy(true);
    setRefusal(null);
    try {
      const payload = buildRtlCompilePayload(verilog, topModule, Number(clockPeriodPs));
      const res = await kernelClient.dispatch('logic', {
        kind: 'rtlCompile',
        verilogSource: payload.verilogSource,
        topModule: payload.topModule,
        clockPeriodPs: payload.clockPeriodPs,
      });
      setResp(res);
      setRefusal(formatPanelRefusal('rtlCompile', res));
    } catch (err) {
      setRefusal(`REFUSED (rtlCompile): ${err instanceof Error ? err.message : String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div data-testid="v3-rtl-compiler-panel" style={boxStyle}>
      <div style={{ fontSize: 10.5, fontWeight: 700, color: '#7dd3fc', marginBottom: 6 }}>
        WORD-LEVEL RTL COMPILER (rtlCompile)
      </div>
      <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 6, marginBottom: 6 }}>
        <label style={{ fontSize: 10, color: '#94a3b8' }}>
          Top Module
          <input
            data-testid="v3-rtl-top-input"
            style={inputStyle}
            value={topModule}
            onChange={(e) => setTopModule(e.target.value)}
          />
        </label>
        <label style={{ fontSize: 10, color: '#94a3b8' }}>
          Clock Period (ps)
          <input
            data-testid="v3-rtl-clock-input"
            type="number"
            style={inputStyle}
            value={clockPeriodPs}
            onChange={(e) => setClockPeriodPs(e.target.value)}
          />
        </label>
      </div>
      <textarea
        data-testid="v3-rtl-verilog-editor"
        rows={7}
        style={{ ...inputStyle, resize: 'vertical', marginBottom: 6 }}
        value={verilog}
        onChange={(e) => setVerilog(e.target.value)}
      />
      <button
        data-testid="v3-rtl-compile-btn"
        disabled={busy}
        onClick={() => void runRtlCompile()}
        style={{
          background: '#0284c7',
          color: '#ffffff',
          border: 'none',
          borderRadius: 5,
          padding: '5px 10px',
          fontSize: 11,
          fontWeight: 600,
          cursor: 'pointer',
        }}
      >
        {busy ? 'Compiling RTL...' : 'Compile Custom Verilog'}
      </button>
      {refusal && (
        <div
          data-testid="v3-rtl-refusal"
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
        <div
          data-testid="v3-rtl-result"
          style={{ marginTop: 6, fontSize: 10.5, fontFamily: 'monospace', color: '#bae6fd', lineHeight: 1.55 }}
        >
          <div>
            module={String(resp.data.moduleName ?? '')} · wires={String(resp.data.wireCount ?? 0)} · solver={resp.provenance.solver}
          </div>
          <div>
            regs={Array.isArray(resp.data.inferredRegisters) ? resp.data.inferredRegisters.length : 0} · fsms=
            {Array.isArray(resp.data.extractedFsms) ? resp.data.extractedFsms.length : 0} · mems=
            {Array.isArray(resp.data.inferredMemories) ? resp.data.inferredMemories.length : 0}
          </div>
        </div>
      )}
    </div>
  );
}