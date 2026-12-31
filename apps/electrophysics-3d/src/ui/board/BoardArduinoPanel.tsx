import React, { useEffect, useRef, useState } from 'react';
import { kernelClient } from '../../desktop/kernelClient.js';
import { desktopBridge } from '../../desktop/bridge.js';
import { flashToast, store } from '../../state/store.js';
import {
  DEFAULT_ARDUINO_SKETCH,
  compileArduinoSketchToHex,
} from '../../bays/board/arduinoSketchCompiler.mjs';

interface PinSnapshot {
  name: string;
  port: string;
  bit: number;
  mode: string;
  isOutput: boolean;
  high: boolean;
  voltageV: number;
  pwmDuty: number | null;
}

interface OledSnapshot {
  addr: number;
  displayOn: boolean;
  inverted: boolean;
  width: number;
  height: number;
  litPixels: number;
  transactions: number;
  gddramBase64: string | null;
}

interface SessionSnapshot {
  sessionId: number;
  boardProfile: string;
  fCpuHz: number;
  vCcV: number;
  cycles: number;
  simTimeMs: number;
  instructionsExecuted: number;
  halted: boolean;
  breakpointHit: number | null;
  pc: number;
  sp: number;
  sreg: number;
  registers: number[];
  sramPreview: number[];
  serialTxDelta: string;
  serialTxTotal: string;
  pins: PinSnapshot[];
  pwm: Record<string, number>;
  adcLastCode: number;
  shiftRegisterByte: number;
  spiTxCount: number;
  oled: OledSnapshot;
}

const SKETCH_TEMPLATES: Record<string, { label: string; code: string }> = {
  live_plotter: {
    label: 'Live Blink + ADC Plotter + PWM',
    code: `// Real-Time Uno R3: Blink D13, read A0 -> D6 PWM & Serial Plotter
int state = 0;

void setup() {
  Serial.begin(9600);
  pinMode(LED_BUILTIN, OUTPUT);
  pinMode(6, OUTPUT);
  Serial.println("EP-V9 LIVE READY");
}

void loop() {
  int raw = analogRead(A0);
  analogWrite(6, raw);
  if (state == 0) {
    digitalWrite(LED_BUILTIN, HIGH);
    state = 1;
  } else {
    digitalWrite(LED_BUILTIN, LOW);
    state = 0;
  }
  Serial.println(raw);
  delay(8);
}`,
  },
  interactive_echo: {
    label: 'Button D2 -> D13 + Serial RX Echo',
    code: `// Toggle D2 Button in I/O tab & send text in Serial Monitor!
void setup() {
  Serial.begin(9600);
  pinMode(2, INPUT);
  pinMode(LED_BUILTIN, OUTPUT);
  Serial.println("ECHO READY");
}

void loop() {
  int btn = digitalRead(2);
  if (btn == 1) {
    digitalWrite(LED_BUILTIN, HIGH);
  } else {
    digitalWrite(LED_BUILTIN, LOW);
  }
  if (Serial.available() > 0) {
    int ch = Serial.read();
    Serial.write(ch);
  }
  delay(2);
}`,
  },
  ssd1306_oled: {
    label: 'SSD1306 128x64 I2C OLED Graphics',
    code: `// Drives virtual SSD1306 128x64 OLED on I2C 0x3C
int frame = 0;

void setup() {
  Serial.begin(9600);
  Wire.begin();
  Wire.beginTransmission(0x3C);
  Wire.write(0x00);
  Wire.write(0xAF);
  Wire.write(0x20);
  Wire.write(0x00);
  Wire.write(0xB0);
  Wire.write(0x00);
  Wire.write(0x10);
  Wire.endTransmission();
  Serial.println("OLED 0x3C ON");
}

void loop() {
  Wire.beginTransmission(0x3C);
  Wire.write(0x40);
  for (int i = 0; i < 16; i++) {
    int pat = (i + frame) & 1;
    if (pat == 0) {
      Wire.write(0xFF);
    } else {
      Wire.write(0xAA);
    }
  }
  Wire.endTransmission();
  frame = frame + 1;
  delay(4);
}`,
  },
  pwm_spi_74hc595: {
    label: '6-Ch PWM + SPI 74HC595 Bar',
    code: `// 6-Channel Hardware PWM + SPI 74HC595 LED Shift Register
int pat = 1;

void setup() {
  Serial.begin(9600);
  SPI.begin();
  analogWrite(3, 42);
  analogWrite(5, 85);
  analogWrite(6, 128);
  analogWrite(9, 170);
  analogWrite(10, 212);
  analogWrite(11, 245);
  Serial.println("6-CH PWM + SPI READY");
}

void loop() {
  SPI.transfer(pat);
  pat = pat + 1;
  delay(6);
}`,
  },
  classic_ready: {
    label: 'Classic Uno Ready (v6)',
    code: DEFAULT_ARDUINO_SKETCH,
  },
};

const SREG_FLAGS = ['C', 'Z', 'N', 'V', 'S', 'H', 'T', 'I'];
const PWM_PINS = ['D3', 'D5', 'D6', 'D9', 'D10', 'D11'];

interface Props {
  supplyV: number;
}

export function BoardArduinoPanel({ supplyV }: Props): React.ReactElement {
  const [boardProfile, setBoardProfile] = useState<'uno_r3' | 'nano' | 'pro_mini_3v3'>(
    () => store.get().studioConfigs?.arduino?.boardProfile ?? 'uno_r3',
  );
  const [sketch, setSketch] = useState(
    () => store.get().board.workspaceSources?.arduinoSketch ?? SKETCH_TEMPLATES.live_plotter.code,
  );
  const ardOpenedSeqRef = useRef<number>(store.get().projectStatus?.seq ?? 0);
  useEffect(() => {
    const cur = store.get().studioConfigs ?? {};
    if (cur.arduino?.boardProfile !== boardProfile) {
      store.set({ studioConfigs: { ...cur, arduino: { boardProfile } } });
    }
  }, [boardProfile]);
  useEffect(() => store.subscribe(() => {
    const st = store.get();
    if (st.projectStatus?.kind === 'opened' && st.projectStatus.seq !== ardOpenedSeqRef.current) {
      ardOpenedSeqRef.current = st.projectStatus.seq;
      if (st.studioConfigs?.arduino?.boardProfile) setBoardProfile(st.studioConfigs.arduino.boardProfile);
      if (typeof st.board.workspaceSources?.arduinoSketch === 'string') setSketch(st.board.workspaceSources.arduinoSketch);
    }
  }), []);

  useEffect(() => {
    const cur = store.get().board;
    if (cur.workspaceSources?.arduinoSketch !== sketch) {
      store.set({
        board: {
          ...cur,
          workspaceSources: { ...(cur.workspaceSources ?? {}), arduinoSketch: sketch },
        },
      });
    }
  }, [sketch]);

  useEffect(() => {
    return store.subscribe(() => {
      const saved = store.get().board.workspaceSources?.arduinoSketch;
      if (typeof saved === 'string') {
        setSketch((prev) => (prev === saved ? prev : saved));
      }
    });
  }, []);
  const [subTab, setSubTab] = useState<'serial' | 'io' | 'debug'>('serial');
  const [adcVoltages, setAdcVoltages] = useState<[number, number, number]>([2.5, 1.25, 3.75]);
  const [buttons, setButtons] = useState<{ D2: boolean; D3: boolean; D4: boolean }>({ D2: false, D3: false, D4: false });
  const [cyclesPerTick, setCyclesPerTick] = useState<number>(50_000);
  const [serialInput, setSerialInput] = useState<string>('');
  const [bpInput, setBpInput] = useState<string>('');
  const [busy, setBusy] = useState<boolean>(false);
  const [running, setRunning] = useState<boolean>(false);
  const [sessionActive, setSessionActive] = useState<boolean>(false);
  const [err, setErr] = useState<string | null>(null);
  const [toolchain, setToolchain] = useState<string | null>(null);
  const [snap, setSnap] = useState<SessionSnapshot | null>(null);
  const [plotSamples, setPlotSamples] = useState<number[]>([]);

  const oledCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const pendingRxRef = useRef<string>('');
  const steppingRef = useRef<boolean>(false);
  const buttonsRef = useRef(buttons);
  const adcRef = useRef(adcVoltages);
  const supplyRef = useRef(supplyV);
  const cyclesRef = useRef(cyclesPerTick);
  const bpRef = useRef<number[]>([]);

  buttonsRef.current = buttons;
  adcRef.current = adcVoltages;
  supplyRef.current = supplyV;
  cyclesRef.current = cyclesPerTick;

  useEffect(() => {
    const trimmed = bpInput.trim();
    if (!trimmed) {
      bpRef.current = [];
      return;
    }
    const parsed = trimmed.startsWith('0x') || trimmed.startsWith('0X')
      ? parseInt(trimmed.slice(2), 16)
      : parseInt(trimmed, 10);
    bpRef.current = Number.isFinite(parsed) && parsed >= 0 && parsed <= 0x3fff ? [parsed] : [];
  }, [bpInput]);

  const paintOled = (oled: OledSnapshot) => {
    const canvas = oledCanvasRef.current;
    if (!canvas || !oled.gddramBase64) return;
    const ctx = canvas.getContext('2d');
    if (!ctx) return;
    const raw = atob(oled.gddramBase64);
    const img = ctx.createImageData(128, 64);
    const data = img.data;
    for (let page = 0; page < 8; page++) {
      for (let x = 0; x < 128; x++) {
        const byte = raw.charCodeAt(page * 128 + x) & 0xff;
        for (let bit = 0; bit < 8; bit++) {
          const y = page * 8 + bit;
          const lit = oled.displayOn && (oled.inverted ? ((byte & (1 << bit)) === 0) : ((byte & (1 << bit)) !== 0));
          const idx = (y * 128 + x) * 4;
          data[idx] = lit ? 56 : 5;
          data[idx + 1] = lit ? 225 : 10;
          data[idx + 2] = lit ? 255 : 18;
          data[idx + 3] = 255;
        }
      }
    }
    ctx.putImageData(img, 0, 0);
  };

  const applySnapshot = (d: SessionSnapshot) => {
    setSnap(d);
    const d13 = d.pins.find((p) => p.name === 'D13');
    const pb5High = Boolean(d13?.high);
    const pwmD6 = typeof d.pwm?.D6 === 'number' ? d.pwm.D6 : 0;
    window.dispatchEvent(
      new CustomEvent('ep:arduino-pin-state', {
        detail: {
          pb5High,
          pwmD6,
          shiftRegisterByte: d.shiftRegisterByte,
          simTimeMs: d.simTimeMs,
        },
      })
    );

    if (d.oled?.gddramBase64) {
      paintOled(d.oled);
    }

    if (d.serialTxDelta) {
      const nums = d.serialTxDelta
        .split(/[\r\n,;\s]+/)
        .map((s) => Number(s))
        .filter((n) => Number.isFinite(n));
      if (nums.length > 0) {
        setPlotSamples((prev) => [...prev, ...nums].slice(-60));
      }
    }
    if (d.halted || d.breakpointHit !== null) {
      setRunning(false);
    }
  };

  const stepSession = async (singleStep = false) => {
    if (steppingRef.current) return;
    steppingRef.current = true;
    try {
      const rx = pendingRxRef.current;
      pendingRxRef.current = '';
      const resp = await kernelClient.dispatch('board', {
        kind: 'avrSessionStep',
        cycles: cyclesRef.current,
        singleStep,
        serialRx: rx || null,
        digitalInputs: {
          D2: buttonsRef.current.D2,
          D3: buttonsRef.current.D3,
          D4: buttonsRef.current.D4,
        },
        adcChannels: [
          { channel: 0, voltageV: adcRef.current[0], sourceImpedanceOhm: 1000 },
          { channel: 1, voltageV: adcRef.current[1], sourceImpedanceOhm: 1000 },
          { channel: 2, voltageV: adcRef.current[2], sourceImpedanceOhm: 1000 },
        ],
        vCcV: Math.min(5.5, Math.max(1.8, boardProfile === 'pro_mini_3v3' ? 3.3 : supplyRef.current)),
        breakpoints: bpRef.current,
      });
      if (!resp.admitted || !resp.data) {
        setErr(resp.reason ?? 'AVR step refused');
        setRunning(false);
        return;
      }
      applySnapshot(resp.data as unknown as SessionSnapshot);
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
      setRunning(false);
    } finally {
      steppingRef.current = false;
    }
  };

  // Continuous real-time browser stepping timer (~15 Hz UI sync)
  useEffect(() => {
    if (!running || !sessionActive) return;
    const timer = window.setInterval(() => {
      void stepSession(false);
    }, 66);
    return () => window.clearInterval(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [running, sessionActive, boardProfile]);

  const compileAndFlash = async () => {
    setBusy(true);
    setRunning(false);
    setErr(null);
    setPlotSamples([]);
    try {
      let intelHex: string | null = null;
      let usedTool = 'builtin-avr-v8';

      if (desktopBridge.isDesktop()) {
        const nativeRes = await desktopBridge.compileArduinoSketch(sketch);
        if (nativeRes.ok && nativeRes.intelHex) {
          intelHex = nativeRes.intelHex;
          usedTool = nativeRes.toolchain;
        }
      }
      if (!intelHex) {
        const local = compileArduinoSketchToHex(sketch, { continuousLoop: true });
        if (!local.ok || !local.intelHex) {
          setErr(local.diagnostics.join(' | ') || 'Arduino compile failed');
          return;
        }
        intelHex = local.intelHex;
        usedTool = `${local.toolchain} (${local.wordCount}w)`;
      }

      setToolchain(usedTool);
      await kernelClient.init();
      const startResp = await kernelClient.dispatch('board', {
        kind: 'avrSessionStart',
        intelHex,
        boardProfile,
        vCcV: Math.min(5.5, Math.max(1.8, boardProfile === 'pro_mini_3v3' ? 3.3 : supplyV)),
        bodLevel: boardProfile === 'pro_mini_3v3' ? '2.7' : '4.3',
        spiLoopback: true,
      });
      if (!startResp.admitted || !startResp.data) {
        setErr(startResp.reason ?? 'Failed to start AVR session');
        return;
      }
      setSessionActive(true);
      applySnapshot(startResp.data as unknown as SessionSnapshot);
      // Run first tick immediately so setup() output & initial GPIO show right away
      await stepSession(false);
      setRunning(true);
      flashToast(`Running ${boardProfile.toUpperCase()} live via ${usedTool}`);
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  const resetMcu = async () => {
    setRunning(false);
    setPlotSamples([]);
    const resp = await kernelClient.dispatch('board', { kind: 'avrSessionReset' });
    if (resp.admitted && resp.data) {
      applySnapshot(resp.data as unknown as SessionSnapshot);
      flashToast('ATmega328P hardware reset complete');
    }
  };

  const sendSerialRx = () => {
    if (!serialInput) return;
    pendingRxRef.current += serialInput;
    setSerialInput('');
    if (sessionActive && !running) {
      void stepSession(false);
    }
  };

  // Build SVG polyline path for live Serial Plotter
  const plotPath = (() => {
    if (plotSamples.length < 2) return '';
    const minV = Math.min(...plotSamples, 0);
    const maxV = Math.max(...plotSamples, 255);
    const span = Math.max(1, maxV - minV);
    return plotSamples
      .map((v, i) => {
        const x = (i / Math.max(1, plotSamples.length - 1)) * 280;
        const y = 54 - ((v - minV) / span) * 48;
        return `${x.toFixed(1)},${y.toFixed(1)}`;
      })
      .join(' ');
  })();

  return (
    <div
      data-testid="board-arduino-panel"
      style={{
        background: 'rgba(11,17,27,0.95)',
        border: '1px solid #2b4c6f',
        borderRadius: 8,
        padding: 8,
        marginBottom: 8,
        color: '#e2e8f0',
      }}
    >
      {/* Header: Profile + Template */}
      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 6, gap: 4, flexWrap: 'wrap' }}>
        <span style={{ fontSize: 10.5, fontWeight: 700, letterSpacing: '0.05em', color: '#7dd3fc' }}>
          ARDUINO WORKBENCH (ATmega328P)
        </span>
        <div style={{ display: 'flex', gap: 4 }}>
          <select
            aria-label="Board profile"
            value={boardProfile}
            onChange={(e) => setBoardProfile(e.target.value as 'uno_r3' | 'nano' | 'pro_mini_3v3')}
            style={{ background: '#0f172a', color: '#93c5fd', border: '1px solid #334155', borderRadius: 4, fontSize: 9.5, padding: '2px 4px' }}
          >
            <option value="uno_r3">Uno R3 (16MHz/5V)</option>
            <option value="nano">Nano (16MHz/5V)</option>
            <option value="pro_mini_3v3">Pro Mini (8MHz/3.3V)</option>
          </select>
          <select
            aria-label="Arduino sketch template"
            onChange={(e) => {
              const tpl = SKETCH_TEMPLATES[e.target.value];
              if (tpl) setSketch(tpl.code);
            }}
            style={{ background: '#0f172a', color: '#cbd5e1', border: '1px solid #334155', borderRadius: 4, fontSize: 9.5, padding: '2px 4px' }}
          >
            {Object.entries(SKETCH_TEMPLATES).map(([id, t]) => (
              <option key={id} value={id}>{t.label}</option>
            ))}
          </select>
        </div>
      </div>

      {/* Sketch Editor */}
      <textarea
        data-testid="board-arduino-editor"
        value={sketch}
        onChange={(e) => setSketch(e.target.value)}
        rows={8}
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
          fontSize: 10.5,
          lineHeight: 1.38,
          resize: 'vertical',
          marginBottom: 6,
        }}
      />

      {/* Transport Bar: Compile & Run / Pause / Step / Reset / Speed */}
      <div style={{ display: 'flex', gap: 4, alignItems: 'center', marginBottom: 6, flexWrap: 'wrap' }}>
        <button
          data-testid="board-flash-uno-btn"
          disabled={busy}
          onClick={() => void compileAndFlash()}
          style={{
            flex: 2,
            background: '#15803d',
            border: '1px solid #22c55e',
            borderRadius: 5,
            color: '#f8fafc',
            fontWeight: 700,
            fontSize: 10.5,
            padding: '4px 6px',
            cursor: 'pointer',
          }}
        >
          {busy ? 'Flashing...' : '▶ Compile & Run'}
        </button>
        <button
          disabled={!sessionActive}
          onClick={() => setRunning((r) => !r)}
          style={{ background: running ? '#92400e' : '#1e293b', border: '1px solid #475569', borderRadius: 5, color: '#f8fafc', fontSize: 10, padding: '4px 6px', cursor: sessionActive ? 'pointer' : 'not-allowed' }}
        >
          {running ? '⏸ Pause' : '▶ Cont'}
        </button>
        <button
          disabled={!sessionActive || running}
          onClick={() => void stepSession(true)}
          style={{ background: '#1e293b', border: '1px solid #475569', borderRadius: 5, color: '#cbd5e1', fontSize: 10, padding: '4px 6px', cursor: sessionActive && !running ? 'pointer' : 'not-allowed' }}
        >
          Step
        </button>
        <button
          disabled={!sessionActive}
          onClick={() => void resetMcu()}
          style={{ background: '#1e293b', border: '1px solid #475569', borderRadius: 5, color: '#fca5a5', fontSize: 10, padding: '4px 6px', cursor: sessionActive ? 'pointer' : 'not-allowed' }}
        >
          Reset
        </button>
        <select
          aria-label="Clock speed"
          value={String(cyclesPerTick)}
          onChange={(e) => setCyclesPerTick(Number(e.target.value))}
          style={{ background: '#0f172a', color: '#cbd5e1', border: '1px solid #334155', borderRadius: 4, fontSize: 9.5, padding: '3px 4px' }}
        >
          <option value="10000">10k/f</option>
          <option value="50000">50k/f</option>
          <option value="200000">200k/f</option>
        </select>
      </div>

      {err && (
        <div style={{ color: '#fca5a5', background: 'rgba(127,29,29,0.25)', border: '1px solid #7f1d1d', borderRadius: 4, padding: '4px 6px', fontSize: 10, fontFamily: 'monospace', marginBottom: 6 }}>
          {err}
        </div>
      )}

      {/* Live Execution Telemetry Bar */}
      {snap && (
        <div style={{ display: 'flex', flexWrap: 'wrap', gap: 4, marginBottom: 6, fontFamily: 'monospace', fontSize: 9.5 }}>
          <span style={{ padding: '1px 5px', borderRadius: 3, background: running ? 'rgba(34,197,94,0.22)' : '#1e293b', color: running ? '#4ade80' : '#fcd34d', fontWeight: 700 }}>
            {snap.halted ? 'HALTED' : snap.breakpointHit !== null ? `BP 0x${snap.breakpointHit.toString(16)}` : running ? 'LIVE' : 'PAUSED'}
          </span>
          <span style={{ padding: '1px 5px', borderRadius: 3, background: '#1e293b', color: '#93c5fd' }}>
            t={snap.simTimeMs.toFixed(2)}ms
          </span>
          <span style={{ padding: '1px 5px', borderRadius: 3, background: '#1e293b', color: '#cbd5e1' }}>
            PC=0x{snap.pc.toString(16).padStart(4, '0')}
          </span>
          <span style={{ padding: '1px 5px', borderRadius: 3, background: '#1e293b', color: '#86efac' }}>
            ADC={snap.adcLastCode}
          </span>
        </div>
      )}

      {/* Workbench Sub-Tabs */}
      <div style={{ display: 'flex', gap: 3, marginBottom: 6 }}>
        {([
          ['serial', 'Serial & Plotter'],
          ['io', 'I/O, OLED & PWM'],
          ['debug', 'MCU Debugger'],
        ] as const).map(([id, label]) => (
          <button
            key={id}
            data-testid={`arduino-subtab-${id}`}
            onClick={() => setSubTab(id)}
            style={{
              flex: 1,
              padding: '3px 4px',
              borderRadius: 4,
              border: subTab === id ? '1px solid #38bdf8' : '1px solid #263448',
              background: subTab === id ? 'rgba(56,189,248,0.2)' : '#111827',
              color: subTab === id ? '#f0f9ff' : '#94a3b8',
              fontSize: 10,
              fontWeight: subTab === id ? 700 : 500,
              cursor: 'pointer',
            }}
          >
            {label}
          </button>
        ))}
      </div>

      {/* TAB 1: Bidirectional Serial Monitor + Live SVG Serial Plotter */}
      {subTab === 'serial' && (
        <div>
          <pre
            data-testid="board-uno-serial"
            style={{
              margin: '0 0 5px 0',
              padding: '6px 7px',
              background: '#05080d',
              border: '1px solid #1e293b',
              borderRadius: 5,
              color: '#86efac',
              fontFamily: 'monospace',
              fontSize: 10,
              minHeight: 46,
              maxHeight: 92,
              overflowY: 'auto',
              whiteSpace: 'pre-wrap',
            }}
          >
            {snap?.serialTxTotal || (toolchain ? `(UART idle · ${toolchain})` : 'Serial Monitor — click Compile & Run')}
          </pre>
          <div style={{ display: 'flex', gap: 4, marginBottom: 6 }}>
            <input
              data-testid="board-uno-serial-input"
              type="text"
              placeholder="Send Serial RX text..."
              value={serialInput}
              onChange={(e) => setSerialInput(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Enter') sendSerialRx();
              }}
              style={{
                flex: 1,
                background: '#080e18',
                border: '1px solid #334155',
                borderRadius: 4,
                color: '#e2e8f0',
                fontFamily: 'monospace',
                fontSize: 10,
                padding: '3px 6px',
              }}
            />
            <button
              onClick={sendSerialRx}
              style={{ background: 'var(--ep-accent)', border: '1px solid var(--ep-accent)', borderRadius: 4, color: '#081018', fontWeight: 700, fontSize: 10, padding: '3px 8px', cursor: 'pointer' }}
            >
              Send RX
            </button>
          </div>
          <div style={{ background: '#050911', border: '1px solid #1e293b', borderRadius: 5, padding: 4 }}>
            <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 9.5, color: '#64748b', fontFamily: 'monospace', marginBottom: 2 }}>
              <span>LIVE SERIAL PLOTTER</span>
              <span>{plotSamples.length} pts</span>
            </div>
            <svg viewBox="0 0 280 58" style={{ width: '100%', height: 58, display: 'block' }}>
              <line x1={0} y1={29} x2={280} y2={29} stroke="#1e293b" strokeDasharray="3 3" />
              {plotPath && <polyline fill="none" stroke="#38bdf8" strokeWidth={1.6} points={plotPath} />}
            </svg>
          </div>
        </div>
      )}

      {/* TAB 2: Interactive Buttons, Analog Pots, SSD1306 OLED, 20-Pin GPIO, PWM & 74HC595 */}
      {subTab === 'io' && (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
          {/* Interactive Tactile Pushbuttons */}
          <div style={{ display: 'flex', gap: 4, alignItems: 'center' }}>
            <span style={{ fontSize: 9.5, color: '#94a3b8', fontFamily: 'monospace' }}>BTNS:</span>
            {(['D2', 'D3', 'D4'] as const).map((pin) => (
              <button
                key={pin}
                data-testid={`arduino-btn-${pin}`}
                onClick={() => setButtons((b) => ({ ...b, [pin]: !b[pin] }))}
                style={{
                  flex: 1,
                  padding: '3px 4px',
                  borderRadius: 4,
                  border: buttons[pin] ? '1px solid #22c55e' : '1px solid #334155',
                  background: buttons[pin] ? 'rgba(34,197,94,0.28)' : '#0f172a',
                  color: buttons[pin] ? '#86efac' : '#94a3b8',
                  fontFamily: 'monospace',
                  fontSize: 9.5,
                  fontWeight: 700,
                  cursor: 'pointer',
                }}
              >
                {pin}: {buttons[pin] ? 'HIGH' : 'LOW'}
              </button>
            ))}
          </div>

          {/* Analog Potentiometers (A0..A2) */}
          <div style={{ display: 'grid', gridTemplateColumns: 'repeat(3, 1fr)', gap: 5 }}>
            {[0, 1, 2].map((ch) => (
              <label key={ch} style={{ fontSize: 9.5, fontFamily: 'monospace', color: '#94a3b8' }}>
                A{ch}: {adcVoltages[ch].toFixed(2)}V
                <input
                  type="range"
                  min={0}
                  max={5}
                  step={0.05}
                  value={adcVoltages[ch]}
                  onChange={(e) => {
                    const v = Number(e.target.value);
                    setAdcVoltages((prev) => {
                      const next: [number, number, number] = [...prev];
                      next[ch] = v;
                      return next;
                    });
                  }}
                  style={{ width: '100%' }}
                />
              </label>
            ))}
          </div>

          {/* Virtual SSD1306 128x64 I2C OLED Display */}
          <div style={{ background: '#05080f', border: '1px solid #1e3a5f', borderRadius: 5, padding: 5, textAlign: 'center' }}>
            <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 9.5, fontFamily: 'monospace', color: '#7dd3fc', marginBottom: 3 }}>
              <span>SSD1306 OLED (0x3C)</span>
              <span>{snap?.oled.displayOn ? `ON · ${snap.oled.litPixels} px` : 'OFF'}</span>
            </div>
            <canvas
              ref={oledCanvasRef}
              data-testid="board-uno-oled-canvas"
              width={128}
              height={64}
              style={{
                width: 224,
                height: 112,
                background: '#03060c',
                border: '1px solid #334155',
                imageRendering: 'pixelated',
              }}
            />
          </div>

          {/* 20-Pin Live GPIO Logic Grid */}
          {snap && (
            <div style={{ display: 'grid', gridTemplateColumns: 'repeat(5, 1fr)', gap: 3, fontFamily: 'monospace', fontSize: 9 }}>
              {snap.pins.map((p) => (
                <div
                  key={p.name}
                  title={`${p.name} (${p.port}): ${p.mode} · ${p.voltageV.toFixed(2)}V`}
                  style={{
                    padding: '2px 3px',
                    borderRadius: 3,
                    textAlign: 'center',
                    border: '1px solid #1e293b',
                    background: p.high ? 'rgba(34,197,94,0.24)' : '#0a101a',
                    color: p.high ? '#86efac' : '#64748b',
                  }}
                >
                  {p.name}:{p.pwmDuty !== null ? `${Math.round(p.pwmDuty * 100)}%` : p.high ? '1' : '0'}
                </div>
              ))}
            </div>
          )}

          {/* 6-Channel Hardware PWM + 74HC595 Shift Register Bar */}
          {snap && (
            <div style={{ display: 'flex', justifyContent: 'space-between', gap: 6, fontSize: 9.5, fontFamily: 'monospace' }}>
              <div style={{ flex: 1 }}>
                <div style={{ color: '#94a3b8', marginBottom: 2 }}>PWM CHANNELS</div>
                <div style={{ display: 'flex', gap: 3 }}>
                  {PWM_PINS.map((pin) => {
                    const duty = snap.pwm[pin] ?? 0;
                    return (
                      <div key={pin} style={{ flex: 1, textAlign: 'center' }}>
                        <div style={{ height: 22, background: '#0a101a', border: '1px solid #1e293b', display: 'flex', alignItems: 'flex-end' }}>
                          <div style={{ width: '100%', height: `${Math.round(duty * 100)}%`, background: '#f59e0b' }} />
                        </div>
                        <div style={{ fontSize: 8.5, color: '#94a3b8' }}>{pin}</div>
                      </div>
                    );
                  })}
                </div>
              </div>
              <div style={{ width: 92 }}>
                <div style={{ color: '#94a3b8', marginBottom: 2 }}>74HC595: 0x{snap.shiftRegisterByte.toString(16).padStart(2, '0')}</div>
                <div style={{ display: 'grid', gridTemplateColumns: 'repeat(4, 1fr)', gap: 2 }}>
                  {[7, 6, 5, 4, 3, 2, 1, 0].map((b) => {
                    const on = ((snap.shiftRegisterByte >> b) & 1) !== 0;
                    return (
                      <div
                        key={b}
                        style={{
                          height: 11,
                          borderRadius: 2,
                          background: on ? '#ef4444' : '#111827',
                          border: '1px solid #334155',
                        }}
                      />
                    );
                  })}
                </div>
              </div>
            </div>
          )}
        </div>
      )}

      {/* TAB 3: ATmega328P Live Register / SREG / Breakpoint / SRAM Debugger */}
      {subTab === 'debug' && (
        <div style={{ fontFamily: 'monospace', fontSize: 9.5 }}>
          <div style={{ display: 'flex', gap: 4, alignItems: 'center', marginBottom: 5 }}>
            <span style={{ color: '#94a3b8' }}>BP PC:</span>
            <input
              type="text"
              placeholder="0x0010"
              value={bpInput}
              onChange={(e) => setBpInput(e.target.value)}
              style={{ width: 70, background: '#080e18', border: '1px solid #334155', borderRadius: 4, color: '#fcd34d', fontFamily: 'monospace', fontSize: 9.5, padding: '2px 4px' }}
            />
            {snap && (
              <span style={{ color: '#93c5fd' }}>
                SP=0x{snap.sp.toString(16).padStart(4, '0')} · Inst={snap.instructionsExecuted}
              </span>
            )}
          </div>
          {snap ? (
            <>
              <div style={{ display: 'flex', gap: 3, marginBottom: 5 }}>
                {SREG_FLAGS.slice().reverse().map((fl, idx) => {
                  const bit = 7 - idx;
                  const set = ((snap.sreg >> bit) & 1) !== 0;
                  return (
                    <span
                      key={fl}
                      style={{
                        flex: 1,
                        textAlign: 'center',
                        padding: '1px 0',
                        borderRadius: 3,
                        background: set ? 'rgba(250,204,21,0.25)' : '#0a101a',
                        color: set ? '#fde047' : '#475569',
                        border: '1px solid #1e293b',
                      }}
                    >
                      {fl}
                    </span>
                  );
                })}
              </div>
              <div style={{ display: 'grid', gridTemplateColumns: 'repeat(4, 1fr)', gap: 2, marginBottom: 5 }}>
                {snap.registers.slice(0, 24).map((val, r) => (
                  <div key={r} style={{ background: '#080e18', padding: '1px 3px', borderRadius: 2, color: val ? '#e2e8f0' : '#475569' }}>
                    r{r}: {val.toString(16).padStart(2, '0')}
                  </div>
                ))}
              </div>
              <div style={{ color: '#64748b', marginBottom: 2 }}>SRAM 0x0100..0x011F:</div>
              <div style={{ background: '#05080f', padding: 4, borderRadius: 4, color: '#93c5fd', wordBreak: 'break-all' }}>
                {snap.sramPreview.slice(0, 32).map((b) => b.toString(16).padStart(2, '0')).join(' ')}
              </div>
            </>
          ) : (
            <div style={{ color: '#64748b' }}>Compile & Run a sketch to inspect ATmega328P registers and SRAM.</div>
          )}
        </div>
      )}
    </div>
  );
}