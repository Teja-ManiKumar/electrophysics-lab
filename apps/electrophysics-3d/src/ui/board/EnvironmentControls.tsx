import React, { useEffect, useState } from 'react';
import { REFERENCE } from '../../data/reference.js';
import { kernelClient } from '../../desktop/kernelClient.js';
import type { SensorEvalResultData } from '../../desktop/contracts.js';
import { worldRef } from '../../worldRef.js';

interface CatalogEntry {
  id: string;
  name: string;
  category: string;
  interface: string;
  pins: string[];
  citation: string;
}

export interface EnvStimulusState {
  vccV: number;
  ambientTempC: number;
  humidityPct: number;
  lightLux: number;
  obstacleCm: number;
  magnetMt: number;
  gasPpm: number;
  forceG: number;
  soundDb: number;
  motionDetected: boolean;
  encoderStep: number;
  rgbPwm: [number, number, number];
  actuatorOn: boolean;
  relayLoadV: number;
  relayIsolated: boolean;
}

interface Props {
  onCoupleToMcu?: (sensor: SensorEvalResultData, env: EnvStimulusState) => void;
}

const CATALOG: CatalogEntry[] = ((REFERENCE as unknown as { sensors?: { modules?: CatalogEntry[] } }).sensors?.modules ?? []);

export function EnvironmentControls({ onCoupleToMcu }: Props): React.ReactElement {
  const [selectedId, setSelectedId] = useState<string>('ntc_thermistor');
  const [env, setEnv] = useState<EnvStimulusState>({
    vccV: 3.3,
    ambientTempC: 25,
    humidityPct: 50,
    lightLux: 300,
    obstacleCm: 25,
    magnetMt: 0,
    gasPpm: 150,
    forceG: 500,
    soundDb: 45,
    motionDetected: false,
    encoderStep: 0,
    rgbPwm: [0.8, 0.3, 0.1],
    actuatorOn: false,
    relayLoadV: 12,
    relayIsolated: true,
  });
  const [result, setResult] = useState<SensorEvalResultData | null>(null);
  const [backend, setBackend] = useState<string>('wasm');
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        await kernelClient.init();
        const resp = await kernelClient.dispatch('board', {
          kind: 'sensorEval',
          moduleId: selectedId,
          environment: env as unknown as Record<string, unknown>,
        });
        if (cancelled) return;
        setBackend(resp.backend);
        if (!resp.admitted || !resp.data) {
          setError(resp.reason ?? 'Sensor evaluation refused');
          return;
        }
        const evalRes = (resp.data as { result?: SensorEvalResultData }).result ?? null;
        setError(null);
        setResult(evalRes);
        if (evalRes) {
          worldRef.current?.bayBoard.syncSensor({
            id: evalRes.id,
            category: evalRes.category,
            interface: evalRes.interface,
            pins: evalRes.pins,
            digitalHigh: evalRes.digitalHigh,
            analogV: evalRes.analogV,
            rgbPwm: env.rgbPwm,
            actuatorOn: env.actuatorOn,
            hasWarning: evalRes.safetyWarnings.length > 0,
          });
        }
      } catch (e) {
        if (!cancelled) setError(e instanceof Error ? e.message : String(e));
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [selectedId, env]);

  return (
    <div data-testid="wp103-sensor-env-panel" style={boxStyle}>
      <div style={hdrStyle}>
        SEALED 38-MODULE SENSORS &amp; 3D ENVIRONMENT (WP-10.3 · {CATALOG.length} MODULES)
      </div>
      <div style={{ display: 'flex', gap: 5, marginBottom: 6 }}>
        <select
          data-testid="wp103-sensor-select"
          value={selectedId}
          onChange={(e) => setSelectedId(e.target.value)}
          style={{ ...inputStyle, flex: 1 }}
        >
          {CATALOG.map((m, idx) => (
            <option key={m.id} value={m.id}>
              {idx + 1}. {m.name} [{m.interface}]
            </option>
          ))}
        </select>
        {result && onCoupleToMcu && (
          <button
            data-testid="wp103-couple-mcu-btn"
            onClick={() => onCoupleToMcu(result, env)}
            style={{ ...miniBtn, borderColor: '#38bdf8', color: '#bae6fd' }}
            title="Feed live sensor output into MCU firmware and execute"
          >
            Run in MCU
          </button>
        )}
      </div>

      {/* Interactive 3D Environment Sliders */}
      <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 6, marginBottom: 6 }}>
        <label style={sliderLbl}>
          <span>Temp: <b>{env.ambientTempC}°C</b></span>
          <input
            data-testid="wp103-slider-temp"
            type="range" min={-20} max={85} step={1}
            value={env.ambientTempC}
            onChange={(e) => setEnv((p) => ({ ...p, ambientTempC: Number(e.target.value) }))}
          />
        </label>
        <label style={sliderLbl}>
          <span>Light: <b>{env.lightLux} lux</b></span>
          <input
            data-testid="wp103-slider-lux"
            type="range" min={0} max={1500} step={10}
            value={env.lightLux}
            onChange={(e) => setEnv((p) => ({ ...p, lightLux: Number(e.target.value) }))}
          />
        </label>
        <label style={sliderLbl}>
          <span>Distance: <b>{env.obstacleCm} cm</b></span>
          <input
            data-testid="wp103-slider-dist"
            type="range" min={2} max={250} step={1}
            value={env.obstacleCm}
            onChange={(e) => setEnv((p) => ({ ...p, obstacleCm: Number(e.target.value) }))}
          />
        </label>
        <label style={sliderLbl}>
          <span>Magnet: <b>{env.magnetMt} mT</b></span>
          <input
            data-testid="wp103-slider-mag"
            type="range" min={-50} max={50} step={1}
            value={env.magnetMt}
            onChange={(e) => setEnv((p) => ({ ...p, magnetMt: Number(e.target.value) }))}
          />
        </label>
        <label style={sliderLbl}>
          <span>Gas: <b>{env.gasPpm} ppm</b></span>
          <input
            data-testid="wp103-slider-gas"
            type="range" min={10} max={2000} step={10}
            value={env.gasPpm}
            onChange={(e) => setEnv((p) => ({ ...p, gasPpm: Number(e.target.value) }))}
          />
        </label>
        <label style={sliderLbl}>
          <span>Force: <b>{env.forceG} g</b></span>
          <input
            data-testid="wp103-slider-force"
            type="range" min={0} max={5000} step={50}
            value={env.forceG}
            onChange={(e) => setEnv((p) => ({ ...p, forceG: Number(e.target.value) }))}
          />
        </label>
        <label style={sliderLbl}>
          <span>Sound: <b>{env.soundDb} dB</b></span>
          <input
            data-testid="wp103-slider-sound"
            type="range" min={30} max={110} step={1}
            value={env.soundDb}
            onChange={(e) => setEnv((p) => ({ ...p, soundDb: Number(e.target.value) }))}
          />
        </label>
        <label style={sliderLbl}>
          <span>Encoder Step: <b>{env.encoderStep}</b></span>
          <input
            data-testid="wp103-slider-encoder"
            type="range" min={0} max={12} step={1}
            value={env.encoderStep}
            onChange={(e) => setEnv((p) => ({ ...p, encoderStep: Number(e.target.value) }))}
          />
        </label>
      </div>

      {/* Motion / Relay / RGB Controls */}
      <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap', alignItems: 'center', marginBottom: 6, fontSize: 10.5 }}>
        <label style={{ display: 'inline-flex', alignItems: 'center', gap: 3 }}>
          <input
            data-testid="wp103-motion-toggle"
            type="checkbox"
            checked={env.motionDetected}
            onChange={(e) => setEnv((p) => ({ ...p, motionDetected: e.target.checked }))}
          />
          Motion
        </label>
        <label style={{ display: 'inline-flex', alignItems: 'center', gap: 3 }}>
          <input
            data-testid="wp103-actuator-toggle"
            type="checkbox"
            checked={env.actuatorOn}
            onChange={(e) => setEnv((p) => ({ ...p, actuatorOn: e.target.checked }))}
          />
          Actuator ON
        </label>
        <label style={{ display: 'inline-flex', alignItems: 'center', gap: 3 }}>
          Relay V
          <input
            data-testid="wp103-relay-v-input"
            type="number"
            value={env.relayLoadV}
            onChange={(e) => {
              const v = Number(e.target.value);
              if (Number.isFinite(v) && v >= 0) setEnv((p) => ({ ...p, relayLoadV: v }));
            }}
            style={{ ...inputStyle, width: 52 }}
          />
        </label>
        <label style={{ display: 'inline-flex', alignItems: 'center', gap: 3 }}>
          <input
            data-testid="wp103-relay-iso-toggle"
            type="checkbox"
            checked={env.relayIsolated}
            onChange={(e) => setEnv((p) => ({ ...p, relayIsolated: e.target.checked }))}
          />
          Opto-Isolated
        </label>
      </div>

      {error && (
        <div data-testid="wp103-sensor-error" style={{ color: '#fca5a5', fontSize: 10.5, fontFamily: 'monospace' }}>
          {error}
        </div>
      )}

      {result && (
        <div style={{ fontFamily: 'monospace', fontSize: 10.5 }}>
          <div data-testid="wp103-sensor-readout" style={{ color: '#86efac', marginBottom: 3 }}>
            {result.readoutSummary}
          </div>
          <div data-testid="wp103-sensor-meta" style={{ color: '#94a3b8', fontSize: 10 }}>
            Pins: {result.pins.join(', ')} · ep-kernel/{backend} · {result.citation}
          </div>
          {result.safetyWarnings.length > 0 && (
            <div
              data-testid="wp103-safety-warning"
              style={{
                marginTop: 5,
                padding: '4px 6px',
                borderRadius: 4,
                background: 'rgba(239,68,68,0.18)',
                border: '1px solid rgba(239,68,68,0.6)',
                color: '#fca5a5',
              }}
            >
              {result.safetyWarnings.join(' | ')}
            </div>
          )}
        </div>
      )}
    </div>
  );
}

const boxStyle: React.CSSProperties = {
  background: 'rgba(13,19,30,0.75)',
  border: '1px solid #243247',
  borderRadius: 6,
  padding: '6px 8px',
  marginBottom: 8,
};
const hdrStyle: React.CSSProperties = {
  fontSize: 10,
  fontWeight: 700,
  color: '#94a3b8',
  letterSpacing: 0.5,
  marginBottom: 5,
};
const inputStyle: React.CSSProperties = {
  background: '#0f172a',
  color: '#eceff4',
  border: '1px solid #2b3a4f',
  borderRadius: 4,
  padding: '3px 5px',
  fontSize: 11,
  fontFamily: 'monospace',
};
const miniBtn: React.CSSProperties = {
  background: '#1c2635',
  color: '#eceff4',
  border: '1px solid #3a4a60',
  borderRadius: 5,
  padding: '3px 7px',
  fontSize: 11,
  cursor: 'pointer',
  whiteSpace: 'nowrap',
};
const sliderLbl: React.CSSProperties = {
  display: 'flex',
  flexDirection: 'column',
  gap: 1,
  fontSize: 10,
  color: '#cbd5e1',
};
