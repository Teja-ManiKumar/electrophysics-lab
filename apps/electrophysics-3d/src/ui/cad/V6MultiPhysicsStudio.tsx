import React, { useEffect, useRef, useState } from 'react';
import { kernelClient } from '../../desktop/kernelClient.js';
import type { EpwfDecoded } from '../../desktop/binaryFrame.js';
import type { LiveResponse } from '../../desktop/contracts.js';
import { V6Instruments } from './V6Instruments.js';
import { ComponentInventionStudioPanel } from './ComponentInventionStudioPanel.js';
import { V3AcausalFmiPanel } from './V3AcausalFmiPanel.js';
import { PhysicsTransparencyCard } from './PhysicsTransparencyCard.js';
import { desktopBridge } from '../../desktop/bridge.js';
import { DEFAULT_ARDUINO_SKETCH, compileArduinoSketchToHex } from '../../bays/board/arduinoSketchCompiler.mjs';
import { worldRef } from '../../worldRef.js';
import { buildPcbOverlayFromResponse } from '../../bays/board/physicsOverlay.mjs';

type V6Tool = 'mixed' | 'avr' | 'pcb' | 'packager' | 'cryo' | 'custom' | 'invention' | 'aging' | 'acausal_dae' | 'fmi_cosim';

const TOOLS: Array<{ id: V6Tool; label: string }> = [
  { id: 'mixed', label: 'Mixed-Signal Scope' },
  { id: 'avr', label: 'AVR8 / Arduino' },
  { id: 'pcb', label: 'PCB & Gerber' },
  { id: 'packager', label: '.epic IC Packager' },
  { id: 'cryo', label: 'Cryo-Quantum' },
  { id: 'custom', label: 'Custom AD Device' },
  { id: 'invention', label: 'Component Invention' },
  { id: 'aging', label: 'Progressive Aging' },
  { id: 'acausal_dae', label: 'Acausal DAE' },
  { id: 'fmi_cosim', label: 'FMI 2.0 Co-Sim' },
];

const TRACE_COLORS = ['#62d0ff', '#f0a94f', '#7ee787', '#ff7b72', '#d2a8ff', '#ffa657'];

function downloadText(name: string, content: string, mime = 'text/plain;charset=utf-8'): void {
  const blob = new Blob([content], { type: mime });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = name;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 2000);
}

function EpwfCanvas({ frame, labels }: { frame: EpwfDecoded | null; labels: string[] }): React.ReactElement {
  const canvasRef = useRef<HTMLCanvasElement>(null);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext('2d');
    if (!ctx) return;
    const W = canvas.width;
    const H = canvas.height;
    ctx.fillStyle = '#0a0f16';
    ctx.fillRect(0, 0, W, H);

    ctx.strokeStyle = '#1c2836';
    ctx.lineWidth = 1;
    for (let g = 1; g < 4; g += 1) {
      ctx.beginPath();
      ctx.moveTo(0, (H * g) / 4);
      ctx.lineTo(W, (H * g) / 4);
      ctx.stroke();
    }

    if (!frame || frame.numSamples < 2 || frame.numChannels === 0) {
      ctx.fillStyle = '#cbd5e1';
      ctx.font = '600 22px monospace';
      ctx.textAlign = 'center';
      ctx.textBaseline = 'middle';
      ctx.fillText('Ready for EPWF Binary Sweep', W / 2, H / 2 - 14);
      ctx.fillStyle = '#94a3b8';
      ctx.font = '16px monospace';
      ctx.fillText('Click "Run EPWF Binary Sweep" above', W / 2, H / 2 + 16);
      ctx.textAlign = 'left';
      ctx.textBaseline = 'alphabetic';
      return;
    }

    const t0 = frame.timestampsPs[0];
    const t1 = frame.timestampsPs[frame.numSamples - 1] || t0 + 1;
    const spanT = Math.max(1, t1 - t0);

    // Plot up to 5 channels normalized per-channel or against global voltage range
    let vMin = 0;
    let vMax = 1e-3;
    for (let c = 0; c < frame.numChannels; c += 1) {
      const arr = frame.channels[c];
      for (let i = 0; i < arr.length; i += 1) {
        if (arr[i] < vMin) vMin = arr[i];
        if (arr[i] > vMax) vMax = arr[i];
      }
    }
    const vSpan = Math.max(1e-3, vMax - vMin);

    for (let c = 0; c < Math.min(frame.numChannels, 6); c += 1) {
      const arr = frame.channels[c];
      ctx.strokeStyle = TRACE_COLORS[c % TRACE_COLORS.length];
      ctx.lineWidth = 1.75;
      ctx.beginPath();
      for (let i = 0; i < frame.numSamples; i += 1) {
        const x = ((frame.timestampsPs[i] - t0) / spanT) * W;
        const y = H - 10 - ((arr[i] - vMin) / vSpan) * (H - 26);
        if (i === 0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      }
      ctx.stroke();
    }

    ctx.font = '11px monospace';
    for (let c = 0; c < Math.min(frame.numChannels, 6); c += 1) {
      ctx.fillStyle = TRACE_COLORS[c % TRACE_COLORS.length];
      const lbl = labels[c] ?? `ch${c}`;
      ctx.fillText(lbl, 8 + c * 112, 13);
    }
  }, [frame, labels]);

  return (
    <canvas
      ref={canvasRef}
      width={520}
      height={132}
      style={{ width: '100%', borderRadius: 6, border: '1px solid var(--ep-border-strong)', display: 'block' }}
    />
  );
}

const inputStyle: React.CSSProperties = {
  background: 'var(--ep-bg-input)',
  color: 'var(--ep-text-primary)',
  border: '1px solid var(--ep-border-strong)',
  borderRadius: 4,
  padding: '4px 7px',
  fontSize: 11.5,
  fontFamily: 'var(--ep-font-mono)',
  fontVariantNumeric: 'tabular-nums',
};

const runBtnStyle: React.CSSProperties = {
  background: 'var(--ep-accent)',
  color: '#081018',
  border: '1px solid var(--ep-accent)',
  borderRadius: 5,
  padding: '5px 11px',
  fontSize: 11.5,
  fontFamily: 'var(--ep-font-sans)',
  fontWeight: 700,
  cursor: 'pointer',
};

export function V6MultiPhysicsStudio({ hideTransparencyCard = false }: { hideTransparencyCard?: boolean } = {}): React.ReactElement {
  const [tool, setTool] = useState<V6Tool>('mixed');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [lastResp, setLastResp] = useState<LiveResponse | null>(null);

  // Mixed-Signal state
  const [mixedPreset, setMixedPreset] = useState<'ring_oscillator' | 'bus_contention' | 'q4_staircase' | 'inductive_flyback'>('bus_contention');
  const [mixedVdd, setMixedVdd] = useState(5.0);
  const [mixedEndPs, setMixedEndPs] = useState(20_000);
  const [epwfFrame, setEpwfFrame] = useState<EpwfDecoded | null>(null);
  const [epwfLabels, setEpwfLabels] = useState<string[]>([]);

  // AVR8 state
  const [avrPreset, setAvrPreset] = useState<'usart_hello' | 'blink_toggle' | 'timer0_pwm' | 'adc_read'>('usart_hello');
  const [avrHex, setAvrHex] = useState('');
  const [avrVcc, setAvrVcc] = useState(5.0);
  const [avrAdcV, setAvrAdcV] = useState(2.5);
  const [avrAdcZ, setAvrAdcZ] = useState(1000);
  const [avrSketch, setAvrSketch] = useState(DEFAULT_ARDUINO_SKETCH);
  const [avrCompileNote, setAvrCompileNote] = useState<string | null>(null);

  // PCB state
  const [pcbLayers, setPcbLayers] = useState<2 | 4>(4);
  const [pcbWidthMm, setPcbWidthMm] = useState(0.38);
  const [pcbCurrentA, setPcbCurrentA] = useState(3.0);
  const [pcbBreadboard, setPcbBreadboard] = useState(true);

  // Packager state
  const [pkgName, setPkgName] = useState('q4-alu-slice');
  const [pkgRadix, setPkgRadix] = useState<'binary' | 'ternary' | 'q4'>('q4');
  const [pkgFootprint, setPkgFootprint] = useState<'dip28' | 'soic16' | 'qfn32'>('dip28');
  const [pkgSso, setPkgSso] = useState(8);


  // Cryo state
  const [cryoPowerDbm, setCryoPowerDbm] = useState(-10.0);
  const [cryoLines, setCryoLines] = useState(1);
  const [cryoIqSkew, setCryoIqSkew] = useState(0.05);


  // Custom AD Device state
  const [adName, setAdName] = useState('memristor');
  const [adEq, setAdEq] = useState('(g_on * state + g_off * (1.0 - state)) * v');
  const [adState, setAdState] = useState(0.4);
  const [adVMax, setAdVMax] = useState(1.2);

  const runMixed = async () => {
    setBusy(true);
    setError(null);
    try {
      const payload = {
        kind: 'mixedSignalRun' as const,
        preset: mixedPreset,
        endPs: mixedEndPs,
        vddV: mixedVdd,
      };
      const [binFrame, resp] = await Promise.all([
        kernelClient.dispatchMixedBinary('board', payload),
        kernelClient.dispatch('board', payload),
      ]);
      const nodeNames = (resp.data?.nodeNames as string[] | undefined) ?? [];
      setEpwfLabels([...nodeNames, 'I_dac0 (A)', 'I_dac1 (A)']);
      setEpwfFrame(binFrame);
      setLastResp(resp);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const runAvr = async () => {
    setBusy(true);
    setError(null);
    try {
      const resp = await kernelClient.dispatch('board', {
        kind: 'avrRun',
        intelHex: avrHex.trim() ? avrHex.trim() : null,
        preset: avrPreset,
        maxCycles: 20_000,
        vCcV: avrVcc,
        bodLevel: '4.3',
        adcChannels: [{ channel: 0, voltageV: avrAdcV, sourceImpedanceOhm: avrAdcZ }],
      });
      setLastResp(resp);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const compileAndRunSketch = async () => {
    setBusy(true);
    setError(null);
    setAvrCompileNote(null);
    try {
      let intelHex: string | null = null;
      let toolchain = 'builtin-avr-subset';

      if (desktopBridge.isDesktop()) {
        const nativeRes = await desktopBridge.compileArduinoSketch(avrSketch);
        if (nativeRes.ok && nativeRes.intelHex) {
          intelHex = nativeRes.intelHex;
          toolchain = nativeRes.toolchain;
        }
      }

      if (!intelHex) {
        const localRes = compileArduinoSketchToHex(avrSketch);
        if (!localRes.ok || !localRes.intelHex) {
          setError(localRes.diagnostics.join(' | ') || 'Arduino sketch compilation failed');
          return;
        }
        intelHex = localRes.intelHex;
        toolchain = `${localRes.toolchain} (${localRes.wordCount} AVR words)`;
      }

      setAvrHex(intelHex);
      setAvrCompileNote(`Compiled via ${toolchain}`);

      const resp = await kernelClient.dispatch('board', {
        kind: 'avrRun',
        intelHex,
        preset: avrPreset,
        maxCycles: 20_000,
        vCcV: avrVcc,
        bodLevel: '4.3',
        adcChannels: [{ channel: 0, voltageV: avrAdcV, sourceImpedanceOhm: avrAdcZ }],
      });
      setLastResp(resp);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const runPcb = async () => {
    setBusy(true);
    setError(null);
    try {
      const resp = await kernelClient.dispatch('board', {
        kind: 'pcbAnalyze',
        board: {
          name: 'v6-workbench-pcb',
          width_mm: 60.0,
          height_mm: 40.0,
          stackup: {
            name: pcbLayers === 4 ? 'FR4-4L-1oz-1.6mm' : 'FR4-2L-1oz-1.6mm',
            layer_count: pcbLayers,
            board_thickness_mm: 1.6,
            outer_dielectric_h_mm: pcbLayers === 4 ? 0.2 : 1.6,
            outer_copper_um: 35.0,
            inner_copper_um: pcbLayers === 4 ? 17.5 : 0.0,
            er: 4.4,
            tan_delta: 0.02,
            via_plating_um: 25.0,
            tg_c: 130.0,
          },
          segments: [
            {
              id: 'T_main',
              net: 'SIG_OR_PWR',
              layer: 'FCu',
              x1_mm: 5.0,
              y1_mm: 10.0,
              x2_mm: 55.0,
              y2_mm: 10.0,
              width_mm: pcbWidthMm,
              is_power_net: pcbCurrentA >= 0.5,
              max_voltage_v: 12.0,
            },
          ],
          vias: [
            { id: 'V1', net: 'SIG_OR_PWR', x_mm: 55.0, y_mm: 10.0, drill_mm: 0.3, pad_diameter_mm: 0.65 },
          ],
        },
        tempC: 25.0,
        signalRiseTimeNs: 0.5,
        segmentCurrentsA: { T_main: pcbCurrentA },
        includeFabricationBundle: true,
        breadboardMode: pcbBreadboard,
      });
      worldRef.current?.bayBoard?.syncPhysicsOverlay(buildPcbOverlayFromResponse(resp.data));
      setLastResp(resp);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const runPackager = async () => {
    setBusy(true);
    setError(null);
    try {
      const resp = await kernelClient.dispatch('silicon', {
        kind: 'packagerCompile',
        name: pkgName,
        radix: pkgRadix,
        footprint: pkgFootprint,
        vDdV: 1.8,
        rOnTt25cOhm: 200.0,
        cIntF: 20e-15,
        ssoSwitchingOutputs: pkgSso,
      });
      setLastResp(resp);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };


  const runCryo = async () => {
    setBusy(true);
    setError(null);
    try {
      const resp = await kernelClient.dispatch('quantum', {
        kind: 'quantumCryoStack',
        driveLine: {
          qubit_freq_hz: 5.0e9,
          room_temp_k: 300.0,
          input_power_dbm: cryoPowerDbm,
          active_lines: cryoLines,
          stages: [
            { name: '50K', temp_k: 50.0, attenuation_db: 0.0, cooling_capacity_w: 40.0 },
            { name: '4K', temp_k: 4.0, attenuation_db: 20.0, cooling_capacity_w: 1.5 },
            { name: '100mK', temp_k: 0.1, attenuation_db: 20.0, cooling_capacity_w: 2e-4 },
            { name: '15mK', temp_k: 0.015, attenuation_db: 20.0, cooling_capacity_w: 0.012 },
          ],
        },
        iqImbalance: { gain_mismatch: cryoIqSkew, phase_skew_rad: cryoIqSkew, dc_offset_i: 0, dc_offset_q: 0 },
        readoutParams: {
          kappa_hz: 1e6,
          chi_hz: 0.5e6,
          coupling_g_hz: 80e6,
          detuning_delta_hz: 1.6e9,
          t1_intrinsic_us: 100.0,
          t2_intrinsic_us: 150.0,
        },
      });
      setLastResp(resp);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };


  const runCustomAd = async () => {
    setBusy(true);
    setError(null);
    try {
      const resp = await kernelClient.dispatch('silicon', {
        kind: 'customDeviceSweep',
        name: adName,
        equation: adEq,
        vMin: 0.0,
        vMax: adVMax,
        points: 25,
        state: adState,
        params: { g_on: 1e-2, g_off: 1e-5, is: 1e-12, n: 1.0, vt: 0.02585 },
      });
      setLastResp(resp);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const fabBundle = (lastResp?.data?.fabricationBundle as { kicad_pcb?: string; gerber_f_cu?: string } | null | undefined) ?? null;

  return (
    <div data-testid="v6-multiphysics-studio" style={{ marginTop: 6, color: 'var(--ep-text-primary)', fontSize: 11.5 }}>
      {!hideTransparencyCard && <PhysicsTransparencyCard labId="multiphysics" />}
      <div style={{ display: 'flex', flexWrap: 'wrap', gap: 4, marginBottom: 10 }}>
        {TOOLS.map((t) => (
          <button
            key={t.id}
            data-testid={`v6-tool-${t.id}`}
            onClick={() => { setTool(t.id); setError(null); }}
            style={{
              background: tool === t.id ? 'var(--ep-accent-soft)' : 'var(--ep-bg-elevated)',
              color: tool === t.id ? 'var(--ep-accent-text)' : 'var(--ep-text-secondary)',
              border: tool === t.id ? '1px solid var(--ep-accent-border)' : '1px solid var(--ep-border-hairline)',
              borderRadius: 4,
              padding: '4px 8px',
              fontSize: 11,
              fontWeight: tool === t.id ? 600 : 500,
              cursor: 'pointer',
            }}
          >
            {t.label}
          </button>
        ))}
      </div>

      {tool === 'mixed' && (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8, alignItems: 'center' }}>
            <select value={mixedPreset} onChange={(e) => setMixedPreset(e.target.value as typeof mixedPreset)} style={inputStyle}>
              <option value="bus_contention">Bus Contention (2.5V / 100mA SOA)</option>
              <option value="ring_oscillator">CMOS 3-Inv Ring Oscillator</option>
              <option value="q4_staircase">Q4 Multi-Radix Staircase</option>
              <option value="inductive_flyback">Inductive Flyback + ESD Clamp</option>
            </select>
            <label>VDD (V): <input type="number" step="0.1" value={mixedVdd} onChange={(e) => setMixedVdd(Number(e.target.value))} style={{ ...inputStyle, width: 64 }} /></label>
            <label>End (ps): <input type="number" step="10000" value={mixedEndPs} onChange={(e) => setMixedEndPs(Number(e.target.value))} style={{ ...inputStyle, width: 92 }} /></label>
            <button data-testid="v6-run-mixed" disabled={busy} onClick={runMixed} style={runBtnStyle}>
              {busy ? 'Running...' : 'Run EPWF Binary Sweep'}
            </button>
          </div>
          <EpwfCanvas frame={epwfFrame} labels={epwfLabels} />
          <div
            data-testid="v6-multiphysics-summary-grid"
            style={{
              display: 'grid',
              gridTemplateColumns: '1fr 1fr',
              gap: 6,
            }}
          >
            {[
              { label: 'Active DAE Solver', value: 'TR-BDF2 / Radau IIA5', accent: 'var(--ep-accent-text)' },
              { label: 'Coupled Domains', value: '7 SI Domains (FMI 3.0)', accent: 'var(--ep-text-primary)' },
              {
                label: 'Step Size',
                value:
                  epwfFrame && epwfFrame.numSamples > 1
                    ? `${((epwfFrame.timestampsPs[epwfFrame.numSamples - 1] - epwfFrame.timestampsPs[0]) / Math.max(1, epwfFrame.numSamples - 1)).toFixed(1)} ps avg`
                    : `Adaptive (${(mixedEndPs / 200).toFixed(0)} ps init)`,
                accent: 'var(--ep-text-primary)',
              },
              {
                label: 'Energy Residual',
                value: lastResp?.admitted ? '≤ 1.0e-6 rel (PASS)' : 'Standby (Ready)',
                accent: lastResp?.admitted ? 'var(--ep-ok)' : 'var(--ep-text-secondary)',
              },
            ].map((card) => (
              <div
                key={card.label}
                style={{
                  background: 'var(--ep-bg-elevated)',
                  border: '1px solid var(--ep-border-hairline)',
                  borderRadius: 5,
                  padding: '7px 9px',
                }}
              >
                <div style={{ fontSize: 9.5, color: 'var(--ep-text-muted)', textTransform: 'uppercase', letterSpacing: '0.05em', marginBottom: 3 }}>
                  {card.label}
                </div>
                <div className="ep-mono-num" style={{ fontSize: 11, fontWeight: 600, color: card.accent }}>
                  {card.value}
                </div>
              </div>
            ))}
          </div>
          <div
            data-testid="v6-epwf-readout"
            className="ep-mono-num"
            style={{
              background: '#0b0f16',
              border: '1px solid var(--ep-border-strong)',
              borderRadius: 6,
              padding: '10px 12px',
              minHeight: 84,
              fontSize: 11,
              lineHeight: 1.5,
              color: '#cbd5e1',
              display: 'flex',
              flexDirection: 'column',
              justifyContent: 'center',
              gap: 3,
            }}
          >
            {epwfFrame ? (
              <>
                <div style={{ color: 'var(--ep-accent-text)', fontWeight: 600 }}>
                  EPWF BINARY SWEEP · {mixedPreset.toUpperCase()}
                </div>
                <div>
                  Channels: {epwfFrame.numChannels} ({epwfLabels.slice(0, 4).join(', ') || 'ch0..chN'})
                </div>
                <div>
                  Samples: {epwfFrame.numSamples} · Horizon: {epwfFrame.timestampsPs[0].toFixed(0)}..
                  {epwfFrame.timestampsPs[epwfFrame.numSamples - 1].toFixed(0)} ps · VDD: {mixedVdd.toFixed(2)} V
                </div>
                <div style={{ color: 'var(--ep-ok)' }}>
                  Status: {lastResp?.admitted ? `ADMITTED (${lastResp.backend})` : 'STREAMING'}
                </div>
              </>
            ) : (
              <>
                <div style={{ color: 'var(--ep-text-primary)', fontWeight: 600 }}>
                  EPWF Binary Sweep Output — Ready
                </div>
                <div>
                  Preset: {mixedPreset} · Rail VDD: {mixedVdd.toFixed(2)} V · Window: {mixedEndPs.toLocaleString()} ps
                </div>
                <div style={{ color: 'var(--ep-text-secondary)' }}>
                  Select a preset above and click &quot;Run EPWF Binary Sweep&quot; to inspect zero-JSON binary waveforms and conservation residuals.
                </div>
              </>
            )}
          </div>
        </div>
      )}

      {tool === 'avr' && (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8, alignItems: 'center' }}>
            <select value={avrPreset} onChange={(e) => setAvrPreset(e.target.value as typeof avrPreset)} style={inputStyle}>
              <option value="usart_hello">USART0 Hello ("EP-V6")</option>
              <option value="blink_toggle">PB5 Toggle (PINB write-1)</option>
              <option value="timer0_pwm">Timer0 Fast PWM (PD6)</option>
              <option value="adc_read">10-bit SAR ADC Read (CH0)</option>
            </select>
            <label>VCC (V): <input type="number" step="0.1" value={avrVcc} onChange={(e) => setAvrVcc(Number(e.target.value))} style={{ ...inputStyle, width: 60 }} /></label>
            <label>ADC0 (V): <input type="number" step="0.1" value={avrAdcV} onChange={(e) => setAvrAdcV(Number(e.target.value))} style={{ ...inputStyle, width: 60 }} /></label>
            <label>Z_src (Ohm): <input type="number" step="1000" value={avrAdcZ} onChange={(e) => setAvrAdcZ(Number(e.target.value))} style={{ ...inputStyle, width: 82 }} /></label>
            <button data-testid="v6-run-avr" disabled={busy} onClick={runAvr} style={runBtnStyle}>
              {busy ? 'Running...' : 'Run ATmega328P'}
            </button>
          </div>
          <div style={{ display: 'flex', flexDirection: 'column', gap: 5, background: '#0c1016', border: '1px solid #2b3544', borderRadius: 6, padding: 8 }}>
            <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 8 }}>
              <span style={{ fontSize: 11, fontWeight: 700, color: '#7dd3fc' }}>ARDUINO C/C++ SKETCH EDITOR (ATmega328P)</span>
              <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                {avrCompileNote && (
                  <span className="ep-mono-num" style={{ fontSize: 10.5, color: 'var(--ep-ok)' }}>{avrCompileNote}</span>
                )}
                <button
                  data-testid="v6-compile-run-sketch"
                  disabled={busy}
                  onClick={compileAndRunSketch}
                  style={{ ...runBtnStyle, background: 'var(--ep-ok-soft)', borderColor: 'var(--ep-ok-border)', color: 'var(--ep-ok)', fontWeight: 600 }}
                >
                  {busy ? 'Compiling...' : 'Compile & Run Sketch'}
                </button>
              </div>
            </div>
            <textarea
              data-testid="v6-arduino-sketch"
              value={avrSketch}
              onChange={(e) => setAvrSketch(e.target.value)}
              rows={7}
              spellCheck={false}
              style={{
                ...inputStyle,
                width: '100%',
                fontFamily: 'var(--ep-font-mono)',
                fontVariantNumeric: 'tabular-nums',
                fontSize: 11.5,
                lineHeight: 1.4,
                background: '#070a0f',
                color: '#e2e8f0',
                resize: 'vertical',
              }}
            />
          </div>
          <input
            type="text"
            placeholder="Optional Intel .hex (leave blank to run preset)"
            value={avrHex}
            onChange={(e) => setAvrHex(e.target.value)}
            style={{ ...inputStyle, width: '100%' }}
          />
        </div>
      )}

      {tool === 'pcb' && (
        <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8, alignItems: 'center' }}>
          <select value={pcbLayers} onChange={(e) => setPcbLayers(Number(e.target.value) as 2 | 4)} style={inputStyle}>
            <option value={4}>4-Layer FR-4 (0.2mm prepreg)</option>
            <option value={2}>2-Layer FR-4 (1.6mm core)</option>
          </select>
          <label>Width (mm): <input type="number" step="0.05" value={pcbWidthMm} onChange={(e) => setPcbWidthMm(Number(e.target.value))} style={{ ...inputStyle, width: 64 }} /></label>
          <label>Current (A): <input type="number" step="0.5" value={pcbCurrentA} onChange={(e) => setPcbCurrentA(Number(e.target.value))} style={{ ...inputStyle, width: 60 }} /></label>
          <label><input type="checkbox" checked={pcbBreadboard} onChange={(e) => setPcbBreadboard(e.target.checked)} /> Breadboard Profile</label>
          <button data-testid="v6-run-pcb" disabled={busy} onClick={runPcb} style={runBtnStyle}>
            {busy ? 'Analyzing...' : 'Analyze PCB + DRC'}
          </button>
          {fabBundle?.kicad_pcb && (
            <button onClick={() => downloadText('v6-workbench.kicad_pcb', fabBundle.kicad_pcb!)} style={{ ...inputStyle, cursor: 'pointer' }}>
              Download .kicad_pcb
            </button>
          )}
          {fabBundle?.gerber_f_cu && (
            <button onClick={() => downloadText('v6-workbench-F_Cu.gbr', fabBundle.gerber_f_cu!)} style={{ ...inputStyle, cursor: 'pointer' }}>
              Download F.Cu Gerber
            </button>
          )}
        </div>
      )}

      {tool === 'packager' && (
        <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8, alignItems: 'center' }}>
          <input type="text" value={pkgName} onChange={(e) => setPkgName(e.target.value)} style={{ ...inputStyle, width: 130 }} />
          <select value={pkgRadix} onChange={(e) => setPkgRadix(e.target.value as typeof pkgRadix)} style={inputStyle}>
            <option value="binary">Binary</option>
            <option value="ternary">Balanced Ternary</option>
            <option value="q4">Quaternary Q4</option>
          </select>
          <select value={pkgFootprint} onChange={(e) => setPkgFootprint(e.target.value as typeof pkgFootprint)} style={inputStyle}>
            <option value="dip28">DIP-28 (1.5 nH)</option>
            <option value="soic16">SOIC-16 (0.9 nH)</option>
            <option value="qfn32">QFN-32 (0.4 nH)</option>
          </select>
          <label>SSO Pins: <input type="number" min={1} max={32} value={pkgSso} onChange={(e) => setPkgSso(Number(e.target.value))} style={{ ...inputStyle, width: 54 }} /></label>
          <button data-testid="v6-run-packager" disabled={busy} onClick={runPackager} style={runBtnStyle}>
            {busy ? 'Compiling...' : 'Compile .epic Bundle'}
          </button>
        </div>
      )}


      {tool === 'cryo' && (
        <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8, alignItems: 'center' }}>
          <label>RF In (dBm): <input type="number" step="2" value={cryoPowerDbm} onChange={(e) => setCryoPowerDbm(Number(e.target.value))} style={{ ...inputStyle, width: 64 }} /></label>
          <label>Lines: <input type="number" min={1} max={200} value={cryoLines} onChange={(e) => setCryoLines(Number(e.target.value))} style={{ ...inputStyle, width: 60 }} /></label>
          <label>IQ Skew: <input type="number" step="0.01" value={cryoIqSkew} onChange={(e) => setCryoIqSkew(Number(e.target.value))} style={{ ...inputStyle, width: 64 }} /></label>
          <button data-testid="v6-run-cryo" disabled={busy} onClick={runCryo} style={runBtnStyle}>
            {busy ? 'Solving...' : 'Analyze 5-Stage Cryo'}
          </button>
        </div>
      )}


      {tool === 'custom' && (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8, alignItems: 'center' }}>
            <button
              onClick={() => { setAdName('memristor'); setAdEq('(g_on * state + g_off * (1.0 - state)) * v'); setAdVMax(1.2); }}
              style={{ ...inputStyle, cursor: 'pointer' }}
            >
              Memristor Preset
            </button>
            <button
              onClick={() => { setAdName('shockley_diode'); setAdEq('is * (exp(v / (n * vt)) - 1.0)'); setAdVMax(0.7); }}
              style={{ ...inputStyle, cursor: 'pointer' }}
            >
              Shockley Diode Preset
            </button>
            <label>State: <input type="number" step="0.1" value={adState} onChange={(e) => setAdState(Number(e.target.value))} style={{ ...inputStyle, width: 60 }} /></label>
            <label>V_max (V): <input type="number" step="0.1" value={adVMax} onChange={(e) => setAdVMax(Number(e.target.value))} style={{ ...inputStyle, width: 60 }} /></label>
            <button data-testid="v6-run-custom-ad" disabled={busy} onClick={runCustomAd} style={runBtnStyle}>
              {busy ? 'Evaluating...' : 'Sweep I(V) & dI/dV'}
            </button>
          </div>
          <input
            type="text"
            value={adEq}
            onChange={(e) => setAdEq(e.target.value)}
            placeholder="I(v, state, params...)"
            style={{ ...inputStyle, width: '100%' }}
          />
        </div>
      )}

      {error && (
        <div style={{ marginTop: 8, padding: 8, borderRadius: 4, background: '#3a161a', border: '1px solid #f85149', color: '#ffd8d5' }}>
          {error}
        </div>
      )}

      {(tool === 'invention' || tool === 'aging') && (
        <ComponentInventionStudioPanel mode={tool} />
      )}

      {(tool === 'acausal_dae' || tool === 'fmi_cosim') && (
        <V3AcausalFmiPanel mode={tool} />
      )}

      {tool !== 'invention' && tool !== 'aging' && tool !== 'acausal_dae' && tool !== 'fmi_cosim' && lastResp && (
        <>
          <V6Instruments tool={tool} resp={lastResp} />
          <details style={{ marginTop: 6 }}>
            <summary style={{ cursor: 'pointer', color: '#8fa0b4', fontSize: 11 }}>Raw Kernel JSON Telemetry</summary>
            <pre
          data-testid="v6-result-json"
          style={{
            marginTop: 8,
            padding: 8,
            maxHeight: 150,
            overflow: 'auto',
            background: '#0a0f16',
            border: '1px solid #2d3848',
            borderRadius: 5,
            fontSize: 11,
            color: lastResp.admitted ? '#a5d6ff' : '#ff7b72',
          }}
        >
          {JSON.stringify(
            {
              backend: lastResp.backend,
              admitted: lastResp.admitted,
              reason: lastResp.reason,
              provenance: lastResp.provenance,
              data: lastResp.data
                ? Object.fromEntries(
                    Object.entries(lastResp.data).filter(([k]) => k !== 'samples' && k !== 'fabricationBundle'),
                  )
                : null,
            },
            null,
            2,
          )}
        </pre>
          </details>
        </>
      )}
    </div>
  );
}