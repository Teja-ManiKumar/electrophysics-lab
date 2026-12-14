import React, { useMemo, useState } from 'react';
import { kernelClient } from '../../desktop/kernelClient.js';
import { desktopBridge } from '../../desktop/bridge.js';
import { flashToast } from '../../state/store.js';
import {
  compileArduinoWithLocalBridge,
} from '../../bays/board/arduinoSketchCompiler.mjs';
import {
  evaluateInstrumentRack,
  stampFuncGenElements,
  type NetSamplePoint,
  type VirtualInstrumentConfig,
} from '../../bays/board/virtualLabInstruments.mjs';

interface Props {
  supplyV: number;
}

type CosimPresetId = 'gpio_adc_nominal' | 'pin_overcurrent' | 'rail_bod_droop';

interface McuCosimPinSnap {
  pin: string;
  net: string;
  mode: string;
  voltageV: number;
  currentMa: number;
  overcurrent: boolean;
}

interface McuCosimSample {
  window: number;
  timeS: number;
  cycles: number;
  vccV: number;
  bodResetCount: number;
  adcLast: number;
  nodeVoltages: Record<string, number>;
  pinVoltages: Record<string, number>;
  pinCurrentsMa: Record<string, number>;
}

interface McuCosimResult {
  boardProfile: string;
  supplyNominalV: number;
  vccFinalV: number;
  vccMinV: number;
  bodLevel: string;
  bodResetCount: number;
  cyclesExecuted: number;
  adcLast: number;
  kclMaxResidual: number;
  finalNodes: Record<string, number>;
  pinStates: McuCosimPinSnap[];
  packageSourceMa: number;
  packageSinkMa: number;
  pinOvercurrent: boolean;
  packageOvercurrent: boolean;
  maxPinCurrentMa: number;
  warnings: string[];
  samples: McuCosimSample[];
}

const DEFAULT_HEADERS: Record<string, string> = {
  'pins.h': [
    '#pragma once',
    '#define STATUS_LED 13',
    '#define SENSE_ADC A0',
  ].join('\n'),
  'driver.h': [
    '#ifndef DRIVER_H',
    '#define DRIVER_H',
    '#include "pins.h"',
    'void driveStatusHigh() {',
    '  pinMode(STATUS_LED, OUTPUT);',
    '  digitalWrite(STATUS_LED, HIGH);',
    '}',
    '#endif',
  ].join('\n'),
};

const DEFAULT_MAIN_SKETCH = [
  '#include <Arduino.h>',
  '#include "pins.h"',
  '#include "driver.h"',
  'void setup() {',
  '  driveStatusHigh();',
  '}',
  'void loop() {',
  '  int raw = analogRead(SENSE_ADC);',
  '  digitalWrite(STATUS_LED, HIGH);',
  '}',
].join('\n');

const PRESETS: Record<
  CosimPresetId,
  {
    label: string;
    supplySeriesOhm: number;
    bodLevel: 'disabled' | '1.8v' | '2.7v' | '4.3v';
    rLedOhm: number;
    rRailFaultOhm: number | null;
  }
> = {
  gpio_adc_nominal: {
    label: 'GPIO R_on Load (100Ω) + 50% ADC Divider',
    supplySeriesOhm: 0.5,
    bodLevel: '2.7v',
    rLedOhm: 100,
    rRailFaultOhm: null,
  },
  pin_overcurrent: {
    label: 'Pin Overcurrent Fault (20Ω on D13)',
    supplySeriesOhm: 0.5,
    bodLevel: '2.7v',
    rLedOhm: 20,
    rRailFaultOhm: null,
  },
  rail_bod_droop: {
    label: 'Heavy Rail Load -> Vcc Droop BOD Reset',
    supplySeriesOhm: 10.0,
    bodLevel: '2.7v',
    rLedOhm: 1000,
    rRailFaultOhm: 8.0,
  },
};

export function Wave6McuInstrumentsPanel({ supplyV }: Props): React.ReactElement {
  const [mainSketch, setMainSketch] = useState<string>(DEFAULT_MAIN_SKETCH);
  const [headers, setHeaders] = useState<Record<string, string>>(DEFAULT_HEADERS);
  const [activeFile, setActiveFile] = useState<string>('sketch.ino');
  const [newHeaderName, setNewHeaderName] = useState<string>('');
  const [preferLocalGcc, setPreferLocalGcc] = useState<boolean>(true);

  const [preset, setPreset] = useState<CosimPresetId>('gpio_adc_nominal');
  const [supplySeriesOhm, setSupplySeriesOhm] = useState<number>(0.5);
  const [bodLevel, setBodLevel] = useState<'disabled' | '1.8v' | '2.7v' | '4.3v'>('2.7v');
  const [rLedOhm, setRLedOhm] = useState<number>(100);
  const [rRailFaultOhm, setRRailFaultOhm] = useState<number>(0);

  // Net-wired Virtual Lab Instrument settings
  const [funcGenEnabled, setFuncGenEnabled] = useState<boolean>(false);
  const [fgAmpV, setFgAmpV] = useState<number>(3.3);
  const [fgRoutOhm, setFgRoutOhm] = useState<number>(50);
  const [dmmPosNet, setDmmPosNet] = useState<string>('led_node');
  const [dmmNegNet, setDmmNegNet] = useState<string>('gnd');
  const [scopeNet, setScopeNet] = useState<string>('led_node');
  const [laThreshold, setLaThreshold] = useState<'cmos_5v' | 'cmos_3v3' | 'ttl_5v'>('cmos_5v');

  const [busy, setBusy] = useState<boolean>(false);
  const [toolchain, setToolchain] = useState<string | null>(null);
  const [resolvedHeaders, setResolvedHeaders] = useState<string[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [result, setResult] = useState<McuCosimResult | null>(null);

  const allFileTabs = useMemo(() => ['sketch.ino', ...Object.keys(headers)], [headers]);

  const applyPreset = (id: CosimPresetId) => {
    const p = PRESETS[id];
    setPreset(id);
    setSupplySeriesOhm(p.supplySeriesOhm);
    setBodLevel(p.bodLevel);
    setRLedOhm(p.rLedOhm);
    setRRailFaultOhm(p.rRailFaultOhm ?? 0);
  };

  const handleAddHeader = () => {
    const clean = newHeaderName.trim().replace(/^\/+/, '');
    if (!clean || !clean.endsWith('.h') || clean.includes('..') || clean.includes('\\')) {
      setError('Header name must be a relative .h filename (e.g. sensor.h).');
      return;
    }
    if (!headers[clean]) {
      setHeaders((prev) => ({
        ...prev,
        [clean]: `#pragma once\n// ${clean}\n#define CUSTOM_VAL 1\n`,
      }));
    }
    setActiveFile(clean);
    setNewHeaderName('');
    setError(null);
  };

  const handleRunCosim = async () => {
    setBusy(true);
    setError(null);
    try {
      const compiled = await compileArduinoWithLocalBridge(mainSketch, {
        files: headers,
        continuousLoop: true,
        preferLocalAvrGcc: preferLocalGcc,
        bridge: desktopBridge,
      });
      setToolchain(compiled.toolchain);
      setResolvedHeaders(compiled.resolvedFiles ?? []);
      if (!compiled.ok || !compiled.intelHex) {
        setResult(null);
        setError(compiled.diagnostics.join(' | ') || 'Arduino multi-file compilation failed');
        return;
      }

      const nodes = ['gnd', 'vcc', 'led_node', 'divider_mid'];
      const elements: Array<
        | { kind: 'resistor'; a: string; b: string; r: number; label: string }
        | { kind: 'vSource'; a: string; b: string; v: number; label: string }
      > = [
        { kind: 'resistor', a: 'led_node', b: 'gnd', r: Math.max(1, rLedOhm), label: 'R_led' },
        { kind: 'resistor', a: 'vcc', b: 'divider_mid', r: 1000, label: 'R_top' },
        { kind: 'resistor', a: 'divider_mid', b: 'gnd', r: 1000, label: 'R_bot' },
      ];
      if (rRailFaultOhm > 0) {
        elements.push({ kind: 'resistor', a: 'vcc', b: 'gnd', r: rRailFaultOhm, label: 'R_rail_fault' });
      }
      if (funcGenEnabled) {
        const fgStamp = stampFuncGenElements(
          {
            id: 'fg1',
            outNet: 'divider_mid',
            refNet: 'gnd',
            waveform: 'DC',
            freqHz: 0,
            amplitudeV: fgAmpV,
            offsetV: 0,
            rOutOhm: Math.max(1, fgRoutOhm),
          },
          0,
          nodes,
        );
        nodes.push(...fgStamp.addedNodes);
        for (const el of fgStamp.elements) {
          elements.push(
            el as
              | { kind: 'resistor'; a: string; b: string; r: number; label: string }
              | { kind: 'vSource'; a: string; b: string; v: number; label: string },
          );
        }
      }

      await kernelClient.init();
      const resp = await kernelClient.dispatch('board', {
        kind: 'mcuCircuitCosim',
        intelHex: compiled.intelHex,
        boardProfile: 'uno_r3',
        supplyV,
        supplySeriesOhm,
        bodLevel,
        nodes,
        elements,
        pinMap: { D13: 'led_node', A0: 'divider_mid' },
        probeNets: ['vcc', 'led_node', 'divider_mid'],
        windowCount: 8,
        cyclesPerWindow: 400,
      });
      if (!resp.admitted || !resp.data) {
        setResult(null);
        setError(resp.reason ?? 'mcuCircuitCosim refused');
        return;
      }
      const data = resp.data as unknown as McuCosimResult;
      setResult(data);
      flashToast(
        data.bodResetCount > 0
          ? `MCU Co-Sim: ${data.bodResetCount} BOD reset(s) (Vcc min ${data.vccMinV.toFixed(2)}V)`
          : `MCU Co-Sim solved (D13=${(data.finalNodes.led_node ?? 0).toFixed(2)}V, ADC=${data.adcLast})`,
      );
    } catch (e) {
      setResult(null);
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  const instrumentEval = useMemo(() => {
    if (!result) return null;
    const availableNodes = Object.keys(result.finalNodes);
    const safePos = availableNodes.includes(dmmPosNet) ? dmmPosNet : availableNodes[0] ?? 'vcc';
    const safeNeg = availableNodes.includes(dmmNegNet) ? dmmNegNet : 'gnd';
    const safeScope = availableNodes.includes(scopeNet) ? scopeNet : safePos;

    const samples: NetSamplePoint[] = result.samples.map((s) => ({
      timeS: s.timeS,
      nodeVoltages: s.nodeVoltages,
    }));
    const rack: VirtualInstrumentConfig[] = [
      { id: 'dmm1', kind: 'dmm', mode: 'DC_V', posNet: safePos, negNet: safeNeg },
      {
        id: 'scope1',
        kind: 'oscilloscope',
        channels: [
          { id: 'CH1', net: safeScope, coupling: 'DC' },
          { id: 'CH2', net: 'vcc', coupling: 'DC' },
        ],
        triggerChannel: 'CH1',
        triggerLevelV: 2.0,
        triggerEdge: 'rising',
      },
      {
        id: 'la1',
        kind: 'logic_analyzer',
        channels: [
          { id: 'D0', net: safeScope },
          { id: 'D1', net: 'vcc' },
        ],
        thresholdPreset: laThreshold,
      },
    ];
    return evaluateInstrumentRack(rack, {
      availableNodes,
      nodeVoltages: result.finalNodes,
      samples,
    });
  }, [result, dmmPosNet, dmmNegNet, scopeNet, laThreshold]);

  const dmmReadout = instrumentEval?.readouts?.dmm1 as
    | { value?: number; unit?: string; minV?: number; maxV?: number; posNet?: string; negNet?: string }
    | undefined;
  const scopeReadout = instrumentEval?.readouts?.scope1 as
    | {
        triggered?: boolean;
        channels?: Array<{ id: string; net: string; vMin: number; vMax: number; vMean: number; vpp: number }>;
      }
    | undefined;
  const laReadout = instrumentEval?.readouts?.la1 as
    | { channels?: Array<{ id: string; net: string; traceString: string; indeterminateCount: number }> }
    | undefined;

  const editorContent = activeFile === 'sketch.ino' ? mainSketch : (headers[activeFile] ?? '');
  const updateEditor = (next: string) => {
    if (activeFile === 'sketch.ino') {
      setMainSketch(next);
    } else {
      setHeaders((prev) => ({ ...prev, [activeFile]: next }));
    }
  };

  return (
    <div
      data-testid="wave6-mcu-instruments-panel"
      style={{
        background: '#0f1623',
        border: '1px solid #2b3c54',
        borderRadius: 8,
        padding: 10,
        display: 'flex',
        flexDirection: 'column',
        gap: 8,
      }}
    >
      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
        <div style={{ fontWeight: 700, fontSize: 12, color: '#38bdf8' }}>
          Wave 6: Netlist MCU Co-Sim, Multi-File Headers &amp; Virtual Instruments
        </div>
        {toolchain && (
          <span
            style={{
              fontSize: 10,
              fontFamily: 'monospace',
              padding: '2px 6px',
              borderRadius: 4,
              background: 'rgba(56,189,248,0.16)',
              color: '#7dd3fc',
            }}
          >
            {toolchain}
          </span>
        )}
      </div>

      {/* Multi-file Header Tabs */}
      <div style={{ display: 'flex', flexWrap: 'wrap', gap: 4, alignItems: 'center' }}>
        {allFileTabs.map((fname) => (
          <button
            key={fname}
            type="button"
            onClick={() => setActiveFile(fname)}
            style={{
              padding: '3px 7px',
              borderRadius: 4,
              border: activeFile === fname ? '1px solid #38bdf8' : '1px solid #2c3a4f',
              background: activeFile === fname ? '#1e3a5f' : '#141c29',
              color: activeFile === fname ? '#f0f9ff' : '#94a3b8',
              fontSize: 10.5,
              fontFamily: 'monospace',
              cursor: 'pointer',
            }}
          >
            {fname}
          </button>
        ))}
        <input
          value={newHeaderName}
          onChange={(e) => setNewHeaderName(e.target.value)}
          placeholder="new.h"
          style={{
            width: 72,
            background: '#0b111b',
            border: '1px solid #2c3a4f',
            borderRadius: 4,
            color: '#e2e8f0',
            fontSize: 10.5,
            padding: '2px 5px',
          }}
        />
        <button
          type="button"
          onClick={handleAddHeader}
          style={{
            padding: '2px 6px',
            borderRadius: 4,
            border: '1px solid #334155',
            background: '#1e293b',
            color: '#e2e8f0',
            fontSize: 10.5,
            cursor: 'pointer',
          }}
        >
          + .h
        </button>
      </div>

      <textarea
        value={editorContent}
        onChange={(e) => updateEditor(e.target.value)}
        rows={6}
        spellCheck={false}
        style={{
          width: '100%',
          boxSizing: 'border-box',
          background: '#090e16',
          border: '1px solid #263447',
          borderRadius: 5,
          color: '#dbeafe',
          fontFamily: 'monospace',
          fontSize: 10.5,
          padding: 6,
          resize: 'vertical',
        }}
      />

      {/* Coupled Netlist + BOD + FuncGen Controls */}
      <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 6, fontSize: 10.5 }}>
        <label style={{ display: 'flex', flexDirection: 'column', gap: 2, color: '#94a3b8' }}>
          Scenario Preset
          <select
            value={preset}
            onChange={(e) => applyPreset(e.target.value as CosimPresetId)}
            style={inputStyle}
          >
            {(Object.keys(PRESETS) as CosimPresetId[]).map((k) => (
              <option key={k} value={k}>
                {PRESETS[k].label}
              </option>
            ))}
          </select>
        </label>
        <label style={{ display: 'flex', flexDirection: 'column', gap: 2, color: '#94a3b8' }}>
          BOD Fuse Level
          <select
            value={bodLevel}
            onChange={(e) => setBodLevel(e.target.value as 'disabled' | '1.8v' | '2.7v' | '4.3v')}
            style={inputStyle}
          >
            <option value="disabled">Disabled</option>
            <option value="1.8v">1.8 V</option>
            <option value="2.7v">2.7 V</option>
            <option value="4.3v">4.3 V</option>
          </select>
        </label>
        <label style={{ display: 'flex', flexDirection: 'column', gap: 2, color: '#94a3b8' }}>
          D13 Load R (Ω)
          <input
            type="number"
            min={1}
            value={rLedOhm}
            onChange={(e) => setRLedOhm(Number(e.target.value) || 100)}
            style={inputStyle}
          />
        </label>
        <label style={{ display: 'flex', flexDirection: 'column', gap: 2, color: '#94a3b8' }}>
          Rail Series R (Ω)
          <input
            type="number"
            min={0.01}
            step={0.1}
            value={supplySeriesOhm}
            onChange={(e) => setSupplySeriesOhm(Number(e.target.value) || 0.5)}
            style={inputStyle}
          />
        </label>
      </div>

      <div style={{ display: 'flex', flexWrap: 'wrap', gap: 10, fontSize: 10.5, color: '#cbd5e1' }}>
        <label style={{ display: 'flex', alignItems: 'center', gap: 4 }}>
          <input
            type="checkbox"
            checked={preferLocalGcc}
            onChange={(e) => setPreferLocalGcc(e.target.checked)}
          />
          Prefer local avr-gcc bridge
        </label>
        <label style={{ display: 'flex', alignItems: 'center', gap: 4 }}>
          <input
            type="checkbox"
            checked={funcGenEnabled}
            onChange={(e) => setFuncGenEnabled(e.target.checked)}
          />
          Stamp FuncGen on A0 ({fgAmpV}V / {fgRoutOhm}Ω)
        </label>
      </div>

      {funcGenEnabled && (
        <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 6, fontSize: 10.5 }}>
          <label style={{ display: 'flex', flexDirection: 'column', gap: 2, color: '#94a3b8' }}>
            FuncGen DC/Amp (V)
            <input
              type="number"
              step={0.1}
              value={fgAmpV}
              onChange={(e) => setFgAmpV(Number(e.target.value) || 0)}
              style={inputStyle}
            />
          </label>
          <label style={{ display: 'flex', flexDirection: 'column', gap: 2, color: '#94a3b8' }}>
            FuncGen R_out (Ω)
            <input
              type="number"
              min={1}
              value={fgRoutOhm}
              onChange={(e) => setFgRoutOhm(Number(e.target.value) || 50)}
              style={inputStyle}
            />
          </label>
        </div>
      )}

      <button
        type="button"
        data-testid="wave6-run-cosim-btn"
        disabled={busy}
        onClick={handleRunCosim}
        style={{
          padding: '6px 10px',
          borderRadius: 6,
          border: '1px solid #38bdf8',
          background: busy ? '#1e293b' : '#0284c7',
          color: '#f8fafc',
          fontWeight: 700,
          fontSize: 11.5,
          cursor: busy ? 'wait' : 'pointer',
        }}
      >
        {busy ? 'Solving Coupled MCU + MNA Netlist...' : 'Compile Multi-File & Run Coupled MCU Co-Sim'}
      </button>

      {resolvedHeaders.length > 0 && (
        <div style={{ fontSize: 10, fontFamily: 'monospace', color: '#86efac' }}>
          Resolved headers: {resolvedHeaders.join(', ')}
        </div>
      )}

      {error && (
        <div
          style={{
            background: 'rgba(239,68,68,0.16)',
            border: '1px solid rgba(239,68,68,0.5)',
            borderRadius: 5,
            padding: '5px 7px',
            color: '#fca5a5',
            fontFamily: 'monospace',
            fontSize: 10.5,
          }}
        >
          {error}
        </div>
      )}

      {result && (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
          <div style={{ display: 'grid', gridTemplateColumns: 'repeat(3, 1fr)', gap: 5, fontFamily: 'monospace', fontSize: 10.5 }}>
            <div style={metricTile}>
              <div style={{ color: '#94a3b8', fontSize: 9.5 }}>Vcc MIN / FINAL</div>
              <div style={{ color: result.bodResetCount > 0 ? '#fca5a5' : '#86efac', fontWeight: 700 }}>
                {result.vccMinV.toFixed(2)}V / {result.vccFinalV.toFixed(2)}V
              </div>
            </div>
            <div style={metricTile}>
              <div style={{ color: '#94a3b8', fontSize: 9.5 }}>BOD RESETS</div>
              <div style={{ color: result.bodResetCount > 0 ? '#f87171' : '#e2e8f0', fontWeight: 700 }}>
                {result.bodResetCount}
              </div>
            </div>
            <div style={metricTile}>
              <div style={{ color: '#94a3b8', fontSize: 9.5 }}>MAX PIN I</div>
              <div style={{ color: result.pinOvercurrent ? '#fca5a5' : '#7dd3fc', fontWeight: 700 }}>
                {result.maxPinCurrentMa.toFixed(1)} mA
              </div>
            </div>
          </div>

          {result.warnings.length > 0 && (
            <div
              style={{
                background: 'rgba(245,158,11,0.14)',
                border: '1px solid rgba(245,158,11,0.45)',
                borderRadius: 5,
                padding: '4px 6px',
                color: '#fcd34d',
                fontFamily: 'monospace',
                fontSize: 10,
              }}
            >
              {result.warnings.map((w, i) => (
                <div key={i}>{w}</div>
              ))}
            </div>
          )}

          {/* Net-Wired Virtual Lab Instruments Readout */}
          <div
            data-testid="wave6-instruments-rack"
            style={{
              background: '#0b111c',
              border: '1px solid #24334a',
              borderRadius: 6,
              padding: 7,
              display: 'flex',
              flexDirection: 'column',
              gap: 6,
            }}
          >
            <div style={{ fontWeight: 700, fontSize: 11, color: '#f8fafc' }}>
              Net-Wired Virtual Lab Instruments
            </div>
            <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr 1fr', gap: 5, fontSize: 10 }}>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 2, color: '#94a3b8' }}>
                DMM (+) Net
                <select value={dmmPosNet} onChange={(e) => setDmmPosNet(e.target.value)} style={inputStyle}>
                  {Object.keys(result.finalNodes).map((n) => (
                    <option key={n} value={n}>{n}</option>
                  ))}
                </select>
              </label>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 2, color: '#94a3b8' }}>
                Scope CH1 Net
                <select value={scopeNet} onChange={(e) => setScopeNet(e.target.value)} style={inputStyle}>
                  {Object.keys(result.finalNodes).map((n) => (
                    <option key={n} value={n}>{n}</option>
                  ))}
                </select>
              </label>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 2, color: '#94a3b8' }}>
                LA Logic Family
                <select
                  value={laThreshold}
                  onChange={(e) => setLaThreshold(e.target.value as 'cmos_5v' | 'cmos_3v3' | 'ttl_5v')}
                  style={inputStyle}
                >
                  <option value="cmos_5v">5V CMOS</option>
                  <option value="cmos_3v3">3.3V CMOS</option>
                  <option value="ttl_5v">5V TTL</option>
                </select>
              </label>
            </div>

            {dmmReadout && (
              <div style={{ fontFamily: 'monospace', fontSize: 10.5, color: '#a7f3d0' }}>
                DMM ({dmmReadout.posNet} - {dmmReadout.negNet}):{' '}
                <b>{(dmmReadout.value ?? 0).toFixed(4)} {dmmReadout.unit ?? 'V'}</b>
              </div>
            )}

            {scopeReadout?.channels && (
              <div style={{ fontFamily: 'monospace', fontSize: 10, color: '#bae6fd' }}>
                Scope ({scopeReadout.triggered ? 'TRIG' : 'AUTO'}):{' '}
                {scopeReadout.channels
                  .map((c) => `${c.id}[${c.net}] mean=${c.vMean.toFixed(2)}V Vpp=${c.vpp.toFixed(2)}V`)
                  .join(' | ')}
              </div>
            )}

            {laReadout?.channels && (
              <div style={{ fontFamily: 'monospace', fontSize: 10, color: '#fde68a' }}>
                Logic Analyzer:{' '}
                {laReadout.channels
                  .map((c) => `${c.id}[${c.net}]=${c.traceString} (X:${c.indeterminateCount})`)
                  .join(' | ')}
              </div>
            )}
          </div>
        </div>
      )}
    </div>
  );
}

const inputStyle: React.CSSProperties = {
  background: '#0b111b',
  border: '1px solid #2c3a4f',
  borderRadius: 4,
  color: '#e2e8f0',
  fontSize: 10.5,
  padding: '3px 5px',
};

const metricTile: React.CSSProperties = {
  background: '#131c2b',
  border: '1px solid #24334a',
  borderRadius: 5,
  padding: '4px 6px',
};