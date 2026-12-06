import React, { useState } from 'react';
import { kernelClient } from '../../desktop/kernelClient.js';
import { desktopBridge } from '../../desktop/bridge.js';
import { flashToast } from '../../state/store.js';
import {
  DEFAULT_ARDUINO_SKETCH,
  compileArduinoSketchToHex,
} from '../../bays/board/arduinoSketchCompiler.mjs';

const SKETCH_TEMPLATES: Record<string, { label: string; code: string }> = {
  uno_ready: {
    label: 'Blink + UART + ADC',
    code: DEFAULT_ARDUINO_SKETCH,
  },
  pb5_off: {
    label: 'PB5 Low / Standby',
    code: `// Standby mode — turn LED_BUILTIN (PB5) OFF
void setup() {
  Serial.begin(9600);
  pinMode(LED_BUILTIN, OUTPUT);
  digitalWrite(LED_BUILTIN, LOW);
  Serial.println("UNO PB5 LOW");
}
void loop() {
  delay(1);
}`,
  },
  pwm_dimmer: {
    label: 'Timer0 D6 PWM 75%',
    code: `// Fast-PWM 75% duty on D6 (PD6/OC0A) + LED_BUILTIN ON
void setup() {
  Serial.begin(9600);
  pinMode(LED_BUILTIN, OUTPUT);
  digitalWrite(LED_BUILTIN, HIGH);
  analogWrite(6, 192);
  Serial.println("PWM D6=75% ACTIVE");
}
void loop() {
  int v = analogRead(A0);
  delay(1);
}`,
  },
};

interface Props {
  supplyV: number;
}

export function BoardArduinoPanel({ supplyV }: Props): React.ReactElement {
  const [sketch, setSketch] = useState(DEFAULT_ARDUINO_SKETCH);
  const [adcV, setAdcV] = useState(2.5);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [toolchain, setToolchain] = useState<string | null>(null);
  const [serialOut, setSerialOut] = useState<string>('');
  const [pins, setPins] = useState<{ pb5: string; pd6: string; adc: number | null; cycles: number } | null>(null);

  const compileAndFlash = async () => {
    setBusy(true);
    setErr(null);
    try {
      let intelHex: string | null = null;
      let usedTool = 'builtin-avr-subset';

      if (desktopBridge.isDesktop()) {
        const nativeRes = await desktopBridge.compileArduinoSketch(sketch);
        if (nativeRes.ok && nativeRes.intelHex) {
          intelHex = nativeRes.intelHex;
          usedTool = nativeRes.toolchain;
        }
      }
      if (!intelHex) {
        const local = compileArduinoSketchToHex(sketch);
        if (!local.ok || !local.intelHex) {
          setErr(local.diagnostics.join(' | ') || 'Arduino compile failed');
          return;
        }
        intelHex = local.intelHex;
        usedTool = `${local.toolchain} (${local.wordCount}w)`;
      }

      setToolchain(usedTool);
      await kernelClient.init();
      const resp = await kernelClient.dispatch('board', {
        kind: 'avrRun',
        intelHex,
        preset: 'usart_hello',
        maxCycles: 20_000,
        vCcV: Math.min(5.5, Math.max(1.8, supplyV)),
        bodLevel: '4.3',
        adcChannels: [{ channel: 0, voltageV: adcV, sourceImpedanceOhm: 1000 }],
      } as never);

      if (!resp.admitted || !resp.data) {
        setErr(resp.reason ?? 'ATmega328P execution refused');
        return;
      }

      const d = resp.data as {
        usartTx?: string;
        pb5Mode?: string;
        pd6Mode?: string;
        adcLastCode?: number;
        cyclesExecuted?: number;
      };
      const pb5Str = String(d.pb5Mode ?? 'Input');
      const pb5High = /High/i.test(pb5Str);
      window.dispatchEvent(new CustomEvent('ep:arduino-pin-state', { detail: { pb5High } }));

      setSerialOut(d.usartTx ?? '');
      setPins({
        pb5: pb5Str,
        pd6: String(d.pd6Mode ?? 'Input'),
        adc: typeof d.adcLastCode === 'number' ? d.adcLastCode : null,
        cycles: Number(d.cyclesExecuted ?? 0),
      });
      flashToast(`Flashed Uno R3 via ${usedTool} · PB5=${pb5High ? 'HIGH' : 'LOW'}`);
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      data-testid="board-arduino-panel"
      style={{
        background: 'rgba(13,18,26,0.9)',
        border: '1px solid #2b4c6f',
        borderRadius: 7,
        padding: 8,
        marginBottom: 8,
      }}
    >
      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 6 }}>
        <span style={{ fontSize: 10.5, fontWeight: 700, letterSpacing: '0.05em', color: '#7dd3fc' }}>
          ARDUINO UNO R3 (ATmega328P)
        </span>
        <select
          aria-label="Arduino sketch template"
          onChange={(e) => {
            const tpl = SKETCH_TEMPLATES[e.target.value];
            if (tpl) setSketch(tpl.code);
          }}
          style={{
            background: '#0f172a',
            color: '#cbd5e1',
            border: '1px solid #334155',
            borderRadius: 4,
            fontSize: 10,
            padding: '2px 4px',
          }}
        >
          {Object.entries(SKETCH_TEMPLATES).map(([id, t]) => (
            <option key={id} value={id}>{t.label}</option>
          ))}
        </select>
      </div>

      <textarea
        data-testid="board-arduino-editor"
        value={sketch}
        onChange={(e) => setSketch(e.target.value)}
        rows={8}
        spellCheck={false}
        style={{
          width: '100%',
          boxSizing: 'border-box',
          background: '#070a0f',
          color: '#e2e8f0',
          border: '1px solid #2b3544',
          borderRadius: 5,
          padding: 6,
          fontFamily: 'monospace',
          fontSize: 10.5,
          lineHeight: 1.4,
          resize: 'vertical',
          marginBottom: 6,
        }}
      />

      <div style={{ display: 'flex', alignItems: 'center', gap: 6, marginBottom: 6 }}>
        <label style={{ fontSize: 10, color: '#94a3b8' }}>A0 (V)</label>
        <input
          type="number"
          step="0.25"
          min="0"
          max="5"
          value={adcV}
          onChange={(e) => setAdcV(Number(e.target.value))}
          style={{
            width: 52,
            background: '#0f172a',
            color: '#e2e8f0',
            border: '1px solid #334155',
            borderRadius: 4,
            padding: '2px 5px',
            fontFamily: 'monospace',
            fontSize: 10.5,
          }}
        />
        <button
          data-testid="board-flash-uno-btn"
          disabled={busy}
          onClick={() => void compileAndFlash()}
          style={{
            flex: 1,
            background: '#15803d',
            border: '1px solid #22c55e',
            borderRadius: 5,
            color: '#f8fafc',
            fontWeight: 700,
            fontSize: 11,
            padding: '4px 8px',
            cursor: 'pointer',
          }}
        >
          {busy ? 'Flashing…' : '▶ Compile & Flash Uno'}
        </button>
      </div>

      {err && (
        <div style={{ color: '#fca5a5', fontSize: 10.5, fontFamily: 'monospace', marginBottom: 5 }}>
          {err}
        </div>
      )}

      {pins && (
        <div style={{ display: 'flex', flexWrap: 'wrap', gap: 4, marginBottom: 5, fontFamily: 'monospace', fontSize: 10 }}>
          <span style={{ padding: '1px 6px', borderRadius: 4, background: /High/i.test(pins.pb5) ? 'rgba(245,158,11,0.22)' : '#1e293b', color: /High/i.test(pins.pb5) ? '#fcd34d' : '#94a3b8' }}>
            PB5/D13: {pins.pb5}
          </span>
          <span style={{ padding: '1px 6px', borderRadius: 4, background: '#1e293b', color: '#93c5fd' }}>
            PD6: {pins.pd6}
          </span>
          {pins.adc !== null && (
            <span style={{ padding: '1px 6px', borderRadius: 4, background: '#1e293b', color: '#86efac' }}>
              ADC0: {pins.adc}
            </span>
          )}
          <span style={{ padding: '1px 6px', borderRadius: 4, background: '#1e293b', color: '#cbd5e1' }}>
            {pins.cycles} cyc
          </span>
        </div>
      )}

      <pre
        data-testid="board-uno-serial"
        style={{
          margin: 0,
          padding: '6px 7px',
          background: '#05080d',
          border: '1px solid #1e293b',
          borderRadius: 5,
          color: '#86efac',
          fontFamily: 'monospace',
          fontSize: 10.5,
          minHeight: 34,
          maxHeight: 80,
          overflowY: 'auto',
          whiteSpace: 'pre-wrap',
        }}
      >
        {serialOut || (toolchain ? `(UART idle · ${toolchain})` : 'Serial Monitor — click Compile & Flash Uno')}
      </pre>
    </div>
  );
}