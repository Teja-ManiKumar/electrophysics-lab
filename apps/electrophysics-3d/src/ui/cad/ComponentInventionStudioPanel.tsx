import React, { useMemo, useState } from 'react';
import { kernelClient } from '../../desktop/kernelClient.js';
import type { LiveResponse } from '../../desktop/contracts.js';
import {
  COMPONENT_INVENTION_PRESETS,
  PROGRESSIVE_AGING_PRESETS,
  SUPPORTED_SI_UNITS,
  exportInventedComponentBundle,
  validateAgingGraphDraft,
  validateComponentInventionDraft,
  type AgingComponentDraft,
  type AgingMechanismKind,
  type ComponentInventionDraft,
  type ProgressiveAgingDraft,
} from '../../bays/cad/componentInventionModel.mjs';

interface UnitCheckRow {
  equation: string;
  expected: string;
  inferred: string;
  ok: boolean;
}

interface DcSweepPoint {
  vSweepV: number;
  currents: Record<string, number>;
  jacobianDiDv: Record<string, number>;
  powerW: number;
}

interface TransientPoint {
  timeS: number;
  vDriveV: number;
  currents: Record<string, number>;
  states: Record<string, number>;
  algebraicVars: Record<string, number>;
  powerW: number;
}

interface InventionReportData {
  provenance: string;
  name: string;
  terminals: string[];
  unitChecks: UnitCheckRow[];
  dcSweep: DcSweepPoint[];
  transientTrace: TransientPoint[];
  maxKclResidualA: number;
  maxPowerW: number;
}

interface AgingCompSummary {
  id: string;
  mechanism: AgingMechanismKind;
  blechImmortal: boolean;
  initialMttfHours: number | null;
  finalDamage: number;
  finalTempC: number;
  finalResistanceOhm: number;
  vthShiftV: number;
  failed: boolean;
  failureMode: string | null;
  failureTimeHours: number | null;
  remainingUsefulLifeHours: number | null;
}

interface AgingCascadeEvent {
  timeHours: number;
  componentId: string;
  mode: string;
  causedBy: string | null;
  tempC: number;
  damage: number;
}

interface AgingTrajectoryPoint {
  timeHours: number;
  damage: Record<string, number>;
  tempC: Record<string, number>;
}

interface AgingReportData {
  horizonHours: number;
  failedCount: number;
  firstFailureHours: number | null;
  components: AgingCompSummary[];
  faultCascade: AgingCascadeEvent[];
  trajectory: AgingTrajectoryPoint[];
}

const inputStyle: React.CSSProperties = {
  background: '#0c1118',
  color: '#d8e3f0',
  border: '1px solid #2b384a',
  borderRadius: 4,
  padding: '4px 7px',
  fontSize: 11.5,
  fontFamily: 'monospace',
};

const btnStyle: React.CSSProperties = {
  background: '#162130',
  color: '#d8e3f0',
  border: '1px solid #355070',
  borderRadius: 4,
  padding: '4px 9px',
  fontSize: 11.5,
  cursor: 'pointer',
};

const runBtnStyle: React.CSSProperties = {
  ...btnStyle,
  background: '#1b4965',
  borderColor: '#62b6cb',
  fontWeight: 600,
};

const TRACE_COLORS = ['#62d0ff', '#f0a94f', '#7ee787', '#ff7b72', '#d2a8ff', '#ffa657'];

function cloneDraft<T>(v: T): T {
  return JSON.parse(JSON.stringify(v)) as T;
}

function downloadJson(filename: string, content: string): void {
  const blob = new Blob([content], { type: 'application/json;charset=utf-8' });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 2000);
}

function MiniLineChart({
  title,
  xLabel,
  series,
}: {
  title: string;
  xLabel: string;
  series: Array<{ label: string; color: string; points: Array<{ x: number; y: number }> }>;
}): React.ReactElement {
  const W = 420;
  const H = 148;
  const padL = 42;
  const padR = 12;
  const padT = 20;
  const padB = 22;

  const allPts = series.flatMap((s) => s.points);
  if (allPts.length < 2) {
    return (
      <div style={{ background: '#0a0f16', border: '1px solid #243040', borderRadius: 6, padding: 10, fontSize: 11, color: '#7e93ab' }}>
        {title}: run solver to plot curve
      </div>
    );
  }

  let xMin = Infinity;
  let xMax = -Infinity;
  let yMin = Infinity;
  let yMax = -Infinity;
  for (const p of allPts) {
    if (p.x < xMin) xMin = p.x;
    if (p.x > xMax) xMax = p.x;
    if (p.y < yMin) yMin = p.y;
    if (p.y > yMax) yMax = p.y;
  }
  const xSpan = Math.max(1e-12, xMax - xMin);
  const ySpan = Math.max(1e-12, yMax - yMin);

  const sx = (x: number) => padL + ((x - xMin) / xSpan) * (W - padL - padR);
  const sy = (y: number) => H - padB - ((y - yMin) / ySpan) * (H - padT - padB);

  return (
    <div style={{ background: '#0a0f16', border: '1px solid #243040', borderRadius: 6, padding: 8 }}>
      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 4, fontSize: 11 }}>
        <strong style={{ color: '#c9d7e8' }}>{title}</strong>
        <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
          {series.map((s) => (
            <span key={s.label} style={{ color: s.color, fontFamily: 'monospace' }}>
              ■ {s.label}
            </span>
          ))}
        </div>
      </div>
      <svg viewBox={`0 0 ${W} ${H}`} style={{ width: '100%', height: 148, display: 'block' }}>
        <line x1={padL} y1={padT} x2={padL} y2={H - padB} stroke="#2c3a4c" strokeWidth="1" />
        <line x1={padL} y1={H - padB} x2={W - padR} y2={H - padB} stroke="#2c3a4c" strokeWidth="1" />
        <text x={padL - 4} y={padT + 8} textAnchor="end" fontSize="9" fill="#8ea4bc" fontFamily="monospace">
          {yMax.toExponential(1)}
        </text>
        <text x={padL - 4} y={H - padB} textAnchor="end" fontSize="9" fill="#8ea4bc" fontFamily="monospace">
          {yMin.toExponential(1)}
        </text>
        <text x={padL} y={H - 5} fontSize="9" fill="#8ea4bc" fontFamily="monospace">
          {xMin.toPrecision(3)}
        </text>
        <text x={(padL + W - padR) / 2} y={H - 5} textAnchor="middle" fontSize="9" fill="#6f87a2">
          {xLabel}
        </text>
        <text x={W - padR} y={H - 5} textAnchor="end" fontSize="9" fill="#8ea4bc" fontFamily="monospace">
          {xMax.toPrecision(3)}
        </text>
        {series.map((s) => {
          const d = s.points
            .map((p, idx) => `${idx === 0 ? 'M' : 'L'}${sx(p.x).toFixed(1)},${sy(p.y).toFixed(1)}`)
            .join(' ');
          return <path key={s.label} d={d} fill="none" stroke={s.color} strokeWidth="1.8" />;
        })}
      </svg>
    </div>
  );
}

export function ComponentInventionStudioPanel({
  mode,
}: {
  mode: 'invention' | 'aging';
}): React.ReactElement {
  // --- Sec. 9 & 10: Component Invention Studio state ---
  const [invPresetId, setInvPresetId] = useState<string>('memristor_ode_dae');
  const [invDraft, setInvDraft] = useState<ComponentInventionDraft>(() =>
    cloneDraft(COMPONENT_INVENTION_PRESETS.memristor_ode_dae.request),
  );
  const [invBusy, setInvBusy] = useState(false);
  const [invError, setInvError] = useState<string | null>(null);
  const [invResp, setInvResp] = useState<LiveResponse | null>(null);
  const [vaSource, setVaSource] = useState<string>(
    'module va_diode(a, k);\n  inout a, k;\n  electrical a, k;\n  parameter real Is = 1e-14 from (0.0:inf);\n  parameter real Cjo = 1e-12 from [0.0:inf);\n  real vd, id;\n  analog begin\n    vd = V(a, k);\n    id = Is * (limexp(vd / $vt) - 1.0);\n    I(a, k) <+ id + ddt(Cjo * vd);\n  end\nendmodule'
  );
  const [vaBusy, setVaBusy] = useState(false);
  const [vaError, setVaError] = useState<string | null>(null);
  const [vaSummary, setVaSummary] = useState<string | null>(null);

  const runVerilogACompile = async () => {
    setVaError(null);
    setVaBusy(true);
    try {
      const resp = await kernelClient.dispatch('silicon', {
        kind: 'verilogACompile',
        source: vaSource,
        vStart: 0.0,
        vStop: 0.8,
        points: 17,
        acFreqHz: 1e6,
      });
      if (!resp.admitted || !resp.data) {
        setVaSummary(null);
        setVaError(resp.reason ?? 'Verilog-A compile refused');
      } else {
        const d = resp.data as {
          moduleName?: string;
          ssaOpCount?: number;
          maxJacobianFdRelErr?: number;
          maxKclResidual?: number;
          acY00ImS?: number;
        };
        setVaSummary(
          `Compiled ${String(d.moduleName ?? 'va')} · SSA ops=${String(d.ssaOpCount ?? 0)} · ` +
            `AD-vs-FD err=${Number(d.maxJacobianFdRelErr ?? 0).toExponential(2)} · ` +
            `KCL=${Number(d.maxKclResidual ?? 0).toExponential(1)} · Im(Y00)=${Number(d.acY00ImS ?? 0).toExponential(2)} S`
        );
      }
    } catch (e) {
      setVaError(e instanceof Error ? e.message : String(e));
    } finally {
      setVaBusy(false);
    }
  };

  // --- Sec. 14: Progressive Aging & Fault-Propagation state ---
  const [agingPresetId, setAgingPresetId] = useState<string>('redundant_power_rail_em');
  const [agingDraft, setAgingDraft] = useState<ProgressiveAgingDraft>(() =>
    cloneDraft(PROGRESSIVE_AGING_PRESETS.redundant_power_rail_em.request),
  );
  const [agingBusy, setAgingBusy] = useState(false);
  const [agingError, setAgingError] = useState<string | null>(null);
  const [agingResp, setAgingResp] = useState<LiveResponse | null>(null);

  const invReport = useMemo<InventionReportData | null>(() => {
    if (!invResp?.admitted || !invResp.data) return null;
    return invResp.data as unknown as InventionReportData;
  }, [invResp]);

  const agingReport = useMemo<AgingReportData | null>(() => {
    if (!agingResp?.admitted || !agingResp.data) return null;
    return agingResp.data as unknown as AgingReportData;
  }, [agingResp]);

  const selectInvPreset = (id: string) => {
    const preset = COMPONENT_INVENTION_PRESETS[id];
    if (!preset) return;
    setInvPresetId(id);
    setInvDraft(cloneDraft(preset.request));
    setInvError(null);
  };

  const runComponentInvention = async () => {
    setInvError(null);
    const check = validateComponentInventionDraft(invDraft);
    if (!check.valid) {
      setInvError(`Fail-closed validation: ${check.errors.join(' | ')}`);
      return;
    }
    setInvBusy(true);
    try {
      const resp = await kernelClient.dispatch('cad', {
        kind: 'componentInventionSim',
        ...invDraft,
      });
      setInvResp(resp);
      if (!resp.admitted) {
        setInvError(resp.reason ?? 'Component invention request refused fail-closed');
      }
    } catch (e) {
      setInvError(e instanceof Error ? e.message : String(e));
    } finally {
      setInvBusy(false);
    }
  };

  const selectAgingPreset = (id: string) => {
    const preset = PROGRESSIVE_AGING_PRESETS[id];
    if (!preset) return;
    setAgingPresetId(id);
    setAgingDraft(cloneDraft(preset.request));
    setAgingError(null);
  };

  const runProgressiveAging = async () => {
    setAgingError(null);
    const check = validateAgingGraphDraft(agingDraft);
    if (!check.valid) {
      setAgingError(`Fail-closed validation: ${check.errors.join(' | ')}`);
      return;
    }
    setAgingBusy(true);
    try {
      const resp = await kernelClient.dispatch('cad', {
        kind: 'progressiveAgingSim',
        ...agingDraft,
      });
      setAgingResp(resp);
      if (!resp.admitted) {
        setAgingError(resp.reason ?? 'Progressive aging simulation refused fail-closed');
      }
    } catch (e) {
      setAgingError(e instanceof Error ? e.message : String(e));
    } finally {
      setAgingBusy(false);
    }
  };

  if (mode === 'invention') {
    const sweepTerm = invDraft.sweepTerminal || invDraft.component.terminals[0] || 'a';
    const dcSeries = invReport
      ? [
          {
            label: `I(${sweepTerm}) [A]`,
            color: '#62d0ff',
            points: invReport.dcSweep.map((p) => ({ x: p.vSweepV, y: p.currents[sweepTerm] ?? 0 })),
          },
          {
            label: `dI/dV [S]`,
            color: '#f0a94f',
            points: invReport.dcSweep.map((p) => ({ x: p.vSweepV, y: p.jacobianDiDv[sweepTerm] ?? 0 })),
          },
        ]
      : [];

    const tranSeries = invReport
      ? [
          {
            label: `I(${sweepTerm}) [A]`,
            color: '#7ee787',
            points: invReport.transientTrace.map((p) => ({ x: p.timeS, y: p.currents[sweepTerm] ?? 0 })),
          },
          ...invDraft.component.states.map((st, idx) => ({
            label: `state ${st.name}`,
            color: TRACE_COLORS[(idx + 3) % TRACE_COLORS.length],
            points: invReport.transientTrace.map((p) => ({ x: p.timeS, y: p.states[st.name] ?? 0 })),
          })),
        ]
      : [];

    return (
      <div data-testid="wave7-component-invention-studio" style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
        <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8, alignItems: 'center', justifyContent: 'space-between' }}>
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8, alignItems: 'center' }}>
            <select
              data-testid="wave7-inv-preset"
              value={invPresetId}
              onChange={(e) => selectInvPreset(e.target.value)}
              style={inputStyle}
            >
              {Object.values(COMPONENT_INVENTION_PRESETS).map((p) => (
                <option key={p.id} value={p.id}>
                  {p.title}
                </option>
              ))}
            </select>
            <label style={{ fontSize: 11.5 }}>
              <input
                type="checkbox"
                checked={invDraft.component.strictUnits}
                onChange={(e) =>
                  setInvDraft({
                    ...invDraft,
                    component: { ...invDraft.component, strictUnits: e.target.checked },
                  })
                }
              />{' '}
              Strict SI Unit Check
            </label>
            <button
              data-testid="wave7-run-invention"
              disabled={invBusy}
              onClick={runComponentInvention}
              style={runBtnStyle}
            >
              {invBusy ? 'Solving ODE/DAE...' : 'Compile & Simulate Component'}
            </button>
            <button
              onClick={() =>
                downloadJson(
                  `${invDraft.component.name || 'component'}.epic-model.json`,
                  exportInventedComponentBundle(invDraft, invResp?.data ?? null),
                )
              }
              style={btnStyle}
            >
              Export Bundle JSON
            </button>
          </div>
          <span
            style={{
              fontSize: 10.5,
              fontFamily: 'monospace',
              padding: '2px 7px',
              borderRadius: 4,
              background: '#2b2010',
              border: '1px solid #d29922',
              color: '#f2cc60',
            }}
          >
            USER_DEFINED_UNVALIDATED_MODEL
          </span>
        </div>

        <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit, minmax(260px, 1fr))', gap: 8 }}>
          <div style={{ background: '#0c1118', border: '1px solid #243040', borderRadius: 6, padding: 8, display: 'flex', flexDirection: 'column', gap: 6 }}>
            <div style={{ fontSize: 11, fontWeight: 700, color: '#7dd3fc' }}>TERMINALS & CURRENT EQUATIONS I(term)</div>
            <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap', alignItems: 'center' }}>
              <label style={{ fontSize: 11 }}>
                Name:{' '}
                <input
                  value={invDraft.component.name}
                  onChange={(e) =>
                    setInvDraft({ ...invDraft, component: { ...invDraft.component, name: e.target.value } })
                  }
                  style={{ ...inputStyle, width: 135 }}
                />
              </label>
              <label style={{ fontSize: 11 }}>
                Terminals:{' '}
                <input
                  value={invDraft.component.terminals.join(', ')}
                  onChange={(e) => {
                    const terms = e.target.value
                      .split(',')
                      .map((t) => t.trim())
                      .filter(Boolean);
                    setInvDraft({
                      ...invDraft,
                      component: { ...invDraft.component, terminals: terms },
                      sweepTerminal: terms[0] ?? invDraft.sweepTerminal,
                    });
                  }}
                  style={{ ...inputStyle, width: 115 }}
                />
              </label>
            </div>
            {invDraft.component.terminals.map((term) => (
              <label key={term} style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 11 }}>
                <span style={{ width: 34, fontFamily: 'monospace', color: '#93c5fd' }}>I({term}):</span>
                <input
                  value={invDraft.component.terminalCurrents[term] ?? ''}
                  placeholder="(omitted = KCL reference return)"
                  onChange={(e) => {
                    const next = { ...invDraft.component.terminalCurrents };
                    if (e.target.value.trim() === '') delete next[term];
                    else next[term] = e.target.value;
                    setInvDraft({
                      ...invDraft,
                      component: { ...invDraft.component, terminalCurrents: next },
                    });
                  }}
                  style={{ ...inputStyle, flex: 1 }}
                />
              </label>
            ))}
          </div>

          <div style={{ background: '#0c1118', border: '1px solid #243040', borderRadius: 6, padding: 8, display: 'flex', flexDirection: 'column', gap: 6 }}>
            <div style={{ fontSize: 11, fontWeight: 700, color: '#7dd3fc' }}>PARAMETERS (SI UNIT-CHECKED)</div>
            {invDraft.component.params.map((p, idx) => (
              <div key={`${p.name}-${idx}`} style={{ display: 'flex', gap: 5, alignItems: 'center' }}>
                <input
                  value={p.name}
                  onChange={(e) => {
                    const params = invDraft.component.params.map((it, i) => (i === idx ? { ...it, name: e.target.value } : it));
                    setInvDraft({ ...invDraft, component: { ...invDraft.component, params } });
                  }}
                  style={{ ...inputStyle, width: 72 }}
                />
                <input
                  type="number"
                  step="any"
                  value={p.value}
                  onChange={(e) => {
                    const params = invDraft.component.params.map((it, i) =>
                      i === idx ? { ...it, value: Number(e.target.value) } : it,
                    );
                    setInvDraft({ ...invDraft, component: { ...invDraft.component, params } });
                  }}
                  style={{ ...inputStyle, width: 76 }}
                />
                <select
                  value={p.unit}
                  onChange={(e) => {
                    const params = invDraft.component.params.map((it, i) => (i === idx ? { ...it, unit: e.target.value } : it));
                    setInvDraft({ ...invDraft, component: { ...invDraft.component, params } });
                  }}
                  style={{ ...inputStyle, width: 82 }}
                >
                  {SUPPORTED_SI_UNITS.map((u) => (
                    <option key={u} value={u}>
                      {u}
                    </option>
                  ))}
                </select>
              </div>
            ))}
          </div>

          <div style={{ background: '#0c1118', border: '1px solid #243040', borderRadius: 6, padding: 8, display: 'flex', flexDirection: 'column', gap: 6 }}>
            <div style={{ fontSize: 11, fontWeight: 700, color: '#7dd3fc' }}>ODE STATES & DAE RESIDUALS</div>
            {invDraft.component.states.length === 0 && invDraft.component.algebraicVars.length === 0 && (
              <div style={{ fontSize: 11, color: '#7e93ab' }}>Pure algebraic/piecewise device (no ODE states).</div>
            )}
            {invDraft.component.states.map((s, idx) => (
              <div key={`${s.name}-${idx}`} style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
                <span style={{ fontSize: 10.5, fontFamily: 'monospace', color: '#86efac' }}>
                  d({s.name})/dt [{s.unit}/s] (init={s.initial}):
                </span>
                <input
                  value={s.odeExpr}
                  onChange={(e) => {
                    const states = invDraft.component.states.map((it, i) => (i === idx ? { ...it, odeExpr: e.target.value } : it));
                    setInvDraft({ ...invDraft, component: { ...invDraft.component, states } });
                  }}
                  style={inputStyle}
                />
              </div>
            ))}
            {invDraft.component.algebraicVars.map((a, idx) => (
              <div key={`${a.name}-${idx}`} style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
                <span style={{ fontSize: 10.5, fontFamily: 'monospace', color: '#d2a8ff' }}>
                  DAE 0 == ({a.name} [{a.unit}]):
                </span>
                <input
                  value={a.residualExpr}
                  onChange={(e) => {
                    const algebraicVars = invDraft.component.algebraicVars.map((it, i) =>
                      i === idx ? { ...it, residualExpr: e.target.value } : it,
                    );
                    setInvDraft({ ...invDraft, component: { ...invDraft.component, algebraicVars } });
                  }}
                  style={inputStyle}
                />
              </div>
            ))}
          </div>
        </div>

        <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8, alignItems: 'center', fontSize: 11 }}>
          <label>
            Sweep Term:{' '}
            <select
              value={sweepTerm}
              onChange={(e) => setInvDraft({ ...invDraft, sweepTerminal: e.target.value })}
              style={inputStyle}
            >
              {invDraft.component.terminals.map((t) => (
                <option key={t} value={t}>
                  {t}
                </option>
              ))}
            </select>
          </label>
          <label>
            V_start:{' '}
            <input
              type="number"
              step="0.1"
              value={invDraft.vStart}
              onChange={(e) => setInvDraft({ ...invDraft, vStart: Number(e.target.value) })}
              style={{ ...inputStyle, width: 62 }}
            />
          </label>
          <label>
            V_end:{' '}
            <input
              type="number"
              step="0.1"
              value={invDraft.vEnd}
              onChange={(e) => setInvDraft({ ...invDraft, vEnd: Number(e.target.value) })}
              style={{ ...inputStyle, width: 62 }}
            />
          </label>
          <label>
            Drive:{' '}
            <select
              value={invDraft.transientDrive.kind}
              onChange={(e) =>
                setInvDraft({
                  ...invDraft,
                  transientDrive: { ...invDraft.transientDrive, kind: e.target.value },
                })
              }
              style={inputStyle}
            >
              <option value="dc">DC</option>
              <option value="sine">Sine</option>
              <option value="pulse">Pulse</option>
              <option value="ramp">Ramp</option>
            </select>
          </label>
          <label>
            dt (s):{' '}
            <input
              type="number"
              step="any"
              value={invDraft.dtS}
              onChange={(e) => setInvDraft({ ...invDraft, dtS: Number(e.target.value) })}
              style={{ ...inputStyle, width: 72 }}
            />
          </label>
          <label>
            Steps:{' '}
            <input
              type="number"
              value={invDraft.transientSteps}
              onChange={(e) => setInvDraft({ ...invDraft, transientSteps: Number(e.target.value) })}
              style={{ ...inputStyle, width: 62 }}
            />
          </label>
        </div>

        <div
          data-testid="v3-015-veriloga-compiler-box"
          style={{
            background: '#111722',
            border: '1px solid #2b3a4f',
            borderRadius: 6,
            padding: 8,
            display: 'grid',
            gap: 6,
          }}
        >
          <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 8 }}>
            <strong style={{ fontSize: 11.5, color: '#93c5fd' }}>
              Sovereign Verilog-A Compiler (SSA + Analytical AD Jacobian)
            </strong>
            <button
              data-testid="v3-015-va-compile-btn"
              type="button"
              disabled={vaBusy}
              onClick={() => void runVerilogACompile()}
              style={{
                background: 'var(--ep-accent)',
                color: '#081018',
                border: '1px solid var(--ep-accent)',
                borderRadius: 5,
                padding: '3px 9px',
                fontSize: 11,
                fontWeight: 700,
                cursor: 'pointer',
              }}
            >
              {vaBusy ? 'Compiling…' : 'Compile & Verify .va'}
            </button>
          </div>
          <textarea
            aria-label="Verilog-A compact model source"
            value={vaSource}
            onChange={(e) => setVaSource(e.target.value)}
            rows={5}
            style={{
              width: '100%',
              background: '#0b0f17',
              color: '#e2e8f0',
              border: '1px solid #2b3a4f',
              borderRadius: 4,
              fontFamily: 'monospace',
              fontSize: 11,
              padding: 6,
            }}
          />
          {vaError && <div style={{ color: '#fca5a5', fontSize: 11, fontFamily: 'monospace' }}>{vaError}</div>}
          {vaSummary && <div style={{ color: '#86efac', fontSize: 11, fontFamily: 'monospace' }}>{vaSummary}</div>}
        </div>

        {invError && (
          <div style={{ padding: 8, borderRadius: 4, background: '#3a161a', border: '1px solid #f85149', color: '#ffd8d5', fontSize: 11.5 }}>
            {invError}
          </div>
        )}

        {invReport && (
          <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
            <div style={{ display: 'flex', flexWrap: 'wrap', gap: 10, fontSize: 11, fontFamily: 'monospace', color: '#a5d6ff' }}>
              <span>Max KCL Residual: {invReport.maxKclResidualA.toExponential(2)} A</span>
              <span>Peak |Power|: {invReport.maxPowerW.toExponential(3)} W</span>
              <span>DC Points: {invReport.dcSweep.length}</span>
              <span>Transient Steps: {invReport.transientTrace.length}</span>
            </div>

            <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit, minmax(320px, 1fr))', gap: 8 }}>
              <MiniLineChart title="DC Sweep I(V) & Exact AD dI/dV" xLabel={`V(${sweepTerm}) [V]`} series={dcSeries} />
              <MiniLineChart title="Implicit Backward-Euler ODE/DAE Transient" xLabel="Time [s]" series={tranSeries} />
            </div>

            <table style={{ width: '100%', borderCollapse: 'collapse', fontSize: 11, fontFamily: 'monospace' }}>
              <thead>
                <tr style={{ textAlign: 'left', borderBottom: '1px solid #2b384a', color: '#8fa6bf' }}>
                  <th style={{ padding: '4px 6px' }}>Equation</th>
                  <th style={{ padding: '4px 6px' }}>Expected SI</th>
                  <th style={{ padding: '4px 6px' }}>Inferred SI</th>
                  <th style={{ padding: '4px 6px' }}>Status</th>
                </tr>
              </thead>
              <tbody>
                {invReport.unitChecks.map((u) => (
                  <tr key={u.equation} style={{ borderBottom: '1px solid #18212e' }}>
                    <td style={{ padding: '4px 6px' }}>{u.equation}</td>
                    <td style={{ padding: '4px 6px' }}>{u.expected}</td>
                    <td style={{ padding: '4px 6px' }}>{u.inferred}</td>
                    <td style={{ padding: '4px 6px', color: u.ok ? '#7ee787' : '#ff7b72' }}>
                      {u.ok ? 'PASS' : 'MISMATCH'}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </div>
    );
  }

  // --- Mode: Progressive Aging & Fault-Propagation (Sec. 14) ---
  const damageSeries = agingReport
    ? agingReport.components.map((comp, idx) => ({
        label: comp.id,
        color: TRACE_COLORS[idx % TRACE_COLORS.length],
        points: agingReport.trajectory.map((pt) => ({
          x: pt.timeHours,
          y: Math.min(1.05, pt.damage[comp.id] ?? 0),
        })),
      }))
    : [];

  return (
    <div data-testid="wave7-progressive-aging-studio" style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
      <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8, alignItems: 'center' }}>
        <select
          data-testid="wave7-aging-preset"
          value={agingPresetId}
          onChange={(e) => selectAgingPreset(e.target.value)}
          style={inputStyle}
        >
          {Object.values(PROGRESSIVE_AGING_PRESETS).map((p) => (
            <option key={p.id} value={p.id}>
              {p.title}
            </option>
          ))}
        </select>
        <label style={{ fontSize: 11.5 }}>
          T_amb (°C):{' '}
          <input
            type="number"
            step="5"
            value={agingDraft.tAmbC}
            onChange={(e) => setAgingDraft({ ...agingDraft, tAmbC: Number(e.target.value) })}
            style={{ ...inputStyle, width: 60 }}
          />
        </label>
        <label style={{ fontSize: 11.5 }}>
          dt (h):{' '}
          <input
            type="number"
            step="10"
            value={agingDraft.dtHours}
            onChange={(e) => setAgingDraft({ ...agingDraft, dtHours: Number(e.target.value) })}
            style={{ ...inputStyle, width: 64 }}
          />
        </label>
        <label style={{ fontSize: 11.5 }}>
          Steps:{' '}
          <input
            type="number"
            step="50"
            value={agingDraft.steps}
            onChange={(e) => setAgingDraft({ ...agingDraft, steps: Number(e.target.value) })}
            style={{ ...inputStyle, width: 64 }}
          />
        </label>
        <button
          data-testid="wave7-run-aging"
          disabled={agingBusy}
          onClick={runProgressiveAging}
          style={runBtnStyle}
        >
          {agingBusy ? 'Simulating Wearout...' : 'Run JEDEC Aging & Cascade'}
        </button>
      </div>

      <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit, minmax(220px, 1fr))', gap: 6 }}>
        {agingDraft.components.map((c: AgingComponentDraft, idx: number) => (
          <div
            key={c.id}
            style={{ background: '#0c1118', border: '1px solid #243040', borderRadius: 6, padding: 7, fontSize: 11, display: 'flex', flexDirection: 'column', gap: 4 }}
          >
            <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
              <strong style={{ color: TRACE_COLORS[idx % TRACE_COLORS.length], fontFamily: 'monospace' }}>{c.id}</strong>
              <span style={{ fontSize: 10, color: '#9bb0c7', fontFamily: 'monospace' }}>{c.mechanism}</span>
            </div>
            <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
              <label>
                I(A):{' '}
                <input
                  type="number"
                  step="0.01"
                  value={c.currentA ?? 0}
                  onChange={(e) => {
                    const components = agingDraft.components.map((it, i) =>
                      i === idx ? { ...it, currentA: Number(e.target.value) } : it,
                    );
                    setAgingDraft({ ...agingDraft, components });
                  }}
                  style={{ ...inputStyle, width: 62 }}
                />
              </label>
              {c.mechanism === 'interconnect_em' && (
                <label>
                  L(µm):{' '}
                  <input
                    type="number"
                    step="10"
                    value={c.lengthUm ?? 500}
                    onChange={(e) => {
                      const components = agingDraft.components.map((it, i) =>
                        i === idx ? { ...it, lengthUm: Number(e.target.value) } : it,
                      );
                      setAgingDraft({ ...agingDraft, components });
                    }}
                    style={{ ...inputStyle, width: 62 }}
                  />
                </label>
              )}
              {c.mechanism !== 'interconnect_em' && (
                <label>
                  E_ox:{' '}
                  <input
                    type="number"
                    step="0.5"
                    value={c.oxideFieldMvPerCm ?? 5}
                    onChange={(e) => {
                      const components = agingDraft.components.map((it, i) =>
                        i === idx ? { ...it, oxideFieldMvPerCm: Number(e.target.value) } : it,
                      );
                      setAgingDraft({ ...agingDraft, components });
                    }}
                    style={{ ...inputStyle, width: 58 }}
                  />
                </label>
              )}
            </div>
          </div>
        ))}
      </div>

      {agingError && (
        <div style={{ padding: 8, borderRadius: 4, background: '#3a161a', border: '1px solid #f85149', color: '#ffd8d5', fontSize: 11.5 }}>
          {agingError}
        </div>
      )}

      {agingReport && (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
          <div style={{ display: 'flex', gap: 14, flexWrap: 'wrap', fontSize: 11.5, fontFamily: 'monospace', color: '#a5d6ff' }}>
            <span>Horizon: {agingReport.horizonHours.toFixed(0)} h</span>
            <span>Failed: {agingReport.failedCount}/{agingReport.components.length}</span>
            <span>
              First Failure:{' '}
              {agingReport.firstFailureHours !== null ? `${agingReport.firstFailureHours.toFixed(0)} h` : 'None'}
            </span>
          </div>

          <MiniLineChart title="Cumulative Miner Damage & Wearout Trajectory (Failure at 1.0)" xLabel="Time [hours]" series={damageSeries} />

          <table style={{ width: '100%', borderCollapse: 'collapse', fontSize: 11, fontFamily: 'monospace' }}>
            <thead>
              <tr style={{ textAlign: 'left', borderBottom: '1px solid #2b384a', color: '#8fa6bf' }}>
                <th style={{ padding: '4px 6px' }}>Component</th>
                <th style={{ padding: '4px 6px' }}>Damage</th>
                <th style={{ padding: '4px 6px' }}>Temp °C</th>
                <th style={{ padding: '4px 6px' }}>Status / Failure Mode</th>
                <th style={{ padding: '4px 6px' }}>t_fail / RUL</th>
              </tr>
            </thead>
            <tbody>
              {agingReport.components.map((c) => (
                <tr key={c.id} style={{ borderBottom: '1px solid #18212e' }}>
                  <td style={{ padding: '4px 6px' }}>{c.id}</td>
                  <td style={{ padding: '4px 6px' }}>{(c.finalDamage * 100).toFixed(1)}%</td>
                  <td style={{ padding: '4px 6px' }}>{c.finalTempC.toFixed(1)}</td>
                  <td style={{ padding: '4px 6px', color: c.failed ? '#ff7b72' : '#7ee787' }}>
                    {c.blechImmortal ? 'BLECH IMMORTAL' : c.failed ? c.failureMode : 'HEALTHY'}
                  </td>
                  <td style={{ padding: '4px 6px' }}>
                    {c.failureTimeHours !== null
                      ? `Failed @ ${c.failureTimeHours.toFixed(0)} h`
                      : c.remainingUsefulLifeHours !== null
                        ? `RUL ${c.remainingUsefulLifeHours.toFixed(0)} h`
                        : '∞'}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>

          {agingReport.faultCascade.length > 0 && (
            <div style={{ background: '#161116', border: '1px solid #59262e', borderRadius: 6, padding: 8 }}>
              <div style={{ fontSize: 11, fontWeight: 700, color: '#ff7b72', marginBottom: 4 }}>
                FAULT-PROPAGATION CASCADE TIMELINE
              </div>
              {agingReport.faultCascade.map((ev, i) => (
                <div key={`${ev.componentId}-${i}`} style={{ fontSize: 11, fontFamily: 'monospace', color: '#ffd8d5' }}>
                  t={ev.timeHours.toFixed(0)} h → <strong>{ev.componentId}</strong> [{ev.mode}]
                  {ev.causedBy ? ` (triggered by ${ev.causedBy})` : ' (primary wearout)'} @ {ev.tempC.toFixed(1)} °C
                </div>
              ))}
            </div>
          )}
        </div>
      )}
    </div>
  );
}