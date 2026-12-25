import React, { useState } from 'react';
import { kernelClient, type LiveResponse } from '../../desktop/kernelClient.js';
import {
  STARTER_GDB_COMMANDS,
  STARTER_GDB_WORDS_HEX,
  buildBusFabricPayload,
  buildGdbSessionPayload,
  buildTpuAccelPayload,
  formatPanelRefusal,
} from '../../bays/cad/v3WorkbenchEnginesModel.mjs';

const boxStyle: React.CSSProperties = {
  background: 'rgba(15, 23, 42, 0.72)',
  border: '1px solid rgba(99, 102, 241, 0.3)',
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
  background: '#4f46e5',
  color: '#ffffff',
  border: 'none',
  borderRadius: 5,
  padding: '4px 9px',
  fontSize: 11,
  fontWeight: 600,
  cursor: 'pointer',
};

export function V3SocEnginesPanel(): React.ReactElement {
  const [tpuDim, setTpuDim] = useState('4');
  const [dataflow, setDataflow] = useState<'output_stationary' | 'weight_stationary'>('output_stationary');
  const [fabricName, setFabricName] = useState('user_soc_fabric');
  const [fabricMhz, setFabricMhz] = useState('125');
  const [gdbWords, setGdbWords] = useState(STARTER_GDB_WORDS_HEX);
  const [gdbCmds, setGdbCmds] = useState(STARTER_GDB_COMMANDS);

  const [accelResp, setAccelResp] = useState<LiveResponse | null>(null);
  const [accelRefusal, setAccelRefusal] = useState<string | null>(null);
  const [fabricResp, setFabricResp] = useState<LiveResponse | null>(null);
  const [fabricRefusal, setFabricRefusal] = useState<string | null>(null);

  const runAccel = async () => {
    setAccelRefusal(null);
    const dim = Number(tpuDim);
    const payload = buildTpuAccelPayload({ m: dim, k: dim, n: dim, dataflow, arrayDim: 2 });
    const res = await kernelClient.dispatch('soc', {
      kind: 'accelPipeline',
      tpu: payload.tpu,
    });
    setAccelResp(res);
    setAccelRefusal(formatPanelRefusal('accelPipeline', res));
  };

  const runFabricRtl = async () => {
    setFabricRefusal(null);
    const payload = buildBusFabricPayload({ name: fabricName, freqMhz: Number(fabricMhz) });
    const res = await kernelClient.dispatch('soc', {
      kind: 'busFabricDebug',
      fabricSpec: payload.fabricSpec,
    });
    setFabricResp(res);
    setFabricRefusal(formatPanelRefusal('busFabricDebug', res));
  };

  const runGdbSession = async () => {
    setFabricRefusal(null);
    const payload = buildGdbSessionPayload(gdbWords, gdbCmds);
    const res = await kernelClient.dispatch('soc', {
      kind: 'busFabricDebug',
      gdbSession: payload.gdbSession,
    });
    setFabricResp(res);
    setFabricRefusal(formatPanelRefusal('busFabricDebug', res));
  };

  return (
    <div data-testid="v3-soc-engines-panel">
      <div style={boxStyle}>
        <div style={{ fontSize: 10.5, fontWeight: 700, color: '#a5b4fc', marginBottom: 6 }}>
          DECOUPLED TPU / SIMT ACCELERATOR (accelPipeline)
        </div>
        <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 6, marginBottom: 6 }}>
          <label style={{ fontSize: 10, color: '#94a3b8' }}>
            GEMM M=K=N
            <input data-testid="v3-tpu-dim" type="number" style={inputStyle} value={tpuDim} onChange={(e) => setTpuDim(e.target.value)} />
          </label>
          <label style={{ fontSize: 10, color: '#94a3b8' }}>
            Dataflow
            <select
              data-testid="v3-tpu-dataflow"
              style={inputStyle}
              value={dataflow}
              onChange={(e) => setDataflow(e.target.value as 'output_stationary' | 'weight_stationary')}
            >
              <option value="output_stationary">Output-Stationary</option>
              <option value="weight_stationary">Weight-Stationary</option>
            </select>
          </label>
        </div>
        <button data-testid="v3-accel-run-btn" style={runBtn} onClick={() => void runAccel()}>
          Run Custom TPU GEMM
        </button>
        {accelRefusal && (
          <div data-testid="v3-accel-refusal" style={{ marginTop: 6, color: '#fca5a5', fontSize: 10.5, fontFamily: 'monospace' }}>
            {accelRefusal}
          </div>
        )}
        {accelResp?.admitted && accelResp.data && (
          <div data-testid="v3-accel-result" style={{ marginTop: 6, color: '#c7d2fe', fontSize: 10.5, fontFamily: 'monospace' }}>
            cycles={String(accelResp.data.totalCycles ?? 0)} · macs={String(accelResp.data.macsExecuted ?? 0)} · checksum={String(accelResp.data.checksumI64 ?? 0)}
          </div>
        )}
      </div>

      <div style={boxStyle}>
        <div style={{ fontSize: 10.5, fontWeight: 700, color: '#a5b4fc', marginBottom: 6 }}>
          BUS FABRIC RTL &amp; RV32 GDB RSP DEBUGGER (busFabricDebug)
        </div>
        <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 6, marginBottom: 6 }}>
          <label style={{ fontSize: 10, color: '#94a3b8' }}>
            Fabric Name
            <input data-testid="v3-fabric-name" style={inputStyle} value={fabricName} onChange={(e) => setFabricName(e.target.value)} />
          </label>
          <label style={{ fontSize: 10, color: '#94a3b8' }}>
            Clock (MHz)
            <input data-testid="v3-fabric-mhz" type="number" style={inputStyle} value={fabricMhz} onChange={(e) => setFabricMhz(e.target.value)} />
          </label>
        </div>
        <button data-testid="v3-fabric-run-btn" style={{ ...runBtn, marginBottom: 8 }} onClick={() => void runFabricRtl()}>
          Synthesize Custom Bus Fabric
        </button>

        <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 6, marginBottom: 6 }}>
          <label style={{ fontSize: 10, color: '#94a3b8' }}>
            RV32 Words (hex CSV)
            <input data-testid="v3-gdb-words" style={inputStyle} value={gdbWords} onChange={(e) => setGdbWords(e.target.value)} />
          </label>
          <label style={{ fontSize: 10, color: '#94a3b8' }}>
            GDB RSP Commands
            <input data-testid="v3-gdb-cmds" style={inputStyle} value={gdbCmds} onChange={(e) => setGdbCmds(e.target.value)} />
          </label>
        </div>
        <button data-testid="v3-gdb-run-btn" style={runBtn} onClick={() => void runGdbSession()}>
          Run Custom GDB RSP Session
        </button>
        {fabricRefusal && (
          <div data-testid="v3-fabric-refusal" style={{ marginTop: 6, color: '#fca5a5', fontSize: 10.5, fontFamily: 'monospace' }}>
            {fabricRefusal}
          </div>
        )}
        {fabricResp?.admitted && fabricResp.data && (
          <div data-testid="v3-fabric-result" style={{ marginTop: 6, color: '#c7d2fe', fontSize: 10.5, fontFamily: 'monospace' }}>
            {fabricResp.data.mode === 'custom_gdb_rsp'
              ? `packets=${String(fabricResp.data.packetsProcessed)} · finalPc=0x${Number(fabricResp.data.finalPc ?? 0).toString(16)} · replies=${JSON.stringify(fabricResp.data.replies)}`
              : `fabric=${String(fabricResp.data.name ?? '')} · masters=${String(fabricResp.data.masterCount ?? 0)} · slaves=${String(fabricResp.data.slaveCount ?? 0)} · rtlBytes=${String(fabricResp.data.verilogRtl ?? '').length}`}
          </div>
        )}
      </div>
    </div>
  );
}