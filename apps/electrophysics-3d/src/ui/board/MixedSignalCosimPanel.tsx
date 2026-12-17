import React, { useEffect, useRef, useState } from 'react';
import { kernelClient } from '../../desktop/kernelClient.js';
import { publishLiveTelemetry } from '../../engine/liveTelemetry.js';
import { store, flashToast } from '../../state/store.js';
import { COSIM_PRESETS, formatCosimTime } from '../../bays/board/cosimPresets.mjs';

interface Props {
  supplyV: number;
}

interface CosimSample {
  timePs: number;
  vDrvV: number;
  vOutV: number;
  iPinMa: number;
  powerMw: number;
  tempC: number;
}

interface CosimMetrics {
  vDrvMinV: number;
  vDrvMaxV: number;
  vOutMinV: number;
  vOutMaxV: number;
  vOutMeanV: number;
  vOutRippleV: number;
  steadyWindowMeanV: number;
  peakPinCurrentMa: number;
  rmsLoadCurrentMa: number;
  meanPowerMw: number;
  peakPowerMw: number;
  ambientTempC: number;
  peakTransientTempC: number;
  steadyStateTempC: number;
  thermalMarginC: number;
}

interface CosimResult {
  driverKind: string;
  loadTopology: string;
  pinName: string;
  moduleName: string | null;
  availableRtlProbes: string[];
  endPs: number;
  digitalEdges: number;
  analogSteps: number;
  waveformSha256: string;
  soaViolations: Array<{ code?: string; pin_id?: string; message?: string }>;
  metrics: CosimMetrics;
  samples: CosimSample[];
}

export function MixedSignalCosimPanel({ supplyV }: Props): React.ReactElement {
  const savedMs = store.get().studioConfigs?.mixedSignal;
  const [presetId, setPresetId] = useState<string>(savedMs?.presetId ?? 'avr_pwm_rc');
  const [driverKind, setDriverKind] = useState<'avr_pwm' | 'verilog_rtl'>(savedMs?.driverKind ?? 'avr_pwm');
  const [loadTopology, setLoadTopology] = useState<'rc_lowpass' | 'rc_divider' | 'rl_inductive'>(savedMs?.loadTopology ?? 'rc_lowpass');
  const [pwmDuty, setPwmDuty] = useState<number>(savedMs?.pwmDuty ?? 127);
  const [rOhm, setROhm] = useState<number>(savedMs?.rOhm ?? 1000);
  const [cNf, setCNf] = useState<number>(savedMs?.cNf ?? 47);
  const [lUh, setLUh] = useState<number>(savedMs?.lUh ?? 100);
  const [vddV, setVddV] = useState<number>(savedMs?.vddV ?? (supplyV > 0 ? supplyV : 5.0));
  const [rThetaCW, setRThetaCW] = useState<number>(savedMs?.rThetaCW ?? 65);
  const [verilogSource, setVerilogSource] = useState<string>(savedMs?.verilogSource ?? COSIM_PRESETS[2].verilogSource);
  const [rtlOutputPin, setRtlOutputPin] = useState<string>(savedMs?.rtlOutputPin ?? 'q');
  const msOpenedSeqRef = useRef<number>(store.get().projectStatus?.seq ?? 0);
  useEffect(() => {
    const nextCfg = { presetId, driverKind, loadTopology, pwmDuty, rOhm, cNf, lUh, vddV, rThetaCW, verilogSource, rtlOutputPin };
    const cur = store.get().studioConfigs ?? {};
    if (JSON.stringify(cur.mixedSignal) !== JSON.stringify(nextCfg)) {
      store.set({ studioConfigs: { ...cur, mixedSignal: nextCfg } });
    }
  }, [presetId, driverKind, loadTopology, pwmDuty, rOhm, cNf, lUh, vddV, rThetaCW, verilogSource, rtlOutputPin]);
  useEffect(() => store.subscribe(() => {
    const st = store.get();
    if (st.projectStatus?.kind === 'opened' && st.projectStatus.seq !== msOpenedSeqRef.current) {
      msOpenedSeqRef.current = st.projectStatus.seq;
      const cfg = st.studioConfigs?.mixedSignal;
      if (!cfg) return;
      setPresetId(cfg.presetId);
      setDriverKind(cfg.driverKind);
      setLoadTopology(cfg.loadTopology);
      setPwmDuty(cfg.pwmDuty);
      setROhm(cfg.rOhm);
      setCNf(cfg.cNf);
      setLUh(cfg.lUh);
      setVddV(cfg.vddV);
      setRThetaCW(cfg.rThetaCW);
      setVerilogSource(cfg.verilogSource);
      setRtlOutputPin(cfg.rtlOutputPin);
    }
  }), []);
  const [showThermalOverlay, setShowThermalOverlay] = useState<boolean>(true);
  const [running, setRunning] = useState<boolean>(false);
  const [error, setError] = useState<string | null>(null);
  const [result, setResult] = useState<CosimResult | null>(null);

  const runCosim = async (overrides?: {
    driverKind?: 'avr_pwm' | 'verilog_rtl';
    loadTopology?: 'rc_lowpass' | 'rc_divider' | 'rl_inductive';
    pwmDuty?: number;
    rOhm?: number;
    cF?: number;
    lH?: number;
    vddV?: number;
    rThetaCW?: number;
    verilogSource?: string;
    rtlOutputPin?: string;
  }): Promise<void> => {
    const dk = overrides?.driverKind ?? driverKind;
    const topo = overrides?.loadTopology ?? loadTopology;
    const duty = overrides?.pwmDuty ?? pwmDuty;
    const r = overrides?.rOhm ?? rOhm;
    const c = overrides?.cF ?? (dk === 'verilog_rtl' ? cNf * 1e-12 : cNf * 1e-9);
    const l = overrides?.lH ?? lUh * 1e-6;
    const vdd = overrides?.vddV ?? vddV;
    const rth = overrides?.rThetaCW ?? rThetaCW;
    const vsrc = overrides?.verilogSource ?? verilogSource;
    const pin = overrides?.rtlOutputPin ?? rtlOutputPin;

    setRunning(true);
    setError(null);
    try {
      const resp = await kernelClient.dispatch('board', {
        kind: 'mixedSignalCosim',
        driverKind: dk,
        loadTopology: topo,
        pwmDuty: duty,
        avrCycles: 3840,
        vddV: vdd,
        rOhm: r,
        cF: c,
        lH: l,
        rThetaCW: rth,
        clockPeriodPs: 20000,
        verilogSource: dk === 'verilog_rtl' ? vsrc : null,
        rtlOutputPin: dk === 'verilog_rtl' && pin.trim() ? pin.trim() : null,
      });
      if (!resp.admitted || !resp.data) {
        setError(resp.reason ?? 'Mixed-signal co-simulation refused');
        return;
      }
      const data = resp.data as unknown as CosimResult;
      setResult(data);
      publishLiveTelemetry({
        source: 'BOARD',
        vddV: vdd,
        iRailMa: data.metrics.rmsLoadCurrentMa,
        tempC: data.metrics.steadyStateTempC,
        fault: data.soaViolations.length > 0,
        probeNet: `cosim:${data.pinName}`,
        probeV: data.metrics.steadyWindowMeanV,
      });
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setRunning(false);
    }
  };

  useEffect(() => {
    void runCosim();
  }, []);

  const applyPreset = (id: string): void => {
    setPresetId(id);
    const p = COSIM_PRESETS.find((x) => x.id === id);
    if (!p) return;
    const dk = p.driverKind as 'avr_pwm' | 'verilog_rtl';
    const topo = p.loadTopology as 'rc_lowpass' | 'rc_divider' | 'rl_inductive';
    setDriverKind(dk);
    setLoadTopology(topo);
    setPwmDuty(p.pwmDuty);
    setROhm(p.rOhm);
    setCNf(dk === 'verilog_rtl' ? p.cF * 1e12 : p.cF * 1e9);
    setLUh(p.lH * 1e6);
    setVddV(p.vddV);
    setRThetaCW(p.rThetaCW);
    if (p.verilogSource) setVerilogSource(p.verilogSource);
    setRtlOutputPin(p.rtlOutputPin);
    void runCosim({
      driverKind: dk,
      loadTopology: topo,
      pwmDuty: p.pwmDuty,
      rOhm: p.rOhm,
      cF: p.cF,
      lH: p.lH,
      vddV: p.vddV,
      rThetaCW: p.rThetaCW,
      verilogSource: p.verilogSource || verilogSource,
      rtlOutputPin: p.rtlOutputPin,
    });
  };

  const renderOscilloscope = (res: CosimResult): React.ReactElement => {
    const W = 310;
    const H = 128;
    const padL = 28;
    const padR = 8;
    const padT = 10;
    const padB = 18;
    const pw = W - padL - padR;
    const ph = H - padT - padB;
    const pts = res.samples;
    const maxT = Math.max(1, res.endPs);
    const vMax = Math.max(vddV * 1.15, res.metrics.vOutMaxV * 1.1, 1.0);
    const vMin = Math.min(0, res.metrics.vOutMinV * 1.1);
    const vSpan = Math.max(0.5, vMax - vMin);

    const tMin = Math.min(res.metrics.ambientTempC, res.metrics.peakTransientTempC) - 0.05;
    const tMax = Math.max(res.metrics.ambientTempC + 0.2, res.metrics.peakTransientTempC + 0.05);
    const tSpan = Math.max(0.1, tMax - tMin);

    const xOf = (t: number) => padL + (t / maxT) * pw;
    const yV = (v: number) => padT + ph - ((v - vMin) / vSpan) * ph;
    const yT = (temp: number) => padT + ph - ((temp - tMin) / tSpan) * ph;

    const drvPath = pts.map((p, i) => `${i === 0 ? 'M' : 'L'}${xOf(p.timePs).toFixed(1)},${yV(p.vDrvV).toFixed(1)}`).join(' ');
    const outPath = pts.map((p, i) => `${i === 0 ? 'M' : 'L'}${xOf(p.timePs).toFixed(1)},${yV(p.vOutV).toFixed(1)}`).join(' ');
    const tempPath = pts.map((p, i) => `${i === 0 ? 'M' : 'L'}${xOf(p.timePs).toFixed(1)},${yT(p.tempC).toFixed(1)}`).join(' ');

    return (
      <svg
        data-testid="track4a-cosim-scope-svg"
        viewBox={`0 0 ${W} ${H}`}
        style={{ width: '100%', height: 132, background: '#0b0c0f', border: '1px solid rgba(255,255,255,0.09)', borderRadius: 5 }}
      >
        {[0, 0.25, 0.5, 0.75, 1].map((f) => {
          const y = padT + ph * f;
          const v = vMax - f * vSpan;
          return (
            <g key={f}>
              <line x1={padL} y1={y} x2={W - padR} y2={y} stroke="#172334" strokeWidth={1} />
              <text x={2} y={y + 3} fill="#64748b" fontSize={8} fontFamily="monospace">
                {v.toFixed(1)}V
              </text>
            </g>
          );
        })}
        <path d={drvPath} fill="none" stroke="#38bdf8" strokeWidth={1.1} opacity={0.75} />
        <path d={outPath} fill="none" stroke="#fbbf24" strokeWidth={1.8} />
        {showThermalOverlay && (
          <path d={tempPath} fill="none" stroke="#f87171" strokeWidth={1.2} strokeDasharray="3,2" />
        )}
        <text x={padL} y={H - 4} fill="#94a3b8" fontSize={8} fontFamily="monospace">
          0
        </text>
        <text x={W - padR - 42} y={H - 4} fill="#94a3b8" fontSize={8} fontFamily="monospace">
          {formatCosimTime(res.endPs)}
        </text>
      </svg>
    );
  };

  return (
    <div data-testid="track4a-cosim-panel" style={boxStyle}>
      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 6 }}>
        <span style={hdrStyle}>MIXED-SIGNAL CO-SIM BRIDGE (AVR / RTL -&gt; ANALOG)</span>
        <button
          data-testid="track4a-open-bench-scope-btn"
          onClick={() => {
            store.set({ dockOpen: true, dockTab: 'scope' });
            flashToast('Opened Bench Oscilloscope with live co-sim telemetry');
          }}
          style={miniBtn}
        >
          Bench Scope
        </button>
      </div>

      <div style={{ display: 'flex', gap: 5, marginBottom: 6 }}>
        <select
          data-testid="track4a-cosim-preset"
          value={presetId}
          onChange={(e) => applyPreset(e.target.value)}
          style={{ ...inputStyle, flex: 1 }}
        >
          {COSIM_PRESETS.map((p) => (
            <option key={p.id} value={p.id}>
              {p.label}
            </option>
          ))}
        </select>
        <button
          data-testid="track4a-cosim-run-btn"
          disabled={running}
          onClick={() => void runCosim()}
          style={{ ...miniBtn, background: '#0369a1', borderColor: '#38bdf8', color: '#fff', fontWeight: 700 }}
        >
          {running ? 'Solving...' : 'Run Co-Sim'}
        </button>
      </div>

      <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 5, marginBottom: 6 }}>
        <label style={lblStyle}>
          Driver
          <select
            data-testid="track4a-driver-select"
            value={driverKind}
            onChange={(e) => setDriverKind(e.target.value as 'avr_pwm' | 'verilog_rtl')}
            style={inputStyle}
          >
            <option value="avr_pwm">ATmega328P Timer0 PWM</option>
            <option value="verilog_rtl">Verilog-2005 RTL Synth</option>
          </select>
        </label>
        <label style={lblStyle}>
          Analog Load
          <select
            data-testid="track4a-load-select"
            value={loadTopology}
            onChange={(e) => setLoadTopology(e.target.value as 'rc_lowpass' | 'rc_divider' | 'rl_inductive')}
            style={inputStyle}
          >
            <option value="rc_lowpass">RC Low-Pass</option>
            <option value="rc_divider">RC + Bleed Divider</option>
            <option value="rl_inductive">RL Inductive</option>
          </select>
        </label>
      </div>

      {driverKind === 'avr_pwm' ? (
        <div style={{ marginBottom: 6 }}>
          <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 10.5, color: '#cbd5e1' }}>
            <span>OCR0A PWM Duty ({Math.round(((pwmDuty + 1) / 256) * 100)}%)</span>
            <span style={{ fontFamily: 'monospace' }}>OCR0A={pwmDuty}/255</span>
          </div>
          <input
            data-testid="track4a-pwm-duty-slider"
            type="range"
            min={8}
            max={248}
            value={pwmDuty}
            onChange={(e) => setPwmDuty(Number(e.target.value))}
            style={{ width: '100%' }}
          />
        </div>
      ) : (
        <div style={{ marginBottom: 6 }}>
          <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 3 }}>
            <span style={{ fontSize: 10, color: '#94a3b8' }}>Verilog-2005 RTL Source (ep-logic)</span>
            <input
              data-testid="track4a-rtl-pin-input"
              value={rtlOutputPin}
              onChange={(e) => setRtlOutputPin(e.target.value)}
              placeholder="output pin"
              style={{ ...inputStyle, width: 76 }}
            />
          </div>
          <textarea
            data-testid="track4a-rtl-editor"
            rows={4}
            value={verilogSource}
            onChange={(e) => setVerilogSource(e.target.value)}
            style={{ ...inputStyle, width: '100%', boxSizing: 'border-box', resize: 'vertical', fontSize: 10 }}
          />
        </div>
      )}

      <div style={{ display: 'grid', gridTemplateColumns: 'repeat(4, 1fr)', gap: 4, marginBottom: 6 }}>
        <label style={lblStyle}>
          VDD (V)
          <input type="number" step="0.1" value={vddV} onChange={(e) => setVddV(Number(e.target.value) || 5)} style={inputStyle} />
        </label>
        <label style={lblStyle}>
          R (Ohm)
          <input type="number" value={rOhm} onChange={(e) => setROhm(Number(e.target.value) || 1000)} style={inputStyle} />
        </label>
        {loadTopology === 'rl_inductive' ? (
          <label style={lblStyle}>
            L (uH)
            <input type="number" value={lUh} onChange={(e) => setLUh(Number(e.target.value) || 100)} style={inputStyle} />
          </label>
        ) : (
          <label style={lblStyle}>
            C ({driverKind === 'verilog_rtl' ? 'pF' : 'nF'})
            <input type="number" value={cNf} onChange={(e) => setCNf(Number(e.target.value) || 10)} style={inputStyle} />
          </label>
        )}
        <label style={lblStyle}>
          Rth (C/W)
          <input type="number" value={rThetaCW} onChange={(e) => setRThetaCW(Number(e.target.value) || 65)} style={inputStyle} />
        </label>
      </div>

      <label style={{ display: 'flex', alignItems: 'center', gap: 5, fontSize: 10.5, color: '#cbd5e1', marginBottom: 6 }}>
        <input
          data-testid="track4a-thermal-overlay-toggle"
          type="checkbox"
          checked={showThermalOverlay}
          onChange={(e) => setShowThermalOverlay(e.target.checked)}
        />
        Overlay Thermal Trajectory (T_load C) on Oscilloscope
      </label>

      {error && (
        <div
          data-testid="track4a-cosim-error"
          style={{
            background: 'rgba(239,68,68,0.18)',
            border: '1px solid rgba(239,68,68,0.6)',
            color: '#fca5a5',
            borderRadius: 5,
            padding: '5px 7px',
            fontFamily: 'monospace',
            fontSize: 10.5,
            marginBottom: 6,
          }}
        >
          {error}
        </div>
      )}

      {result && (
        <div>
          {renderOscilloscope(result)}
          <div style={{ display: 'flex', gap: 8, fontSize: 9.5, fontFamily: 'monospace', marginTop: 3, marginBottom: 5 }}>
            <span style={{ color: '#38bdf8' }}>-- V_drv ({result.pinName})</span>
            <span style={{ color: '#fbbf24' }}>-- V_out (analog)</span>
            {showThermalOverlay && <span style={{ color: '#f87171' }}>.. T_load (C)</span>}
          </div>
          <div
            data-testid="track4a-cosim-metrics"
            style={{
              background: '#08101c',
              border: '1px solid #1e293b',
              borderRadius: 5,
              padding: '5px 7px',
              fontFamily: 'monospace',
              fontSize: 10,
              lineHeight: 1.5,
              color: '#cbd5e1',
            }}
          >
            <div>
              V_out steady: <b style={{ color: '#fbbf24' }}>{result.metrics.steadyWindowMeanV.toFixed(2)} V</b> | Ripple:{' '}
              <b>{(result.metrics.vOutRippleV * 1000).toFixed(1)} mV</b> | Edges: <b>{result.digitalEdges}</b>
            </div>
            <div>
              I_rms: <b>{result.metrics.rmsLoadCurrentMa.toFixed(2)} mA</b> | P_avg:{' '}
              <b>{result.metrics.meanPowerMw.toFixed(2)} mW</b> | T_ss:{' '}
              <b style={{ color: result.metrics.steadyStateTempC > 85 ? '#f87171' : '#86efac' }}>
                {result.metrics.steadyStateTempC.toFixed(2)} C
              </b>
            </div>
            <div style={{ color: '#64748b' }}>
              SOA: {result.soaViolations.length === 0 ? 'CLEAN' : `${result.soaViolations.length} ALERT`} | SHA:{' '}
              {result.waveformSha256.slice(0, 12)}
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

const boxStyle: React.CSSProperties = {
  background: 'rgba(13,19,30,0.78)',
  border: '1px solid #243247',
  borderRadius: 6,
  padding: '6px 8px',
  marginBottom: 8,
};
const hdrStyle: React.CSSProperties = {
  fontSize: 10,
  fontWeight: 700,
  color: '#38bdf8',
  letterSpacing: 0.4,
};
const lblStyle: React.CSSProperties = {
  display: 'flex',
  flexDirection: 'column',
  gap: 2,
  fontSize: 10,
  color: '#94a3b8',
};
const inputStyle: React.CSSProperties = {
  background: '#141518',
  color: '#eceff4',
  border: '1px solid #2b3a4f',
  borderRadius: 4,
  padding: '3px 5px',
  fontSize: 10.5,
  fontFamily: 'monospace',
};
const miniBtn: React.CSSProperties = {
  background: '#1c2635',
  color: '#eceff4',
  border: '1px solid #3a4a60',
  borderRadius: 5,
  padding: '3px 7px',
  fontSize: 10.5,
  cursor: 'pointer',
};