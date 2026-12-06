import React, { useEffect } from 'react';
import type { LiveResponse } from '../../desktop/contracts.js';
import { publishLiveTelemetry } from '../../engine/liveTelemetry.js';
import { thermalColorHex } from '../../bays/board/physicsOverlay.mjs';

const cardStyle: React.CSSProperties = {
  background: '#0f141b',
  border: '1px solid #2b3544',
  borderRadius: 6,
  padding: '8px 10px',
  display: 'flex',
  flexDirection: 'column',
  gap: 6,
};

const metricGrid: React.CSSProperties = {
  display: 'grid',
  gridTemplateColumns: 'repeat(auto-fit, minmax(125px, 1fr))',
  gap: 6,
};

const metricBox: React.CSSProperties = {
  background: '#161d27',
  border: '1px solid #283241',
  borderRadius: 5,
  padding: '5px 8px',
};

function Metric({ label, value, accent }: { label: string; value: string; accent?: string }) {
  return (
    <div style={metricBox}>
      <div style={{ fontSize: 10, color: '#8fa0b4', textTransform: 'uppercase' }}>{label}</div>
      <div style={{ fontSize: 13, fontWeight: 700, fontFamily: 'monospace', color: accent ?? '#eceff4' }}>
        {value}
      </div>
    </div>
  );
}

function Badge({ text, tone }: { text: string; tone: 'ok' | 'warn' | 'err' | 'info' }) {
  const colors = {
    ok: { bg: 'rgba(34,197,94,0.16)', fg: '#86efac', bd: 'rgba(34,197,94,0.4)' },
    warn: { bg: 'rgba(245,158,11,0.16)', fg: '#fcd34d', bd: 'rgba(245,158,11,0.4)' },
    err: { bg: 'rgba(239,68,68,0.18)', fg: '#fca5a5', bd: 'rgba(239,68,68,0.45)' },
    info: { bg: 'rgba(56,189,248,0.15)', fg: '#7dd3fc', bd: 'rgba(56,189,248,0.38)' },
  }[tone];
  return (
    <span
      style={{
        display: 'inline-block',
        padding: '2px 7px',
        borderRadius: 4,
        fontSize: 10.5,
        fontWeight: 700,
        fontFamily: 'monospace',
        background: colors.bg,
        color: colors.fg,
        border: `1px solid ${colors.bd}`,
      }}
    >
      {text}
    </span>
  );
}

function SvgCurvePlot({
  xs,
  y1,
  y2,
  label1,
  label2,
  xUnit,
}: {
  xs: number[];
  y1: number[];
  y2?: number[];
  label1: string;
  label2?: string;
  xUnit: string;
}) {
  const w = 460;
  const h = 115;
  const pad = 14;
  if (xs.length < 2 || y1.length < 2) {
    return <div style={{ color: '#8fa0b4', fontSize: 11 }}>No waveform points captured.</div>;
  }
  const xMin = Math.min(...xs);
  const xMax = Math.max(...xs);
  const xSpan = Math.max(1e-12, xMax - xMin);

  const toPath = (ys: number[]) => {
    const yMin = Math.min(...ys);
    const yMax = Math.max(...ys);
    const ySpan = Math.max(1e-12, yMax - yMin);
    return ys
      .map((y, i) => {
        const px = pad + ((xs[i] - xMin) / xSpan) * (w - pad * 2);
        const py = h - pad - ((y - yMin) / ySpan) * (h - pad * 2);
        return `${i === 0 ? 'M' : 'L'}${px.toFixed(1)},${py.toFixed(1)}`;
      })
      .join(' ');
  };

  const y1Min = Math.min(...y1);
  const y1Max = Math.max(...y1);
  const y2Max = y2 && y2.length ? Math.max(...y2) : null;

  return (
    <div style={{ background: '#090d12', border: '1px solid #26303d', borderRadius: 5, padding: 6 }}>
      <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 10.5, fontFamily: 'monospace', marginBottom: 4 }}>
        <span style={{ color: '#38bdf8' }}>
          ● {label1} [{y1Min.toExponential(2)} .. {y1Max.toExponential(2)}]
        </span>
        {label2 && y2Max !== null && (
          <span style={{ color: '#f59e0b' }}>● {label2} (peak {y2Max.toExponential(2)})</span>
        )}
        <span style={{ color: '#8fa0b4' }}>
          {xMin.toFixed(2)}..{xMax.toFixed(2)} {xUnit}
        </span>
      </div>
      <svg viewBox={`0 0 ${w} ${h}`} style={{ width: '100%', height: 115, display: 'block' }}>
        {[0.25, 0.5, 0.75].map((f) => (
          <line key={f} x1={pad} x2={w - pad} y1={pad + f * (h - pad * 2)} y2={pad + f * (h - pad * 2)} stroke="#1e2733" strokeDasharray="3 3" />
        ))}
        <path d={toPath(y1)} fill="none" stroke="#38bdf8" strokeWidth="2" />
        {y2 && y2.length === xs.length && (
          <path d={toPath(y2)} fill="none" stroke="#f59e0b" strokeWidth="1.6" strokeDasharray="4 2" />
        )}
      </svg>
    </div>
  );
}

function asNum(v: unknown, fallback = 0): number {
  const n = Number(v);
  return Number.isFinite(n) ? n : fallback;
}

function hexCss(hex: number): string {
  return `#${hex.toString(16).padStart(6, '0')}`;
}

export function V6Instruments({
  tool,
  resp,
}: {
  tool: string;
  resp: LiveResponse | null;
}): React.ReactElement | null {
  useEffect(() => {
    if (!resp || !resp.admitted || !resp.data) return;
    const d = resp.data as Record<string, unknown>;
    if (tool === 'avr') {
      const bod = Array.isArray(d.bodEvents) ? d.bodEvents.length : 0;
      publishLiveTelemetry({
        source: 'AVR8',
        vddV: asNum(d.vCcV, 5.0),
        iRailMa: 12.4,
        tempC: 31.5,
        fault: bod > 0,
      });
    } else if (tool === 'pcb') {
      const reps = (Array.isArray(d.thermalReports) ? d.thermalReports : Array.isArray(d.thermal) ? d.thermal : []) as Array<Record<string, unknown>>;
      const maxT = reps.reduce((m, r) => Math.max(m, asNum(r.steady_temp_c ?? r.steadyTempC ?? r.final_temp_c, 25)), 25);
      const drc = Array.isArray(d.drcViolations) ? d.drcViolations : [];
      publishLiveTelemetry({
        source: 'PCB',
        vddV: 5.0,
        iRailMa: reps.length ? asNum(reps[0].current_a ?? reps[0].currentA, 0) * 1000 : 0,
        tempC: maxT,
        fault: maxT >= 105 || drc.length > 0,
      });
    } else if (tool === 'mech') {
      const motor = (d.motor ?? {}) as Record<string, unknown>;
      const enc = (d.enclosure ?? {}) as Record<string, unknown>;
      const tempC = asNum(enc.junction_temp_c ?? enc.junctionTempC, 25);
      const omega = asNum(motor.final_omega_rad_s ?? motor.finalOmegaRadS, 0);
      publishLiveTelemetry({
        source: 'MECH',
        vddV: 12.0,
        iRailMa: Math.abs(asNum(motor.final_current_a ?? motor.finalCurrentA, 0)) * 1000,
        tempC,
        fault: Math.abs(omega) < 0.05 || tempC > 105,
      });
    } else if (tool === 'mixed') {
      const soa = Array.isArray(d.soaViolations) ? d.soaViolations.length : 0;
      const therm = Array.isArray(d.thermalFlags) ? d.thermalFlags.length : 0;
      publishLiveTelemetry({
        source: 'MIXED',
        vddV: 5.0,
        iRailMa: soa > 0 ? 100.0 : 4.2,
        tempC: therm > 0 ? 115.0 : 29.0,
        fault: soa > 0 || therm > 0,
      });
    }
  }, [tool, resp]);

  if (!resp) return null;
  if (!resp.admitted) {
    return (
      <div data-testid="v6-instrument-panel" style={{ ...cardStyle, borderColor: '#ef4444' }}>
        <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
          <Badge text="REFUSED (FAIL-CLOSED)" tone="err" />
          <span style={{ color: '#fca5a5', fontFamily: 'monospace', fontSize: 11.5 }}>
            {resp.refusalReason ?? 'Request refused by kernel admission gate.'}
          </span>
        </div>
      </div>
    );
  }

  const d = (resp.data ?? {}) as Record<string, unknown>;

  if (tool === 'mixed') {
    const samples = (Array.isArray(d.samples) ? d.samples : []) as Array<Record<string, unknown>>;
    const xs = samples.map((s, i) => asNum(s.time_ps ?? s.timePs ?? i) / 1000);
    const ys = samples.map((s) => {
      const vs = (s.node_voltages_v ?? s.voltages_v ?? s.voltages) as number[] | Record<string, number> | undefined;
      if (Array.isArray(vs) && vs.length) return asNum(vs[0]);
      if (vs && typeof vs === 'object') return asNum(Object.values(vs)[0]);
      return asNum(s.v ?? s.voltage, 0);
    });
    const soa = Array.isArray(d.soaViolations) ? d.soaViolations : [];
    const therm = Array.isArray(d.thermalFlags) ? d.thermalFlags : [];
    return (
      <div data-testid="v6-instrument-panel" style={cardStyle}>
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
          <strong style={{ color: '#7dd3fc' }}>Mixed-Signal Oscilloscope ({String(d.preset ?? 'run')})</strong>
          <Badge text={soa.length || therm.length ? `SOA/THERMAL ALERTS: ${soa.length + therm.length}` : 'WITHIN SOA'} tone={soa.length || therm.length ? 'err' : 'ok'} />
        </div>
        <div style={metricGrid}>
          <Metric label="Analog Steps" value={String(d.analogSteps ?? 0)} />
          <Metric label="Digital Events" value={String(d.digitalEvents ?? 0)} />
          <Metric label="Rollbacks" value={String(d.thresholdRollbacks ?? 0)} />
          <Metric label="Samples" value={String(d.totalSamples ?? samples.length)} />
        </div>
        <SvgCurvePlot xs={xs} y1={ys} label1="Node 0 Voltage (V)" xUnit="ns" />
      </div>
    );
  }

  if (tool === 'avr') {
    const uart = String(d.usartTx ?? '');
    const bod = Array.isArray(d.bodEvents) ? d.bodEvents : [];
    return (
      <div data-testid="v6-instrument-panel" style={cardStyle}>
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
          <strong style={{ color: '#7dd3fc' }}>ATmega328P Live Monitor</strong>
          <Badge text={bod.length ? `BOD RESET (${bod.length})` : 'VCC NOMINAL'} tone={bod.length ? 'err' : 'ok'} />
        </div>
        <div style={metricGrid}>
          <Metric label="Cycles" value={String(d.cycles ?? 0)} />
          <Metric label="Instructions" value={String(d.instructionsExecuted ?? 0)} />
          <Metric label="VCC" value={`${asNum(d.vCcV, 5).toFixed(2)} V`} />
          <Metric label="ADC Code" value={String(d.adcLastCode ?? '—')} />
          <Metric label="PB5 (LED)" value={String(d.pb5Mode ?? 'Hi-Z')} accent="#86efac" />
          <Metric label="PD6 (PWM)" value={String(d.pd6Mode ?? 'Hi-Z')} accent="#fcd34d" />
        </div>
        <div style={{ background: '#05080b', border: '1px solid #26303d', borderRadius: 4, padding: '6px 8px', fontFamily: 'monospace', fontSize: 11.5 }}>
          <div style={{ fontSize: 9.5, color: '#64748b', marginBottom: 2 }}>USART0 SERIAL CONSOLE (TX)</div>
          <div style={{ color: '#86efac', whiteSpace: 'pre-wrap' }}>{uart || '(no serial bytes transmitted)'}</div>
        </div>
      </div>
    );
  }

  if (tool === 'pcb') {
    const reps = (Array.isArray(d.thermalReports) ? d.thermalReports : Array.isArray(d.thermal) ? d.thermal : []) as Array<Record<string, unknown>>;
    const drc = (Array.isArray(d.drcViolations) ? d.drcViolations : []) as Array<Record<string, unknown>>;
    const traces = (Array.isArray(d.traceParasitics) ? d.traceParasitics : []) as Array<Record<string, unknown>>;
    return (
      <div data-testid="v6-instrument-panel" style={cardStyle}>
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
          <strong style={{ color: '#7dd3fc' }}>PCB Thermal &amp; IPC-2221 DRC Inspector</strong>
          <Badge text={drc.length ? `${drc.length} DRC VIOLATION(S)` : 'DRC CLEAN'} tone={drc.length ? 'err' : 'ok'} />
        </div>
        <div style={metricGrid}>
          <Metric label="Traces Extracted" value={String(traces.length)} />
          <Metric label="Z0 (Trace 0)" value={traces[0] ? `${asNum(traces[0].z0_ohm ?? traces[0].z0Ohm).toFixed(1)} Ω` : '—'} />
          <Metric label="DRC Violations" value={String(drc.length)} accent={drc.length ? '#fca5a5' : '#86efac'} />
          <Metric label="Fab Seal" value={String(d.fabricationBundleSha256 ?? '').slice(0, 10) || '—'} />
        </div>
        {reps.length > 0 && (
          <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
            {reps.map((r, i) => {
              const temp = asNum(r.steady_temp_c ?? r.steadyTempC ?? r.final_temp_c, 25);
              const pct = Math.max(4, Math.min(100, ((temp - 20) / 130) * 100));
              const col = hexCss(thermalColorHex(temp));
              return (
                <div key={i} style={{ display: 'flex', alignItems: 'center', gap: 8, fontSize: 11, fontFamily: 'monospace' }}>
                  <span style={{ width: 95, color: '#cbd5e1' }}>{String(r.segment_id ?? r.segmentId ?? `Trace ${i}`)}</span>
                  <div style={{ flex: 1, height: 8, background: '#1e2733', borderRadius: 4, overflow: 'hidden' }}>
                    <div style={{ width: `${pct}%`, height: '100%', background: col }} />
                  </div>
                  <span style={{ width: 65, textAlign: 'right', color: temp >= 105 ? '#fca5a5' : '#eceff4' }}>{temp.toFixed(1)} °C</span>
                </div>
              );
            })}
          </div>
        )}
        {drc.length > 0 && (
          <div style={{ maxHeight: 90, overflow: 'auto', fontSize: 11, fontFamily: 'monospace' }}>
            {drc.map((v, i) => (
              <div key={i} style={{ padding: '3px 6px', borderBottom: '1px solid #1f2937', color: '#fca5a5' }}>
                [{String(v.rule ?? 'DRC')}] {String(v.message ?? '')}
              </div>
            ))}
          </div>
        )}
      </div>
    );
  }

  if (tool === 'packager') {
    const errPct = asNum(d.maxSpiceRelErrorPct);
    const bounce = asNum(d.ssoGroundBounceV);
    const alu = (d.aluCampaign ?? {}) as Record<string, unknown>;
    return (
      <div data-testid="v6-instrument-panel" style={cardStyle}>
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
          <strong style={{ color: '#7dd3fc' }}>.epic IC Signoff — {String(d.name ?? '')} ({String(d.footprint ?? '')})</strong>
          <Badge text={errPct <= 5 ? 'SPICE MATCH ≤ 5%' : 'SPICE DRIFT'} tone={errPct <= 5 ? 'ok' : 'warn'} />
        </div>
        <div style={metricGrid}>
          <Metric label="Max SPICE Error" value={`${errPct.toFixed(2)} %`} accent="#86efac" />
          <Metric label="SSO Ground Bounce" value={`${(bounce * 1000).toFixed(1)} mV`} accent={bounce > 0.2 ? '#fcd34d' : '#eceff4'} />
          <Metric label="Corners" value={Array.isArray(d.corners) ? d.corners.join(', ') : '—'} />
          <Metric label="ALU Signoff" value={String(alu.status ?? alu.verified_count ?? 'Pending')} />
        </div>
      </div>
    );
  }

  if (tool === 'mech') {
    const motor = (d.motor ?? {}) as Record<string, unknown>;
    const enc = (d.enclosure ?? {}) as Record<string, unknown>;
    const omega = asNum(motor.final_omega_rad_s ?? motor.finalOmegaRadS);
    const rpm = (omega * 60) / (2 * Math.PI);
    const tempC = asNum(enc.junction_temp_c ?? enc.junctionTempC, 25);
    const stalled = Math.abs(omega) < 0.05;
    return (
      <div data-testid="v6-instrument-panel" style={cardStyle}>
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
          <strong style={{ color: '#7dd3fc' }}>Symplectic Motor &amp; Thermal Enclosure</strong>
          <Badge text={stalled ? 'LOCKED ROTOR STALL' : 'RUNNING'} tone={stalled ? 'err' : 'ok'} />
        </div>
        <div style={metricGrid}>
          <Metric label="Speed (ω)" value={`${omega.toFixed(1)} rad/s`} />
          <Metric label="Tachometer" value={`${rpm.toFixed(0)} RPM`} accent="#7dd3fc" />
          <Metric label="Junction Temp" value={`${tempC.toFixed(1)} °C`} accent={tempC > 105 ? '#fca5a5' : '#86efac'} />
          <Metric label="Stall State" value={stalled ? 'STALLED' : 'NOMINAL'} accent={stalled ? '#fca5a5' : '#86efac'} />
        </div>
      </div>
    );
  }

  if (tool === 'cryo') {
    const line = (d.driveLine ?? {}) as Record<string, unknown>;
    const quenched = Boolean(line.quenched ?? line.mxc_quenched);
    return (
      <div data-testid="v6-instrument-panel" style={cardStyle}>
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
          <strong style={{ color: '#7dd3fc' }}>Dilution Cryostat &amp; RF Drive Stack (300 K → 15 mK)</strong>
          <Badge text={quenched ? 'MXC QUENCHED' : '15 mK LOCKED'} tone={quenched ? 'err' : 'ok'} />
        </div>
        <div style={metricGrid}>
          <Metric label="IQ Image Rejection" value={`${asNum(d.iqIrrDb).toFixed(1)} dB`} accent="#7dd3fc" />
          <Metric label="Total Attenuation" value={`${asNum(line.total_attenuation_db ?? line.totalAttenuationDb, 60).toFixed(1)} dB`} />
          <Metric label="MXC Heat Load" value={`${asNum(line.mxc_load_uw ?? line.mxcLoadUw).toFixed(2)} µW`} />
          <Metric label="Quench Guard" value={quenched ? 'TRIPPED' : 'SAFE'} accent={quenched ? '#fca5a5' : '#86efac'} />
        </div>
      </div>
    );
  }

  if (tool === 'hil') {
    const p = (d.passport ?? {}) as Record<string, unknown>;
    const tier = String(p.tier ?? p.badge ?? 'QUARANTINED');
    const ok = /tier4|calibrated|verified/i.test(tier) && !Boolean(p.quarantined);
    return (
      <div data-testid="v6-instrument-panel" style={cardStyle}>
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
          <strong style={{ color: '#7dd3fc' }}>Bayesian HIL Calibration Passport</strong>
          <Badge text={tier.toUpperCase()} tone={ok ? 'ok' : 'warn'} />
        </div>
        <div style={metricGrid}>
          <Metric label="Posterior RMSE" value={asNum(p.rmse ?? p.holdout_rmse).toExponential(2)} />
          <Metric label="Bias Estimate" value={asNum(p.posterior_bias_mean ?? p.bias).toExponential(2)} />
          <Metric label="Status" value={ok ? 'ADMITTED' : 'QUARANTINED'} accent={ok ? '#86efac' : '#fcd34d'} />
        </div>
      </div>
    );
  }

  if (tool === 'custom') {
    const vs = (Array.isArray(d.voltagesV) ? d.voltagesV : []) as number[];
    const is = (Array.isArray(d.currentsA) ? d.currentsA : []) as number[];
    const gs = (Array.isArray(d.conductancesS) ? d.conductancesS : []) as number[];
    return (
      <div data-testid="v6-instrument-panel" style={cardStyle}>
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
          <strong style={{ color: '#7dd3fc' }}>Forward-Mode AD Curve Tracer — {String(d.name ?? 'device')}</strong>
          <Badge text={String(d.deviceProvenance ?? 'USER_DEFINED_UNVALIDATED_MODEL')} tone="warn" />
        </div>
        <SvgCurvePlot xs={vs} y1={is} y2={gs} label1="I(V) [A]" label2="dI/dV [S]" xUnit="V" />
      </div>
    );
  }

  return null;
}