/**
 * Priority 4 (v6.1) — Built-in Zero-Dependency Arduino C/C++ -> ATmega328P Intel .hex Compiler.
 *
 * Emits authentic ATmega328P AVR machine instructions (LDI, OUT, STS, LDS, ANDI, BRNE, BREAK)
 * formatted as checksummed Intel HEX for cycle-accurate execution in `ep-avr`.
 */

// ATmega328P Data-Space Register Addresses
const DDRB = 0x24;
const PORTB = 0x25;
const DDRC = 0x27;
const PORTC = 0x28;
const DDRD = 0x2a;
const PORTD = 0x2b;
const TCCR0A = 0x44;
const TCCR0B = 0x45;
const OCR0A = 0x47;
const ADCL = 0x78;
const ADCH = 0x79;
const ADCSRA = 0x7a;
const ADMUX = 0x7c;
const UCSR0B = 0xc1;
const UDR0 = 0xc6;

// AVR 16-bit opcode encoders (exact match with crates/ep-kernel/ep-avr)
const BREAK_WORD = 0x9598;
const NOP_WORD = 0x0000;

function ldi(reg, imm) {
  const k = imm & 0xff;
  return 0xe000 | ((k & 0xf0) << 4) | (((reg - 16) & 0x0f) << 4) | (k & 0x0f);
}

function ioOut(dataAddr, reg) {
  const a = (dataAddr - 0x20) & 0x3f;
  return 0xb800 | ((a & 0x30) << 5) | ((reg & 0x1f) << 4) | (a & 0x0f);
}

function sts(dataAddr, reg) {
  return [0x9200 | ((reg & 0x1f) << 4), dataAddr & 0xffff];
}

function lds(reg, dataAddr) {
  return [0x9000 | ((reg & 0x1f) << 4), dataAddr & 0xffff];
}

function andi(reg, imm) {
  const k = imm & 0xff;
  return 0x7000 | ((k & 0xf0) << 4) | (((reg - 16) & 0x0f) << 4) | (k & 0x0f);
}

function brne(rel) {
  return 0xf401 | ((rel & 0x7f) << 3);
}

function encodeIntelHex(words) {
  const bytes = [];
  for (const w of words) {
    bytes.push(w & 0xff, (w >> 8) & 0xff);
  }
  const lines = [];
  for (let addr = 0; addr < bytes.length; addr += 16) {
    const chunk = bytes.slice(addr, addr + 16);
    const len = chunk.length;
    const hi = (addr >> 8) & 0xff;
    const lo = addr & 0xff;
    let sum = len + hi + lo;
    let body = '';
    for (const b of chunk) {
      sum += b;
      body += b.toString(16).padStart(2, '0').toUpperCase();
    }
    const cksum = (-sum) & 0xff;
    lines.push(
      `:${len.toString(16).padStart(2, '0').toUpperCase()}${addr
        .toString(16)
        .padStart(4, '0')
        .toUpperCase()}00${body}${cksum.toString(16).padStart(2, '0').toUpperCase()}`
    );
  }
  lines.push(':00000001FF');
  return lines.join('\n');
}

function resolvePin(expr, defines) {
  const raw = expr.trim();
  const mapped = Object.prototype.hasOwnProperty.call(defines, raw) ? defines[raw] : raw;
  if (mapped === 'LED_BUILTIN') return { port: 'B', bit: 5, ddr: DDRB, portReg: PORTB };
  const analog = /^A([0-5])$/.exec(mapped);
  if (analog) {
    const bit = Number(analog[1]);
    return { port: 'C', bit, ddr: DDRC, portReg: PORTC, analogChannel: bit };
  }
  const n = Number(mapped);
  if (!Number.isInteger(n) || n < 0 || n > 19) return null;
  if (n <= 7) return { port: 'D', bit: n, ddr: DDRD, portReg: PORTD };
  if (n <= 13) return { port: 'B', bit: n - 8, ddr: DDRB, portReg: PORTB };
  return { port: 'C', bit: n - 14, ddr: DDRC, portReg: PORTC, analogChannel: n - 14 };
}

function unescapeStringLiteral(lit) {
  return lit
    .replace(/\\n/g, '\n')
    .replace(/\\r/g, '\r')
    .replace(/\\t/g, '\t')
    .replace(/\\"/g, '"')
    .replace(/\\\\/g, '\\');
}

export const DEFAULT_ARDUINO_SKETCH = `// Arduino Uno R3 (ATmega328P) — Electrophysics Lab v6.1
void setup() {
  Serial.begin(9600);
  pinMode(LED_BUILTIN, OUTPUT);
  digitalWrite(LED_BUILTIN, HIGH);
  analogWrite(6, 128);
  Serial.println("EP-V6 UNO READY");
}

void loop() {
  int raw = analogRead(A0);
  delay(1);
}`;

/**
 * Compile an Arduino C/C++ sketch into checksummed ATmega328P Intel HEX.
 */
export function compileArduinoSketchToHex(source) {
  if (typeof source !== 'string' || !source.trim()) {
    return {
      ok: false,
      toolchain: 'builtin-avr-subset',
      intelHex: null,
      wordCount: 0,
      statementsCompiled: 0,
      diagnostics: ['Sketch source is empty.'],
    };
  }

  // Strip block comments while preserving line count
  const noBlock = source.replace(/\/\*[\s\S]*?\*\//g, (m) => m.replace(/[^\n]/g, ' '));
  const rawLines = noBlock.split(/\r?\n/);

  const defines = {};
  const diagnostics = [];
  const words = [];
  const state = {
    ddr: { B: 0, C: 0, D: 0 },
    port: { B: 0, C: 0, D: 0 },
    uartEnabled: false,
  };
  let statementsCompiled = 0;

  const emitUartBytes = (text) => {
    if (!state.uartEnabled) {
      words.push(ldi(16, 1 << 3));
      words.push(...sts(UCSR0B, 16));
      state.uartEnabled = true;
    }
    for (let i = 0; i < text.length; i++) {
      words.push(ldi(16, text.charCodeAt(i) & 0xff));
      words.push(...sts(UDR0, 16));
    }
  };

  for (let lineIdx = 0; lineIdx < rawLines.length; lineIdx++) {
    const lineNo = lineIdx + 1;
    // Strip // comments outside string literals
    const line = rawLines[lineIdx].replace(/\/\/(?=(?:[^"]*"[^"]*")*[^"]*$).*$/, '').trim();
    if (!line) continue;

    // Preprocessor #define
    const defMatch = /^#define\s+([A-Za-z_]\w*)\s+(.+)$/.exec(line);
    if (defMatch) {
      defines[defMatch[1]] = defMatch[2].trim();
      continue;
    }
    if (/^#include\b/.test(line)) continue;

    // Function headers & bare braces
    if (/^(?:void|int)\s+(?:setup|loop)\s*\(\s*\)\s*\{?$/.test(line) || line === '{' || line === '}') {
      continue;
    }

    // Split multiple semicolon-delimited statements on one line
    const stmts = line.split(';').map((s) => s.trim()).filter(Boolean);
    for (const stmt of stmts) {
      if (stmt === '{' || stmt === '}') continue;

      let m = /^pinMode\s*\(\s*([^,]+)\s*,\s*(OUTPUT|INPUT|INPUT_PULLUP)\s*\)$/.exec(stmt);
      if (m) {
        const pin = resolvePin(m[1], defines);
        if (!pin) {
          diagnostics.push(`Line ${lineNo}: invalid Arduino Uno pin '${m[1].trim()}'`);
          continue;
        }
        if (m[2] === 'OUTPUT') {
          state.ddr[pin.port] |= 1 << pin.bit;
        } else {
          state.ddr[pin.port] &= ~(1 << pin.bit);
          if (m[2] === 'INPUT_PULLUP') state.port[pin.port] |= 1 << pin.bit;
        }
        words.push(ldi(16, state.ddr[pin.port]));
        words.push(ioOut(pin.ddr, 16));
        if (m[2] === 'INPUT_PULLUP') {
          words.push(ldi(16, state.port[pin.port]));
          words.push(ioOut(pin.portReg, 16));
        }
        statementsCompiled++;
        continue;
      }

      m = /^digitalWrite\s*\(\s*([^,]+)\s*,\s*(HIGH|LOW|1|0)\s*\)$/.exec(stmt);
      if (m) {
        const pin = resolvePin(m[1], defines);
        if (!pin) {
          diagnostics.push(`Line ${lineNo}: invalid Arduino Uno pin '${m[1].trim()}'`);
          continue;
        }
        const high = m[2] === 'HIGH' || m[2] === '1';
        if (high) state.port[pin.port] |= 1 << pin.bit;
        else state.port[pin.port] &= ~(1 << pin.bit);
        words.push(ldi(16, state.port[pin.port]));
        words.push(ioOut(pin.portReg, 16));
        statementsCompiled++;
        continue;
      }

      m = /^analogWrite\s*\(\s*([^,]+)\s*,\s*([^)]+)\s*\)$/.exec(stmt);
      if (m) {
        const pin = resolvePin(m[1], defines);
        const duty = Number(defines[m[2].trim()] ?? m[2].trim());
        if (!pin || pin.port !== 'D' || pin.bit !== 6) {
          diagnostics.push(`Line ${lineNo}: built-in Timer0 Fast-PWM supports pin 6 (PD6/OC0A)`);
          continue;
        }
        if (!Number.isFinite(duty) || duty < 0 || duty > 255) {
          diagnostics.push(`Line ${lineNo}: analogWrite duty must be in [0, 255]`);
          continue;
        }
        state.ddr.D |= 1 << 6;
        words.push(ldi(16, state.ddr.D));
        words.push(ioOut(DDRD, 16));
        words.push(ldi(16, Math.round(duty)));
        words.push(ioOut(OCR0A, 16));
        words.push(ldi(16, 0x83));
        words.push(ioOut(TCCR0A, 16));
        words.push(ldi(16, 0x01));
        words.push(ioOut(TCCR0B, 16));
        statementsCompiled++;
        continue;
      }

      m = /^Serial\.begin\s*\(\s*(\d+)\s*\)$/.exec(stmt);
      if (m) {
        if (!state.uartEnabled) {
          words.push(ldi(16, 1 << 3));
          words.push(...sts(UCSR0B, 16));
          state.uartEnabled = true;
        }
        statementsCompiled++;
        continue;
      }

      m = /^Serial\.(print|println)\s*\(\s*"((?:\\.|[^"\\])*)"\s*\)$/.exec(stmt);
      if (m) {
        const text = unescapeStringLiteral(m[2]) + (m[1] === 'println' ? '\n' : '');
        emitUartBytes(text);
        statementsCompiled++;
        continue;
      }

      m = /^(?:(?:const\s+)?(?:int|uint16_t|auto)\s+[A-Za-z_]\w*\s*=\s*)?analogRead\s*\(\s*([^)]+)\s*\)$/.exec(stmt);
      if (m) {
        const rawCh = (defines[m[1].trim()] ?? m[1].trim()).replace(/^A/, '');
        const ch = Number(rawCh);
        if (!Number.isInteger(ch) || ch < 0 || ch > 7) {
          diagnostics.push(`Line ${lineNo}: invalid analogRead channel '${m[1].trim()}'`);
          continue;
        }
        words.push(ldi(16, 0x40 | (ch & 0x07)));
        words.push(...sts(ADMUX, 16));
        words.push(ldi(16, 0xc7));
        words.push(...sts(ADCSRA, 16));
        const pollStart = words.length;
        words.push(...lds(16, ADCSRA));
        words.push(andi(16, 0x40));
        const back = -(words.length - pollStart + 1);
        words.push(brne(back));
        words.push(...lds(18, ADCL));
        words.push(...lds(19, ADCH));
        statementsCompiled++;
        continue;
      }

      m = /^delay(?:Microseconds)?\s*\(\s*(\d+)\s*\)$/.exec(stmt);
      if (m) {
        const nops = Math.min(8, Math.max(1, Number(m[1])));
        for (let k = 0; k < nops; k++) words.push(NOP_WORD);
        statementsCompiled++;
        continue;
      }

      diagnostics.push(`Line ${lineNo}: unsupported Arduino statement '${stmt}' (install arduino-cli for full C++ compilation)`);
    }
  }

  if (diagnostics.length > 0 || statementsCompiled === 0) {
    if (statementsCompiled === 0 && diagnostics.length === 0) {
      diagnostics.push('No executable Arduino statements found in sketch.');
    }
    return {
      ok: false,
      toolchain: 'builtin-avr-subset',
      intelHex: null,
      wordCount: 0,
      statementsCompiled,
      diagnostics,
    };
  }

  words.push(BREAK_WORD);
  return {
    ok: true,
    toolchain: 'builtin-avr-subset',
    intelHex: encodeIntelHex(words),
    wordCount: words.length,
    statementsCompiled,
    diagnostics: [],
  };
}