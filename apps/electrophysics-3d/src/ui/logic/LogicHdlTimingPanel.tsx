import React, { useEffect, useState } from 'react';
import { kernelClient } from '../../desktop/kernelClient.js';
import { flashToast } from '../../state/store.js';
import { VERILOG_RTL_PRESETS, type VerilogRtlPreset } from '../../bays/logic/verilogPresets.mjs';
import { LogicHazardSynthPanel } from './LogicHazardSynthPanel.js';

type LogicPresetId =
  | 'pipeline_sta'
  | 'tff_divider'
  | 'q4_mod4_counter'
  | 'q4_moore_fsm'
  | 'custom_verilog';

interface ProbeWave {
  id: string;
  label: string;
  times: number[];
  values: Array<number | string | { Digit?: number }>;
}

interface SynthSummary {
  moduleName: string;
  inputCount: number;
  outputCount: number;
  gateCount: number;
  dffCount: number;
  blockCount: number;
  wireCount: number;
}

interface HdlTimingReport {
  preset: string;
  moduleName: string;
  radix: number;
  stats: { events: number; maxTime: number; radix: number };
  probes: ProbeWave[];
  sta: {
    clockPeriodPs: number | null;
    criticalPathPs: number;
    criticalPathBlocks: string[];
    fMaxMhz: number | null;
    setupSlackPs: number | null;
    holdSlackPs: number | null;
    timingMet: boolean;
    pathsAnalyzed: number;
  };
  dynamicTiming: {
    clean: boolean;
    risingEdgesChecked: number;
    violations: Array<{
      kind: string;
      blockId: string;
      portId: string;
      clkTimePs: number;
      slackPs: number;
    }>;
  };
  verilog: string;
  vcd: string;
  synthSummary?: SynthSummary | null;
}

function digitOf(v: number | string | { Digit?: number }): number {
  if (typeof v === 'number') return v;
  if (typeof v === 'object' && v !== null && typeof v.Digit === 'number') return v.Digit;
  const n = Number(v);
  return Number.isFinite(n) ? n : 0;
}

export function LogicHdlTimingPanel(): React.ReactElement {
  const defaultRtl: VerilogRtlPreset = VERILOG_RTL_PRESETS[0];
  const [preset, setPreset] = useState<LogicPresetId>('pipeline_sta');
  const [rtlTemplateId, setRtlTemplateId] = useState<string>(defaultRtl.id);
  const [verilogSource, setVerilogSource] = useState<string>(defaultRtl.source);
  const [clockPeriodPs, setClockPeriodPs] = useState<number>(120);
  const [gateDelayPs, setGateDelayPs] = useState<number>(25);
  const [tHoldPs, setTHoldPs] = useState<number>(5);
  const [hdlTab, setHdlTab] = useState<'wave' | 'verilog' | 'vcd'>('wave');
  const [busy, setBusy] = useState<boolean>(false);
  const [err, setErr] = useState<string | null>(null);
  const [report, setReport] = useState<HdlTimingReport | null>(null);

  const runTimingHdl = async (
    p: LogicPresetId = preset,
    clkPs: number = clockPeriodPs,
    dlyPs: number = gateDelayPs,
    holdPs: number = tHoldPs,
    rtlSrc: string = verilogSource
  ) => {
    setBusy(true);
    setErr(null);
    try {
      await kernelClient.init();
      const resp = await kernelClient.dispatch('logic', {
        kind: 'logicTimingHdl',
        preset: p,
        verilogSource: p === 'custom_verilog' ? rtlSrc : undefined,
        clockPeriodPs: clkPs,
        gateDelayPs: dlyPs,
        tHoldPs: holdPs,
        maxTicks: Math.max(450, clkPs * 5),
      });
      if (!resp.admitted || !resp.data) {
        setErr(resp.reason ?? 'Logic STA/HDL simulation refused');
        return;
      }
      setReport(resp.data as unknown as HdlTimingReport);
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  useEffect(() => {
    void runTimingHdl();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const loadRtlTemplate = (id: string) => {
    const tpl = VERILOG_RTL_PRESETS.find((t) => t.id === id);
    if (!tpl) return;
    setRtlTemplateId(tpl.id);
    setVerilogSource(tpl.source);
    setClockPeriodPs(tpl.clockPeriodPs);
    setGateDelayPs(tpl.gateDelayPs);
    setTHoldPs(tpl.tHoldPs);
    void runTimingHdl('custom_verilog', tpl.clockPeriodPs, tpl.gateDelayPs, tpl.tHoldPs, tpl.source);
  };

  const downloadFile = (content: string, filename: string) => {
    const blob = new Blob([content], { type: 'text/plain;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = filename;
    a.click();
    URL.revokeObjectURL(url);
    flashToast(`Downloaded ${filename}`);
  };

  const maxTime = Math.max(100, report?.stats.maxTime ?? clockPeriodPs * 4);
  const maxDigit = Math.max(1, (report?.radix ?? 2) - 1);

  return (
    <div data-testid="v9-logic-hdl-panel" style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
      {/* Preset & Timing Parameters */}
      <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap', alignItems: 'center' }}>
        <select
          data-testid="logic-hdl-preset"
          value={preset}
          onChange={(e) => {
            const next = e.target.value as LogicPresetId;
            setPreset(next);
            if (next === 'custom_verilog') {
              const tpl = VERILOG_RTL_PRESETS.find((t) => t.id === rtlTemplateId) ?? defaultRtl;
              setClockPeriodPs(tpl.clockPeriodPs);
              setGateDelayPs(tpl.gateDelayPs);
              setTHoldPs(tpl.tHoldPs);
              void runTimingHdl('custom_verilog', tpl.clockPeriodPs, tpl.gateDelayPs, tpl.tHoldPs, verilogSource);
            } else {
              void runTimingHdl(next);
            }
          }}
          style={{ flex: 1, background: '#141820', color: '#eceff4', border: '1px solid #3a4250', borderRadius: 6, padding: '4px 6px', fontSize: 11 }}
        >
          <option value="pipeline_sta">Sync Pipeline (TFF &rarr; NOTx2 &rarr; DFF)</option>
          <option value="tff_divider">T-FF Clock Divider (/2)</option>
          <option value="q4_mod4_counter">Quaternary Q4 Mod-4 Counter</option>
          <option value="q4_moore_fsm">Quaternary Q4 Moore FSM</option>
          <option value="custom_verilog">Custom Verilog-2005 RTL (Synthesize)</option>
        </select>
        <button
          data-testid="logic-hdl-run-btn"
          disabled={busy}
          onClick={() => void runTimingHdl()}
          style={{ background: '#d8a03a', color: '#14171c', border: '1px solid #d8a03a', borderRadius: 6, padding: '4px 10px', fontWeight: 700, fontSize: 11, cursor: 'pointer' }}
        >
          {busy ? 'Synthesizing...' : preset === 'custom_verilog' ? 'Synth + STA' : 'Run STA + HDL'}
        </button>
      </div>

      {/* Interactive Verilog-2005 RTL Editor (v10.0 Track 2) */}
      {preset === 'custom_verilog' && (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 5, background: '#0b1018', border: '1px solid #2b4c6f', borderRadius: 6, padding: 6 }}>
          <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 6 }}>
            <span style={{ fontSize: 10, fontWeight: 700, color: '#93c5fd', letterSpacing: '0.04em' }}>
              VERILOG-2005 RTL SYNTHESIS (ep-logic)
            </span>
            <select
              data-testid="logic-rtl-template-select"
              value={rtlTemplateId}
              onChange={(e) => loadRtlTemplate(e.target.value)}
              style={{ background: '#141820', color: '#cbd5e1', border: '1px solid #334155', borderRadius: 4, fontSize: 10, padding: '2px 4px' }}
            >
              {VERILOG_RTL_PRESETS.map((t) => (
                <option key={t.id} value={t.id}>{t.label}</option>
              ))}
            </select>
          </div>
          <textarea
            data-testid="logic-rtl-editor"
            rows={8}
            value={verilogSource}
            onChange={(e) => setVerilogSource(e.target.value)}
            spellCheck={false}
            style={{
              width: '100%',
              boxSizing: 'border-box',
              background: '#060a10',
              color: '#e2e8f0',
              border: '1px solid #2b3544',
              borderRadius: 5,
              padding: 6,
              fontFamily: 'monospace',
              fontSize: 10,
              lineHeight: 1.4,
              resize: 'vertical',
            }}
          />
        </div>
      )}

      <div style={{ display: 'grid', gridTemplateColumns: 'repeat(3, 1fr)', gap: 6, fontSize: 10.5, color: '#9fb0c4' }}>
        <label>
          T_clk (ps)
          <input
            data-testid="logic-hdl-period"
            type="number"
            min={20}
            max={2000}
            value={clockPeriodPs}
            onChange={(e) => setClockPeriodPs(Number(e.target.value) || 120)}
            style={{ width: '100%', boxSizing: 'border-box', background: '#141820', color: '#eceff4', border: '1px solid #3a4250', borderRadius: 4, padding: '3px 5px', fontFamily: 'monospace', fontSize: 11 }}
          />
        </label>
        <label>
          Gate dly (ps)
          <input
            type="number"
            min={1}
            max={500}
            value={gateDelayPs}
            onChange={(e) => setGateDelayPs(Number(e.target.value) || 25)}
            style={{ width: '100%', boxSizing: 'border-box', background: '#141820', color: '#eceff4', border: '1px solid #3a4250', borderRadius: 4, padding: '3px 5px', fontFamily: 'monospace', fontSize: 11 }}
          />
        </label>
        <label>
          t_hold (ps)
          <input
            type="number"
            min={0}
            max={200}
            value={tHoldPs}
            onChange={(e) => setTHoldPs(Number(e.target.value) || 0)}
            style={{ width: '100%', boxSizing: 'border-box', background: '#141820', color: '#eceff4', border: '1px solid #3a4250', borderRadius: 4, padding: '3px 5px', fontFamily: 'monospace', fontSize: 11 }}
          />
        </label>
      </div>

      {err && (
        <div style={{ color: '#fca5a5', background: 'rgba(127,29,29,0.25)', border: '1px solid #7f1d1d', borderRadius: 5, padding: '5px 7px', fontSize: 10.5, fontFamily: 'monospace' }}>
          {err}
        </div>
      )}

      {report && (
        <>
          {/* STA + Dynamic Timing Signoff Card */}
          <div
            data-testid="logic-sta-summary"
            style={{
              background: '#141820',
              border: report.sta.timingMet && report.dynamicTiming.clean ? '1px solid #22c55e' : '1px solid #ef4444',
              borderRadius: 6,
              padding: '6px 8px',
              fontFamily: 'monospace',
              fontSize: 10.5,
              lineHeight: 1.5,
            }}
          >
            <div style={{ display: 'flex', justifyContent: 'space-between', fontWeight: 700 }}>
              <span style={{ color: report.sta.timingMet && report.dynamicTiming.clean ? '#86efac' : '#fca5a5' }}>
                {report.sta.timingMet && report.dynamicTiming.clean ? 'TIMING MET (STA + DYN CLEAN)' : 'TIMING VIOLATION DETECTED'}
              </span>
              <span style={{ color: '#fcd34d' }}>
                {report.sta.fMaxMhz ? `f_max=${report.sta.fMaxMhz.toFixed(0)} MHz` : `R=${report.radix}`}
              </span>
            </div>
            <div style={{ color: '#cbd5e1' }}>
              CritPath={report.sta.criticalPathPs}ps ({report.sta.criticalPathBlocks.join('->') || 'comb'}) · SetupSlack={report.sta.setupSlackPs ?? 0}ps · HoldSlack={report.sta.holdSlackPs ?? 0}ps
            </div>
            {report.synthSummary && (
              <div data-testid="logic-synth-summary" style={{ color: '#7dd3fc' }}>
                RTL Synth ({report.synthSummary.moduleName}): {report.synthSummary.gateCount} gates · {report.synthSummary.dffCount} DFFs · {report.synthSummary.inputCount} in / {report.synthSummary.outputCount} out
              </div>
            )}
            {report.dynamicTiming.violations.length > 0 && (
              <div style={{ color: '#fca5a5' }}>
                {report.dynamicTiming.violations[0].kind} violation @ {report.dynamicTiming.violations[0].blockId}.{report.dynamicTiming.violations[0].portId} (t={report.dynamicTiming.violations[0].clkTimePs}ps, slack={report.dynamicTiming.violations[0].slackPs}ps)
              </div>
            )}
          </div>

          {/* Sub-tabs: Waveforms / Gate-Level Verilog-2005 / VCD */}
          <div style={{ display: 'flex', gap: 4 }}>
            {([
              ['wave', 'Waveforms'],
              ['verilog', 'Gate-Level (.v)'],
              ['vcd', 'IEEE VCD (.vcd)'],
            ] as const).map(([id, label]) => (
              <button
                key={id}
                onClick={() => setHdlTab(id)}
                style={{
                  flex: 1,
                  padding: '3px 5px',
                  borderRadius: 4,
                  border: hdlTab === id ? '1px solid #38bdf8' : '1px solid #2b3340',
                  background: hdlTab === id ? 'rgba(56,189,248,0.2)' : '#141820',
                  color: hdlTab === id ? '#f0f9ff' : '#94a3b8',
                  fontSize: 10,
                  fontWeight: 600,
                  cursor: 'pointer',
                }}
              >
                {label}
              </button>
            ))}
          </div>

          {hdlTab === 'wave' && (
            <div style={{ background: '#090d14', border: '1px solid #2b3340', borderRadius: 6, padding: 6 }}>
              <svg
                data-testid="logic-vcd-waveform-svg"
                viewBox={`0 0 340 ${Math.max(56, report.probes.length * 28 + 16)}`}
                style={{ width: '100%', display: 'block' }}
              >
                {report.probes.map((pr, rowIdx) => {
                  const yTop = 8 + rowIdx * 28;
                  const yBot = yTop + 18;
                  let d = '';
                  pr.times.forEach((t, i) => {
                    const x = 58 + (t / maxTime) * 274;
                    const val = digitOf(pr.values[i]);
                    const y = yBot - (val / maxDigit) * 16;
                    if (i === 0) {
                      d += `M ${x.toFixed(1)} ${y.toFixed(1)}`;
                    } else {
                      const prevVal = digitOf(pr.values[i - 1]);
                      const prevY = yBot - (prevVal / maxDigit) * 16;
                      d += ` L ${x.toFixed(1)} ${prevY.toFixed(1)} L ${x.toFixed(1)} ${y.toFixed(1)}`;
                    }
                  });
                  if (pr.times.length > 0) {
                    const lastVal = digitOf(pr.values[pr.values.length - 1]);
                    const lastY = yBot - (lastVal / maxDigit) * 16;
                    d += ` L 332 ${lastY.toFixed(1)}`;
                  }
                  const strokeCol = rowIdx === 0 ? '#38bdf8' : rowIdx === report.probes.length - 1 ? '#4ade80' : '#f59e0b';
                  return (
                    <g key={pr.id}>
                      <line x1={58} y1={yBot} x2={332} y2={yBot} stroke="#1e293b" strokeWidth={0.8} />
                      <text x={4} y={yTop + 13} fill="#cbd5e1" fontSize={8.5} fontFamily="monospace">
                        {pr.label}
                      </text>
                      {d && <path d={d} fill="none" stroke={strokeCol} strokeWidth={1.6} />}
                    </g>
                  );
                })}
                {report.dynamicTiming.violations.map((v, idx) => {
                  const vx = 58 + (v.clkTimePs / maxTime) * 274;
                  return (
                    <line
                      key={idx}
                      x1={vx}
                      y1={4}
                      x2={vx}
                      y2={report.probes.length * 28 + 8}
                      stroke="#ef4444"
                      strokeDasharray="2 2"
                      strokeWidth={1.2}
                    />
                  );
                })}
              </svg>
            </div>
          )}

          {hdlTab === 'verilog' && (
            <div>
              <pre
                data-testid="logic-verilog-output"
                style={{
                  margin: '0 0 5px 0',
                  padding: 6,
                  background: '#090d14',
                  border: '1px solid #2b3340',
                  borderRadius: 5,
                  color: '#93c5fd',
                  fontFamily: 'monospace',
                  fontSize: 9.5,
                  maxHeight: 150,
                  overflow: 'auto',
                  whiteSpace: 'pre',
                }}
              >
                {report.verilog}
              </pre>
              <button
                data-testid="logic-download-verilog-btn"
                onClick={() => downloadFile(report.verilog, `${report.moduleName}.v`)}
                style={{ background: '#1e293b', border: '1px solid #38bdf8', color: '#bae6fd', borderRadius: 5, padding: '4px 8px', fontSize: 10.5, cursor: 'pointer' }}
              >
                Download {report.moduleName}.v
              </button>
            </div>
          )}

          {hdlTab === 'vcd' && (
            <div>
              <pre
                data-testid="logic-vcd-output"
                style={{
                  margin: '0 0 5px 0',
                  padding: 6,
                  background: '#090d14',
                  border: '1px solid #2b3340',
                  borderRadius: 5,
                  color: '#86efac',
                  fontFamily: 'monospace',
                  fontSize: 9.5,
                  maxHeight: 150,
                  overflow: 'auto',
                  whiteSpace: 'pre',
                }}
              >
                {report.vcd}
              </pre>
              <button
                data-testid="logic-download-vcd-btn"
                onClick={() => downloadFile(report.vcd, `${report.moduleName}.vcd`)}
                style={{ background: '#1e293b', border: '1px solid #22c55e', color: '#bbf7d0', borderRadius: 5, padding: '4px 8px', fontSize: 10.5, cursor: 'pointer' }}
              >
                Download {report.moduleName}.vcd
              </button>
            </div>
          )}
        </>
      )}
      <details style={{ marginTop: 8 }}>
        <summary style={{ cursor: 'pointer', color: '#7dd3fc', fontSize: 10.5, fontWeight: 600 }}>
          Hazard / Oscillation &amp; QM / FSM Synthesizer (V3-012)
        </summary>
        <LogicHazardSynthPanel />
      </details>
    </div>
  );
}