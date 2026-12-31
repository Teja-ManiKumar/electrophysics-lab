import React, { useEffect, useState, useCallback } from 'react';
import { kernelClient } from '../../desktop/kernelClient.js';
import type { CornerEvalData } from '../../desktop/contracts.js';

type DeviceKey =
  | 'sky130a_nfet'
  | 'sky130a_pfet'
  | 'freepdk45_nfet'
  | 'freepdk45_pfet'
  | 'asap7_nfet';
type CornerKey = 'SS' | 'TT' | 'FF';
type TolKey = 'pct_1' | 'pct_5' | 'pct_10';

const DEVICE_NOMINAL_VDD: Record<DeviceKey, number> = {
  sky130a_nfet: 1.8,
  sky130a_pfet: 1.8,
  freepdk45_nfet: 1.0,
  freepdk45_pfet: 1.0,
  asap7_nfet: 0.7,
};

interface Props {
  btnStyle: (active: boolean, accent?: string) => React.CSSProperties;
}

export function CornerVaultControl({ btnStyle }: Props) {
  const [device, setDevice] = useState<DeviceKey>('sky130a_nfet');
  const [corner, setCorner] = useState<CornerKey>('TT');
  const [tempC, setTempC] = useState<number>(30);
  const [tol, setTol] = useState<TolKey>('pct_5');
  const [seedText, setSeedText] = useState<string>('');
  const [result, setResult] = useState<CornerEvalData | null>(null);
  const [backend, setBackend] = useState<string>('starting');
  const [badge, setBadge] = useState<string>('SIMULATED_PHYSICS_MODEL');
  const [refusal, setRefusal] = useState<string | null>(null);

  const evaluate = useCallback(
    async (
      nextDevice: DeviceKey,
      nextCorner: CornerKey,
      nextTempC: number,
      nextTol: TolKey,
      nextSeedText: string,
    ) => {
      try {
        await kernelClient.init();
        const bias = DEVICE_NOMINAL_VDD[nextDevice];
        const parsedSeed = nextSeedText.trim() === '' ? null : Number(nextSeedText.trim());
        const seed =
          parsedSeed !== null && Number.isInteger(parsedSeed) && parsedSeed >= 0
            ? parsedSeed
            : null;
        const resp = await kernelClient.dispatch('silicon', {
          kind: 'circuitCornerEval',
          device: nextDevice,
          corner: nextCorner,
          tempC: nextTempC,
          vgsV: bias,
          vdsV: bias,
          seed,
          resistorTol: nextTol,
          supplyRipple: 'pct_5',
        });
        setBackend(resp.backend);
        setBadge(resp.provenance?.badge ?? 'SIMULATED_PHYSICS_MODEL');
        if (!resp.admitted || !resp.data) {
          setResult(null);
          setRefusal(resp.reason ?? 'INSUFFICIENT_MODEL_DATA: evaluation refused');
          return;
        }
        setRefusal(null);
        setResult(resp.data as unknown as CornerEvalData);
      } catch (err) {
        setResult(null);
        setRefusal(err instanceof Error ? err.message : String(err));
      }
    },
    [],
  );

  useEffect(() => {
    void evaluate(device, corner, tempC, tol, seedText);
  }, [device, corner, tempC, tol, seedText, evaluate]);

  return (
    <div data-testid="wp91-corner-vault">
      <div style={{ display: 'flex', flexWrap: 'wrap', gap: 4, marginBottom: 6 }}>
        <span
          data-testid="wp91-provenance-badge"
          style={{
            fontSize: 10,
            fontWeight: 700,
            padding: '2px 6px',
            borderRadius: 4,
            background: 'rgba(255,193,7,0.16)',
            border: '1px solid rgba(255,193,7,0.45)',
            color: '#ffd54f',
          }}
        >
          {badge} · SHA-256 VAULT
        </span>
        <span
          data-testid="wp91-backend"
          style={{
            fontSize: 10,
            padding: '2px 6px',
            borderRadius: 4,
            background: 'rgba(125,211,252,0.12)',
            border: '1px solid rgba(125,211,252,0.35)',
            color: '#7dd3fc',
          }}
        >
          ep-kernel/{backend}
        </span>
      </div>

      <div style={{ color: '#aeb9c8', fontSize: 11, marginBottom: 4 }}>Device family</div>
      <select
        data-testid="wp91-device-select"
        value={device}
        onChange={(e) => setDevice(e.target.value as DeviceKey)}
        style={{
          width: '100%',
          marginBottom: 8,
          background: '#111926',
          color: '#eceff4',
          border: '1px solid #2b3a4f',
          borderRadius: 4,
          padding: '4px 6px',
          fontSize: 11.5,
        }}
      >
        <option value="sky130a_nfet">SKY130A NMOS (nfet_01v8)</option>
        <option value="sky130a_pfet">SKY130A PMOS (pfet_01v8)</option>
        <option value="freepdk45_nfet">FreePDK45 NMOS (PTM 45 nm)</option>
        <option value="freepdk45_pfet">FreePDK45 PMOS (PTM 45 nm)</option>
        <option value="asap7_nfet">ASAP7 NMOS (uncharacterized — fail-closed)</option>
      </select>

      <div style={{ color: '#aeb9c8', fontSize: 11, marginBottom: 4 }}>Process corner</div>
      <div style={{ display: 'flex', gap: 4, marginBottom: 8 }}>
        {(['SS', 'TT', 'FF'] as const).map((c) => (
          <button
            key={c}
            data-testid={`wp91-corner-${c}`}
            style={btnStyle(corner === c, '#ffc107')}
            onClick={() => setCorner(c)}
          >
            {c}
          </button>
        ))}
      </div>

      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 4 }}>
        <span style={{ color: '#aeb9c8', fontSize: 11 }}>Junction temperature (-40..125 °C)</span>
        <input
          data-testid="wp91-temp-input"
          type="number"
          value={tempC}
          onChange={(e) => {
            const v = Number(e.target.value);
            if (!Number.isNaN(v)) setTempC(v);
          }}
          style={{
            width: 64,
            background: '#111926',
            color: '#eceff4',
            border: '1px solid #2b3a4f',
            borderRadius: 4,
            padding: '2px 5px',
            fontSize: 11,
            fontFamily: 'monospace',
          }}
        />
      </div>
      <input
        data-testid="wp91-temp-slider"
        type="range"
        min={-40}
        max={125}
        step={1}
        value={Math.max(-40, Math.min(125, tempC))}
        onChange={(e) => setTempC(Number(e.target.value))}
        style={{ width: '100%', accentColor: 'var(--ep-accent)', marginBottom: 4 }}
      />
      <div style={{ display: 'flex', gap: 4, marginBottom: 8 }}>
        {[-40, 30, 85, 125].map((t) => (
          <button
            key={t}
            data-testid={`wp91-temp-preset-${t}`}
            style={btnStyle(tempC === t, '#ffc107')}
            onClick={() => setTempC(t)}
          >
            {t} °C
          </button>
        ))}
      </div>

      <div style={{ display: 'flex', flexWrap: 'wrap', gap: 4, alignItems: 'center', marginBottom: 8 }}>
        <span style={{ color: '#aeb9c8', fontSize: 11 }}>Passive tol</span>
        {(['pct_1', 'pct_5', 'pct_10'] as const).map((tk) => (
          <button
            key={tk}
            data-testid={`wp91-tol-${tk}`}
            style={btnStyle(tol === tk, '#7dd3fc')}
            onClick={() => setTol(tk)}
          >
            ±{tk.replace('pct_', '')}%
          </button>
        ))}
        <input
          data-testid="wp91-seed-input"
          placeholder="seed"
          value={seedText}
          onChange={(e) => setSeedText(e.target.value)}
          style={{
            width: 56,
            marginLeft: 'auto',
            background: '#111926',
            color: '#eceff4',
            border: '1px solid #2b3a4f',
            borderRadius: 4,
            padding: '2px 5px',
            fontSize: 11,
            fontFamily: 'monospace',
          }}
        />
      </div>

      {refusal && (
        <div
          data-testid="wp91-refusal"
          style={{
            background: 'rgba(239,68,68,0.16)',
            border: '1px solid rgba(239,68,68,0.55)',
            color: '#fca5a5',
            borderRadius: 5,
            padding: '6px 8px',
            fontSize: 11,
            lineHeight: 1.4,
            fontFamily: 'monospace',
          }}
        >
          {refusal}
        </div>
      )}

      {result && (
        <div
          data-testid="wp91-readout"
          style={{
            background: 'rgba(15,23,36,0.7)',
            border: '1px solid #243247',
            borderRadius: 5,
            padding: '6px 8px',
            color: '#eceff4',
            fontSize: 11.5,
            fontFamily: 'monospace',
            lineHeight: 1.65,
          }}
        >
          <div>
            Corner <b data-testid="wp91-active-corner">{result.corner}</b> @{' '}
            <b data-testid="wp91-active-temp">{result.tempC.toFixed(1)} °C</b> · {result.region}
          </div>
          <div>
            I_d <b data-testid="wp91-id-ua">{result.idUa.toFixed(2)}</b> µA · g_m{' '}
            <b data-testid="wp91-gm-us">{result.gmUs.toFixed(2)}</b> µS
          </div>
          <div>
            C_gs {(result.cgsF * 1e15).toFixed(3)} fF · C_gd {(result.cgdF * 1e15).toFixed(3)} fF
            {result.soa ? ` · SOA ${result.soa.status}` : ''}
          </div>
          {result.seed !== null && (
            <div data-testid="wp91-seed-readout" style={{ color: '#93c5fd', fontSize: 10.5 }}>
              seed {result.seed} · ΔVth {(result.perturbation.deltaVthV * 1e3).toFixed(2)} mV · R×
              {result.passiveMultiplier.toFixed(4)}
            </div>
          )}
          <div
            data-testid="wp91-citation"
            style={{ color: '#8fa3bc', fontSize: 10, marginTop: 4, lineHeight: 1.35 }}
          >
            {result.citation} · envelope {result.envelope.tempMinC}..{result.envelope.tempMaxC} °C,{' '}
            0..{result.envelope.voltageMaxV} V
          </div>
        </div>
      )}
    </div>
  );
}
