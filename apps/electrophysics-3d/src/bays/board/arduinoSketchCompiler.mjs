/**
 * v8.0 Phase 5 — Zero-Dependency Built-In Arduino C/C++ -> ATmega328P Intel .hex Compiler.
 *
 * Compiles structured Arduino C sketches (variables, 1D arrays, for/while loops, if/else,
 * user functions, ISR() & attachInterrupt(), all 6 hardware PWM channels, digitalRead,
 * analogRead, SPI, Wire/I2C, shiftOut, and Serial.print/println) directly into authentic
 * ATmega328P AVR8 machine instructions formatted as checksummed Intel HEX.
 */

// ATmega328P Data-Space Register Addresses
const PINB = 0x23, DDRB = 0x24, PORTB = 0x25;
const PINC = 0x26, DDRC = 0x27, PORTC = 0x28;
const PIND = 0x29, DDRD = 0x2a, PORTD = 0x2b;
const EIMSK = 0x3d;
const TCCR0A = 0x44, TCCR0B = 0x45, TCNT0 = 0x46, OCR0A = 0x47, OCR0B = 0x48;
const SPCR = 0x4c, SPSR = 0x4d, SPDR = 0x4e;
const SREG = 0x5f;
const EICRA = 0x69;
const TIMSK0 = 0x6e, TIMSK1 = 0x6f, TIMSK2 = 0x70;
const ADCL = 0x78, ADCH = 0x79, ADCSRA = 0x7a, ADMUX = 0x7c;
const TCCR1A = 0x80, TCCR1B = 0x81, OCR1AL = 0x88, OCR1AH = 0x89, OCR1BL = 0x8a, OCR1BH = 0x8b;
const TCCR2A = 0xb0, TCCR2B = 0xb1, OCR2A = 0xb3, OCR2B = 0xb4;
const TWDR = 0xbb, TWCR = 0xbc;
const UCSR0A = 0xc0, UCSR0B = 0xc1, UDR0 = 0xc6;

const ISR_VECTORS = Object.freeze({
  INT0_vect: 0x0002,
  INT1_vect: 0x0004,
  PCINT0_vect: 0x0006,
  PCINT1_vect: 0x0008,
  PCINT2_vect: 0x000a,
  TIMER2_COMPA_vect: 0x000e,
  TIMER2_COMPB_vect: 0x0010,
  TIMER2_OVF_vect: 0x0012,
  TIMER1_COMPA_vect: 0x0016,
  TIMER1_COMPB_vect: 0x0018,
  TIMER1_OVF_vect: 0x001a,
  TIMER0_COMPA_vect: 0x001c,
  TIMER0_COMPB_vect: 0x001e,
  TIMER0_OVF_vect: 0x0020,
  SPI_STC_vect: 0x0022,
  USART_RX_vect: 0x0024,
  ADC_vect: 0x002a,
  TWI_vect: 0x0030,
});

// AVR 16-bit opcode encoders (bit-exact with crates/ep-kernel/ep-avr)
const NOP_WORD = 0x0000;
const RET_WORD = 0x9508;
const RETI_WORD = 0x9518;
const BREAK_WORD = 0x9598;
const SEI_WORD = 0x9478;
const CLI_WORD = 0x94f8;

function encRdRr(base, d, r) {
  return base | ((r & 0x10) << 5) | ((d & 0x1f) << 4) | (r & 0x0f);
}
function encImm(base, d, k) {
  const b = k & 0xff;
  return base | ((b & 0xf0) << 4) | (((d - 16) & 0x0f) << 4) | (b & 0x0f);
}

const ldi = (d, k) => encImm(0xe000, d, k);
const cpi = (d, k) => encImm(0x3000, d, k);
const subi = (d, k) => encImm(0x5000, d, k);
const ori = (d, k) => encImm(0x6000, d, k);
const andi = (d, k) => encImm(0x7000, d, k);
const add = (d, r) => encRdRr(0x0c00, d, r);
const sub = (d, r) => encRdRr(0x1800, d, r);
const cp = (d, r) => encRdRr(0x1400, d, r);
const andOp = (d, r) => encRdRr(0x2000, d, r);
const eor = (d, r) => encRdRr(0x2400, d, r);
const orOp = (d, r) => encRdRr(0x2800, d, r);
const mov = (d, r) => encRdRr(0x2c00, d, r);
const inc = (d) => 0x9403 | ((d & 0x1f) << 4);
const dec = (d) => 0x940a | ((d & 0x1f) << 4);
const lsr = (d) => 0x9406 | ((d & 0x1f) << 4);
const push = (r) => 0x920f | ((r & 0x1f) << 4);
const pop = (d) => 0x900f | ((d & 0x1f) << 4);
const ldZ = (d) => 0x8000 | ((d & 0x1f) << 4);
const stZ = (r) => 0x8200 | ((r & 0x1f) << 4);
const adc = (d, r) => encRdRr(0x1c00, d, r);

function ioIn(d, dataAddr) {
  const a = (dataAddr - 0x20) & 0x3f;
  return 0xb000 | ((a & 0x30) << 5) | ((d & 0x1f) << 4) | (a & 0x0f);
}
function ioOut(dataAddr, r) {
  const a = (dataAddr - 0x20) & 0x3f;
  return 0xb800 | ((a & 0x30) << 5) | ((r & 0x1f) << 4) | (a & 0x0f);
}
function sbi(dataAddr, bit) {
  const a = (dataAddr - 0x20) & 0x1f;
  return 0x9a00 | (a << 3) | (bit & 7);
}
function cbi(dataAddr, bit) {
  const a = (dataAddr - 0x20) & 0x1f;
  return 0x9800 | (a << 3) | (bit & 7);
}
const sts = (dataAddr, r) => [0x9200 | ((r & 0x1f) << 4), dataAddr & 0xffff];
const lds = (d, dataAddr) => [0x9000 | ((d & 0x1f) << 4), dataAddr & 0xffff];
const rjmp = (rel) => 0xc000 | (rel & 0x0fff);
const rcall = (rel) => 0xd000 | (rel & 0x0fff);
const breq = (rel) => 0xf001 | ((rel & 0x7f) << 3);
const brne = (rel) => 0xf401 | ((rel & 0x7f) << 3);
const brlo = (rel) => 0xf000 | ((rel & 0x7f) << 3);
const brsh = (rel) => 0xf400 | ((rel & 0x7f) << 3);

function encodeIntelHex(words) {
  const bytes = [];
  for (const w of words) bytes.push(w & 0xff, (w >> 8) & 0xff);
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
  const raw = String(expr).trim();
  const mapped = Object.prototype.hasOwnProperty.call(defines, raw) ? defines[raw] : raw;
  if (mapped === 'LED_BUILTIN') return { port: 'B', bit: 5, ddr: DDRB, portReg: PORTB, pinReg: PINB, num: 13 };
  const analog = /^A([0-5])$/.exec(mapped);
  if (analog) {
    const bit = Number(analog[1]);
    return { port: 'C', bit, ddr: DDRC, portReg: PORTC, pinReg: PINC, analogChannel: bit, num: 14 + bit };
  }
  const n = Number(mapped);
  if (!Number.isInteger(n) || n < 0 || n > 19) return null;
  if (n <= 7) return { port: 'D', bit: n, ddr: DDRD, portReg: PORTD, pinReg: PIND, num: n };
  if (n <= 13) return { port: 'B', bit: n - 8, ddr: DDRB, portReg: PORTB, pinReg: PINB, num: n };
  return { port: 'C', bit: n - 14, ddr: DDRC, portReg: PORTC, pinReg: PINC, analogChannel: n - 14, num: n };
}

function unescapeStringLiteral(lit) {
  return lit
    .replace(/\\n/g, '\n')
    .replace(/\\r/g, '\r')
    .replace(/\\t/g, '\t')
    .replace(/\\"/g, '"')
    .replace(/\\\\/g, '\\');
}

function parseIntLit(tok, defines) {
  const s = (Object.prototype.hasOwnProperty.call(defines, tok) ? defines[tok] : tok).trim();
  if (s === 'HIGH' || s === 'true') return 1;
  if (s === 'LOW' || s === 'false') return 0;
  if (/^0x[0-9a-fA-F]+$/.test(s)) return parseInt(s, 16);
  if (/^0b[01]+$/.test(s)) return parseInt(s.slice(2), 2);
  if (/^-?\d+$/.test(s)) return parseInt(s, 10);
  if (/^'.'$/.test(s)) return s.charCodeAt(1);
  return null;
}

export const DEFAULT_ARDUINO_SKETCH = `// Arduino Uno R3 (ATmega328P) — Electrophysics Lab v8.0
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

// Strip comments while preserving exact 1-based line numbers
function stripCommentsPreserveLines(source) {
  let out = '';
  let inStr = false;
  let i = 0;
  while (i < source.length) {
    const ch = source[i];
    const nxt = source[i + 1];
    if (!inStr && ch === '/' && nxt === '/') {
      while (i < source.length && source[i] !== '\n') i++;
      continue;
    }
    if (!inStr && ch === '/' && nxt === '*') {
      i += 2;
      while (i < source.length && !(source[i] === '*' && source[i + 1] === '/')) {
        if (source[i] === '\n') out += '\n';
        i++;
      }
      i += 2;
      continue;
    }
    if (ch === '"' && source[i - 1] !== '\\') inStr = !inStr;
    out += ch;
    i++;
  }
  return out;
}

function findMatchingBrace(src, openIdx) {
  let depth = 0;
  let inStr = false;
  for (let i = openIdx; i < src.length; i++) {
    const ch = src[i];
    if (ch === '"' && src[i - 1] !== '\\') inStr = !inStr;
    if (inStr) continue;
    if (ch === '{') depth++;
    else if (ch === '}') {
      depth--;
      if (depth === 0) return i;
    }
  }
  return -1;
}

function lineAt(src, idx) {
  let line = 1;
  for (let i = 0; i < idx && i < src.length; i++) if (src[i] === '\n') line++;
  return line;
}

function splitTopLevelCommas(str) {
  const parts = [];
  let cur = '';
  let depth = 0;
  let inStr = false;
  for (let i = 0; i < str.length; i++) {
    const ch = str[i];
    if (ch === '"' && str[i - 1] !== '\\') inStr = !inStr;
    if (!inStr) {
      if (ch === '(' || ch === '[') depth++;
      else if (ch === ')' || ch === ']') depth--;
      else if (ch === ',' && depth === 0) {
        parts.push(cur.trim());
        cur = '';
        continue;
      }
    }
    cur += ch;
  }
  if (cur.trim()) parts.push(cur.trim());
  return parts;
}

// Parse a brace-delimited body into structured AST statements
function parseBlock(src, startIdx, endIdx, diagnostics) {
  const stmts = [];
  let i = startIdx;

  const skipWs = () => {
    while (i < endIdx && /\s/.test(src[i])) i++;
  };

  while (i < endIdx) {
    skipWs();
    if (i >= endIdx) break;
    if (src[i] === ';') { i++; continue; }
    const stmtLine = lineAt(src, i);

    // for (...) { ... }
    if (src.slice(i, endIdx).startsWith('for') && /^for\s*\(/.test(src.slice(i, endIdx))) {
      const pOpen = src.indexOf('(', i);
      let d = 0, pClose = -1;
      for (let k = pOpen; k < endIdx; k++) {
        if (src[k] === '(') d++;
        else if (src[k] === ')') { d--; if (d === 0) { pClose = k; break; } }
      }
      if (pClose < 0) { diagnostics.push(`Line ${stmtLine}: unterminated for(...) header`); break; }
      const header = src.slice(pOpen + 1, pClose);
      const parts = header.split(';').map((s) => s.trim());
      if (parts.length !== 3) { diagnostics.push(`Line ${stmtLine}: invalid for(init; cond; step)`); break; }
      i = pClose + 1;
      skipWs();
      let body;
      if (src[i] === '{') {
        const bClose = findMatchingBrace(src, i);
        if (bClose < 0) { diagnostics.push(`Line ${stmtLine}: unterminated for block`); break; }
        body = parseBlock(src, i + 1, bClose, diagnostics);
        i = bClose + 1;
      } else {
        const semi = src.indexOf(';', i);
        if (semi < 0 || semi >= endIdx) { diagnostics.push(`Line ${stmtLine}: missing ';' in for body`); break; }
        body = [{ kind: 'raw', text: src.slice(i, semi).trim(), line: lineAt(src, i) }];
        i = semi + 1;
      }
      stmts.push({ kind: 'for', init: parts[0], cond: parts[1], step: parts[2], body, line: stmtLine });
      continue;
    }

    // while (...) { ... }
    if (src.slice(i, endIdx).startsWith('while') && /^while\s*\(/.test(src.slice(i, endIdx))) {
      const pOpen = src.indexOf('(', i);
      let d = 0, pClose = -1;
      for (let k = pOpen; k < endIdx; k++) {
        if (src[k] === '(') d++;
        else if (src[k] === ')') { d--; if (d === 0) { pClose = k; break; } }
      }
      if (pClose < 0) { diagnostics.push(`Line ${stmtLine}: unterminated while(...)`); break; }
      const cond = src.slice(pOpen + 1, pClose).trim();
      i = pClose + 1;
      skipWs();
      let body;
      if (src[i] === '{') {
        const bClose = findMatchingBrace(src, i);
        if (bClose < 0) { diagnostics.push(`Line ${stmtLine}: unterminated while block`); break; }
        body = parseBlock(src, i + 1, bClose, diagnostics);
        i = bClose + 1;
      } else {
        const semi = src.indexOf(';', i);
        if (semi < 0 || semi >= endIdx) { diagnostics.push(`Line ${stmtLine}: missing ';' in while body`); break; }
        body = [{ kind: 'raw', text: src.slice(i, semi).trim(), line: lineAt(src, i) }];
        i = semi + 1;
      }
      stmts.push({ kind: 'while', cond, body, line: stmtLine });
      continue;
    }

    // if (...) { ... } [else { ... }]
    if (src.slice(i, endIdx).startsWith('if') && /^if\s*\(/.test(src.slice(i, endIdx))) {
      const pOpen = src.indexOf('(', i);
      let d = 0, pClose = -1;
      for (let k = pOpen; k < endIdx; k++) {
        if (src[k] === '(') d++;
        else if (src[k] === ')') { d--; if (d === 0) { pClose = k; break; } }
      }
      if (pClose < 0) { diagnostics.push(`Line ${stmtLine}: unterminated if(...)`); break; }
      const cond = src.slice(pOpen + 1, pClose).trim();
      i = pClose + 1;
      skipWs();
      let thenBody;
      if (src[i] === '{') {
        const bClose = findMatchingBrace(src, i);
        if (bClose < 0) { diagnostics.push(`Line ${stmtLine}: unterminated if block`); break; }
        thenBody = parseBlock(src, i + 1, bClose, diagnostics);
        i = bClose + 1;
      } else {
        const semi = src.indexOf(';', i);
        if (semi < 0 || semi >= endIdx) { diagnostics.push(`Line ${stmtLine}: missing ';' in if body`); break; }
        thenBody = [{ kind: 'raw', text: src.slice(i, semi).trim(), line: lineAt(src, i) }];
        i = semi + 1;
      }
      skipWs();
      let elseBody = null;
      if (src.slice(i, endIdx).startsWith('else') && /^else\b/.test(src.slice(i, endIdx))) {
        i += 4;
        skipWs();
        if (src[i] === '{') {
          const bClose = findMatchingBrace(src, i);
          if (bClose < 0) { diagnostics.push(`Line ${stmtLine}: unterminated else block`); break; }
          elseBody = parseBlock(src, i + 1, bClose, diagnostics);
          i = bClose + 1;
        } else {
          const semi = src.indexOf(';', i);
          if (semi < 0 || semi >= endIdx) { diagnostics.push(`Line ${stmtLine}: missing ';' in else body`); break; }
          elseBody = [{ kind: 'raw', text: src.slice(i, semi).trim(), line: lineAt(src, i) }];
          i = semi + 1;
        }
      }
      stmts.push({ kind: 'if', cond, thenBody, elseBody, line: stmtLine });
      continue;
    }

    // Semicolon-terminated statement (handles brace initializers like `int a[3] = {1,2,3};`)
    let inStr = false;
    let braceDepth = 0;
    let semi = -1;
    for (let k = i; k < endIdx; k++) {
      const ch = src[k];
      if (ch === '"' && src[k - 1] !== '\\') inStr = !inStr;
      if (!inStr) {
        if (ch === '{') braceDepth++;
        else if (ch === '}') braceDepth--;
        else if (ch === ';' && braceDepth === 0) { semi = k; break; }
      }
    }
    if (semi < 0) {
      const rem = src.slice(i, endIdx).trim();
      if (rem) diagnostics.push(`Line ${stmtLine}: missing ';' after '${rem}'`);
      break;
    }
    const text = src.slice(i, semi).trim();
    if (text) stmts.push({ kind: 'raw', text, line: stmtLine });
    i = semi + 1;
  }
  return stmts;
}

export const SUPPORTED_ARDUINO_SYSTEM_INCLUDES = Object.freeze([
  'Arduino.h',
  'stdint.h',
  'stdbool.h',
  'avr/io.h',
  'avr/interrupt.h',
  'SPI.h',
  'Wire.h',
]);

const SUPPORTED_ARDUINO_INCLUDE_SET = new Set(SUPPORTED_ARDUINO_SYSTEM_INCLUDES);
const MAX_INCLUDE_DEPTH = 16;
const MAX_EXPANDED_CHARS = 262_144;

function normalizeHeaderPath(rawPath) {
  const trimmed = String(rawPath || '').trim();
  if (!trimmed) return { ok: false, reason: 'empty header path' };
  if (trimmed.includes('\\') || trimmed.startsWith('/') || /^[A-Za-z]:/.test(trimmed)) {
    return { ok: false, reason: `absolute or backslash header path '${trimmed}' refused fail-closed` };
  }
  const parts = trimmed.split('/').filter((p) => p.length > 0 && p !== '.');
  if (parts.length === 0 || parts.some((p) => p === '..')) {
    return { ok: false, reason: `parent-directory traversal in #include '${trimmed}' refused fail-closed` };
  }
  return { ok: true, normalized: parts.join('/') };
}

function stripOuterIncludeGuard(cleanSrc, guardMacros) {
  const pragmaRe = /^[ \t]*#pragma[ \t]+once[ \t]*$/gm;
  const hasPragmaOnce = pragmaRe.test(cleanSrc);
  let body = cleanSrc.replace(pragmaRe, (full) => ' '.repeat(full.length));

  const guardStart = /^(\s*)#ifndef[ \t]+([A-Za-z_]\w*)[ \t]*\r?\n[ \t]*#define[ \t]+([A-Za-z_]\w*)[ \t]*(?:\r?\n|$)/.exec(body);
  const guardEnd = /\r?\n[ \t]*#endif[ \t]*\s*$/.exec(body);
  if (guardStart && guardEnd && guardStart[2] === guardStart[3]) {
    const macro = guardStart[2];
    if (guardMacros.has(macro)) {
      return { skipped: true, hasPragmaOnce, body: '' };
    }
    guardMacros.add(macro);
    body = body.slice(guardStart[0].length, guardEnd.index);
  }
  return { skipped: false, hasPragmaOnce, body };
}

/**
 * Wave 6B (#178 / audit 3.9) — Fail-Closed Multi-File Arduino #include Resolver.
 *
 * Recursively expands user-provided virtual header files (`files: Record<string, string>`),
 * honors `#pragma once` and `#ifndef`/`#define`/`#endif` include guards, and refuses cycles,
 * path traversals, depth overflow, and unresolved headers fail-closed.
 */
export function resolveArduinoProjectSources(mainSource, projectFiles = {}, options = {}) {
  const mainName = String((options && options.mainFile) || 'sketch.ino');
  const diagnostics = [];
  const resolvedFiles = [];
  const systemIncludes = [];
  const includedOnce = new Set();
  const guardMacros = new Set();

  const vfs = new Map();
  if (projectFiles && typeof projectFiles === 'object') {
    for (const [rawKey, content] of Object.entries(projectFiles)) {
      if (typeof content !== 'string') continue;
      const norm = normalizeHeaderPath(rawKey);
      if (!norm.ok) {
        diagnostics.push(`Invalid project header '${rawKey}': ${norm.reason}`);
        continue;
      }
      vfs.set(norm.normalized, content);
    }
  }

  let totalChars = 0;

  function expandUnit(unitName, rawText, stack) {
    if (stack.length > MAX_INCLUDE_DEPTH) {
      diagnostics.push(`Include depth exceeded ${MAX_INCLUDE_DEPTH} while resolving '${unitName}'`);
      return '';
    }
    const clean = stripCommentsPreserveLines(rawText);
    const guarded = stripOuterIncludeGuard(clean, guardMacros);
    if (guarded.skipped) {
      return '';
    }
    if (guarded.hasPragmaOnce && unitName !== mainName) {
      if (includedOnce.has(unitName)) {
        return '';
      }
      includedOnce.add(unitName);
    }

    const out = guarded.body.replace(/^[ \t]*#include[^\r\n]*/gm, (full, offset) => {
      const ln = lineAt(guarded.body, offset);
      const m = /^[ \t]*#include[ \t]*([<"])([^>"]+)[>"][ \t]*$/.exec(full);
      if (!m) {
        diagnostics.push(`${unitName}:${ln}: malformed #include directive '${full.trim()}'`);
        return ' '.repeat(full.length);
      }
      const delim = m[1];
      const targetRaw = m[2].trim();
      if (SUPPORTED_ARDUINO_INCLUDE_SET.has(targetRaw)) {
        if (!systemIncludes.includes(targetRaw)) systemIncludes.push(targetRaw);
        return ' '.repeat(full.length);
      }

      const norm = normalizeHeaderPath(targetRaw);
      if (!norm.ok) {
        diagnostics.push(`${unitName}:${ln}: ${norm.reason}`);
        return ' '.repeat(full.length);
      }
      const target = norm.normalized;

      if (vfs.has(target)) {
        if (stack.includes(target)) {
          const cycle = [...stack, target].join(' -> ');
          diagnostics.push(`${unitName}:${ln}: circular #include detected (${cycle})`);
          return ' '.repeat(full.length);
        }
        if (includedOnce.has(target)) {
          return ' '.repeat(full.length);
        }
        if (!resolvedFiles.includes(target)) resolvedFiles.push(target);
        const expanded = expandUnit(target, vfs.get(target), [...stack, target]);
        totalChars += expanded.length;
        if (totalChars > MAX_EXPANDED_CHARS) {
          diagnostics.push(`Expanded sketch size exceeds ${MAX_EXPANDED_CHARS} byte limit`);
          return '';
        }
        return `\n${expanded}\n`;
      }

      const avail = vfs.size > 0 ? `; project headers: ${Array.from(vfs.keys()).join(', ')}` : '';
      if (delim === '<' || vfs.size === 0) {
        diagnostics.push(
          `Line ${ln}: unsupported #include '${targetRaw}' refused fail-closed (supported: ${SUPPORTED_ARDUINO_SYSTEM_INCLUDES.join(', ')}${avail})`,
        );
      } else {
        diagnostics.push(
          `${unitName}:${ln}: missing #include '${targetRaw}' refused fail-closed (supported system: ${SUPPORTED_ARDUINO_SYSTEM_INCLUDES.join(', ')}${avail})`,
        );
      }
      return ' '.repeat(full.length);
    });

    return out;
  }

  const flattenedSource = expandUnit(mainName, String(mainSource || ''), [mainName]);
  return {
    ok: diagnostics.length === 0,
    flattenedSource,
    resolvedFiles,
    systemIncludes,
    diagnostics,
  };
}

/**
 * Compile an Arduino C/C++ sketch (single-file or multi-file with headers) into checksummed ATmega328P Intel HEX.
 */
export function compileArduinoSketchToHex(source, options = {}) {
  const continuousLoop = Boolean(options && options.continuousLoop);
  if (typeof source !== 'string' || !source.trim()) {
    return {
      ok: false,
      toolchain: 'builtin-avr-v8',
      intelHex: null,
      wordCount: 0,
      statementsCompiled: 0,
      resolvedFiles: [],
      systemIncludes: [],
      diagnostics: ['Sketch source is empty.'],
    };
  }

  const resolved = resolveArduinoProjectSources(
    source,
    options && options.files ? options.files : {},
    { mainFile: options && options.mainFile ? options.mainFile : 'sketch.ino' },
  );
  const defines = {};
  const diagnostics = [...resolved.diagnostics];

  // Extract preprocessor #define directives (with or without value) while preserving line positions
  let topSrc = resolved.flattenedSource.replace(/^[ \t]*#define[ \t]+([A-Za-z_]\w*)(?:[ \t]+([^\r\n]*))?/gm, (full, k, v) => {
    defines[k] = typeof v === 'string' && v.trim().length > 0 ? v.trim() : '1';
    return ' '.repeat(full.length);
  });

  // Parse top-level declarations: functions, ISRs, and global variables/arrays
  const functions = new Map(); // name -> { body, params, line }
  const isrs = new Map();      // vectName -> { body, line }
  const globals = [];

  let pos = 0;
  while (pos < topSrc.length) {
    while (pos < topSrc.length && /\s/.test(topSrc[pos])) pos++;
    if (pos >= topSrc.length) break;
    const ln = lineAt(topSrc, pos);
    const rest = topSrc.slice(pos);

    // ISR(VECTOR_vect) { ... }
    const isrM = /^ISR\s*\(\s*([A-Za-z_]\w*)\s*\)\s*\{/.exec(rest);
    if (isrM) {
      const openIdx = pos + isrM[0].length - 1;
      const closeIdx = findMatchingBrace(topSrc, openIdx);
      if (closeIdx < 0) { diagnostics.push(`Line ${ln}: unterminated ISR(${isrM[1]})`); break; }
      if (!Object.prototype.hasOwnProperty.call(ISR_VECTORS, isrM[1])) {
        diagnostics.push(`Line ${ln}: unknown ATmega328P ISR vector '${isrM[1]}'`);
      } else {
        isrs.set(isrM[1], { body: parseBlock(topSrc, openIdx + 1, closeIdx, diagnostics), line: ln });
      }
      pos = closeIdx + 1;
      continue;
    }

    // Function definition: void|int|uint8_t name(...) { ... }
    const fnM = /^(?:void|int|uint8_t|uint16_t|byte)\s+([A-Za-z_]\w*)\s*\(([^)]*)\)\s*\{/.exec(rest);
    if (fnM) {
      const openIdx = pos + fnM[0].length - 1;
      const closeIdx = findMatchingBrace(topSrc, openIdx);
      if (closeIdx < 0) { diagnostics.push(`Line ${ln}: unterminated function '${fnM[1]}'`); break; }
      const params = fnM[2].trim()
        ? fnM[2].split(',').map((p) => p.trim().split(/\s+/).pop())
        : [];
      functions.set(fnM[1], {
        params,
        body: parseBlock(topSrc, openIdx + 1, closeIdx, diagnostics),
        line: ln,
      });
      pos = closeIdx + 1;
      continue;
    }

    // Global variable/array declaration ending in ';'
    let braceDepth = 0, semi = -1;
    for (let k = pos; k < topSrc.length; k++) {
      if (topSrc[k] === '{') braceDepth++;
      else if (topSrc[k] === '}') braceDepth--;
      else if (topSrc[k] === ';' && braceDepth === 0) { semi = k; break; }
    }
    if (semi < 0) {
      diagnostics.push(`Line ${ln}: unexpected top-level syntax '${rest.slice(0, 40).trim()}'`);
      break;
    }
    globals.push({ kind: 'raw', text: topSrc.slice(pos, semi).trim(), line: ln });
    pos = semi + 1;
  }

  // SRAM symbol table (0x0120..0x07FF)
  let nextSram = 0x0120;
  const vars = new Map(); // name -> { addr, len (1 for scalar, >1 for array) }
  const allocVar = (name, len = 1) => {
    if (vars.has(name)) return vars.get(name);
    const sym = { addr: nextSram, len };
    nextSram += len;
    vars.set(name, sym);
    return sym;
  };

  // Code buffer & deferred fixups (for RJMP / RCALL / helper routines)
  const words = [];
  const callFixups = []; // { idx, targetName }
  const isrAttachMap = new Map(); // vectName -> fnName
  let needsPrintU8Helper = false;
  const printU8Calls = [];

  const state = {
    uartEnabled: false,
    spiEnabled: false,
    twiEnabled: false,
  };
  let statementsCompiled = 0;

  const ensureUart = () => {
    if (!state.uartEnabled) {
      words.push(ldi(16, 1 << 3));
      words.push(...sts(UCSR0B, 16));
      state.uartEnabled = true;
    }
  };

  const emitUartBytes = (text) => {
    ensureUart();
    for (let k = 0; k < text.length; k++) {
      words.push(ldi(16, text.charCodeAt(k) & 0xff));
      words.push(...sts(UDR0, 16));
    }
  };

  // Evaluate an 8-bit expression into register `destReg` (default r16)
  const emitExpr = (exprRaw, destReg, lineNo) => {
    const expr = exprRaw.trim();
    const lit = parseIntLit(expr, defines);
    if (lit !== null) {
      words.push(ldi(destReg, lit & 0xff));
      return true;
    }

    // analogRead(ch)
    let m = /^analogRead\s*\(\s*([^)]+)\s*\)$/.exec(expr);
    if (m) {
      const rawCh = (defines[m[1].trim()] ?? m[1].trim()).replace(/^A/, '');
      const ch = Number(rawCh);
      if (!Number.isInteger(ch) || ch < 0 || ch > 7) {
        diagnostics.push(`Line ${lineNo}: invalid analogRead channel '${m[1].trim()}'`);
        return false;
      }
      words.push(ldi(16, 0x40 | (ch & 0x07)));
      words.push(...sts(ADMUX, 16));
      words.push(ldi(16, 0xc7));
      words.push(...sts(ADCSRA, 16));
      const pollStart = words.length;
      words.push(...lds(16, ADCSRA));
      words.push(andi(16, 0x40));
      words.push(brne(-(words.length - pollStart + 1)));
      words.push(...lds(18, ADCL));
      words.push(...lds(19, ADCH));
      if (destReg !== 18) words.push(mov(destReg, 18));
      return true;
    }

    // digitalRead(pin)
    m = /^digitalRead\s*\(\s*([^)]+)\s*\)$/.exec(expr);
    if (m) {
      const pin = resolvePin(m[1], defines);
      if (!pin) {
        diagnostics.push(`Line ${lineNo}: invalid digitalRead pin '${m[1].trim()}'`);
        return false;
      }
      words.push(ioIn(destReg, pin.pinReg));
      words.push(andi(destReg, 1 << pin.bit));
      words.push(breq(1));
      words.push(ldi(destReg, 1));
      return true;
    }

    // Serial.available() -> 1 if UCSR0A.RXC0 (bit 7) is set, else 0
    if (/^Serial\.available\s*\(\s*\)$/.test(expr)) {
      words.push(...lds(destReg, UCSR0A));
      words.push(andi(destReg, 0x80));
      words.push(breq(1));
      words.push(ldi(destReg, 1));
      return true;
    }

    // Serial.read() -> pop next byte from USART0 RX queue via UDR0
    if (/^Serial\.read\s*\(\s*\)$/.test(expr)) {
      words.push(...lds(destReg, UDR0));
      return true;
    }

    // millis() -> read live Timer0 counter TCNT0 (8-bit rolling tick)
    if (/^millis\s*\(\s*\)$/.test(expr)) {
      words.push(ioIn(destReg, TCNT0));
      return true;
    }

    // SPI.transfer(val)
    m = /^SPI\.transfer\s*\(\s*([^)]+)\s*\)$/.exec(expr);
    if (m) {
      if (!emitExpr(m[1], 16, lineNo)) return false;
      words.push(ioOut(SPDR, 16));
      const poll = words.length;
      words.push(ioIn(16, SPSR));
      words.push(andi(16, 0x80));
      words.push(breq(-(words.length - poll + 1)));
      words.push(ioIn(destReg, SPDR));
      return true;
    }

    // Array indexing: arr[idx]
    m = /^([A-Za-z_]\w*)\s*\[\s*([^\]]+)\s*\]$/.exec(expr);
    if (m && vars.has(m[1])) {
      const sym = vars.get(m[1]);
      const idxLit = parseIntLit(m[2], defines);
      if (idxLit !== null) {
        words.push(...lds(destReg, sym.addr + idxLit));
        return true;
      }
      // Runtime index via Z pointer (r30:r31)
      if (!emitExpr(m[2], 20, lineNo)) return false;
      words.push(ldi(30, sym.addr & 0xff));
      words.push(ldi(31, (sym.addr >> 8) & 0xff));
      words.push(add(30, 20));
      words.push(ldi(21, 0));
      words.push(adc(31, 21));
      words.push(ldZ(destReg));
      return true;
    }

    // Binary arithmetic: a + b, a - b, a & b, a | b, a ^ b
    m = /^(.+?)\s*([+\-&|^])\s*(.+)$/.exec(expr);
    if (m) {
      if (!emitExpr(m[1], 22, lineNo)) return false;
      words.push(push(22));
      if (!emitExpr(m[3], 23, lineNo)) return false;
      words.push(pop(22));
      if (m[2] === '+') words.push(add(22, 23));
      else if (m[2] === '-') words.push(sub(22, 23));
      else if (m[2] === '&') words.push(andOp(22, 23));
      else if (m[2] === '|') words.push(orOp(22, 23));
      else if (m[2] === '^') words.push(eor(22, 23));
      if (destReg !== 22) words.push(mov(destReg, 22));
      return true;
    }

    // Variable reference
    if (/^[A-Za-z_]\w*$/.test(expr) && vars.has(expr)) {
      words.push(...lds(destReg, vars.get(expr).addr));
      return true;
    }

    diagnostics.push(`Line ${lineNo}: unsupported expression '${expr}'`);
    return false;
  };

  // Emit condition and return index of placeholder conditional jump-if-FALSE (RJMP wrapper)
  const emitJumpIfFalse = (condRaw, lineNo) => {
    const cond = condRaw.trim();
    const cmpM = /^(.+?)\s*(==|!=|<=|>=|<|>)\s*(.+)$/.exec(cond);
    if (cmpM) {
      if (!emitExpr(cmpM[1], 24, lineNo)) return -1;
      words.push(push(24));
      if (!emitExpr(cmpM[3], 25, lineNo)) return -1;
      words.push(pop(24));
      const op = cmpM[2];
      // Skip the RJMP-to-false when condition is TRUE
      if (op === '==') { words.push(cp(24, 25)); words.push(breq(1)); }
      else if (op === '!=') { words.push(cp(24, 25)); words.push(brne(1)); }
      else if (op === '<') { words.push(cp(24, 25)); words.push(brlo(1)); }
      else if (op === '>=') { words.push(cp(24, 25)); words.push(brsh(1)); }
      else if (op === '>') { words.push(cp(25, 24)); words.push(brlo(1)); }
      else if (op === '<=') { words.push(cp(25, 24)); words.push(brsh(1)); }
      const jmpIdx = words.length;
      words.push(NOP_WORD); // patched to rjmp(falseTarget)
      return jmpIdx;
    }
    // Truthy check: expr != 0
    if (!emitExpr(cond, 24, lineNo)) return -1;
    words.push(cpi(24, 0));
    words.push(brne(1));
    const jmpIdx = words.length;
    words.push(NOP_WORD);
    return jmpIdx;
  };

  const emitRawStatement = (stmt, lineNo) => {
    if (!stmt) return;
    let m;

    // 1. Variable & Array declarations
    m = /^(?:(?:const|volatile|static)\s+)*(?:int|uint8_t|uint16_t|byte|char)\s+([A-Za-z_]\w*)\s*\[\s*(\d*)\s*\]\s*=\s*\{([^}]*)\}$/.exec(stmt);
    if (m) {
      const elems = m[3].split(',').map((s) => s.trim()).filter(Boolean);
      const len = m[2] ? Math.max(Number(m[2]), elems.length) : elems.length;
      const sym = allocVar(m[1], Math.max(1, len));
      for (let idx = 0; idx < elems.length; idx++) {
        if (!emitExpr(elems[idx], 16, lineNo)) return;
        words.push(...sts(sym.addr + idx, 16));
      }
      statementsCompiled++;
      return;
    }

    m = /^(?:(?:const|volatile|static)\s+)*(?:int|uint8_t|uint16_t|byte|char|bool|auto)\s+([A-Za-z_]\w*)(?:\s*=\s*(.+))?$/.exec(stmt);
    if (m) {
      const sym = allocVar(m[1], 1);
      if (m[2] !== undefined) {
        if (!emitExpr(m[2], 16, lineNo)) return;
        words.push(...sts(sym.addr, 16));
      } else {
        words.push(ldi(16, 0));
        words.push(...sts(sym.addr, 16));
      }
      statementsCompiled++;
      return;
    }

    // 2. Increment / decrement: x++, ++x, x--, --x
    m = /^(?:([A-Za-z_]\w*)\s*(\+\+|--)|(\+\+|--)\s*([A-Za-z_]\w*))$/.exec(stmt);
    if (m) {
      const vname = m[1] || m[4];
      const op = m[2] || m[3];
      if (!vars.has(vname)) { diagnostics.push(`Line ${lineNo}: undeclared variable '${vname}'`); return; }
      const addr = vars.get(vname).addr;
      words.push(...lds(16, addr));
      words.push(op === '++' ? inc(16) : dec(16));
      words.push(...sts(addr, 16));
      statementsCompiled++;
      return;
    }

    // 3. Array element assignment: arr[idx] = expr
    m = /^([A-Za-z_]\w*)\s*\[\s*([^\]]+)\s*\]\s*=\s*(.+)$/.exec(stmt);
    if (m && vars.has(m[1])) {
      const sym = vars.get(m[1]);
      if (!emitExpr(m[3], 17, lineNo)) return;
      const idxLit = parseIntLit(m[2], defines);
      if (idxLit !== null) {
        words.push(...sts(sym.addr + idxLit, 17));
      } else {
        words.push(push(17));
        if (!emitExpr(m[2], 20, lineNo)) return;
        words.push(pop(17));
        words.push(ldi(30, sym.addr & 0xff));
        words.push(ldi(31, (sym.addr >> 8) & 0xff));
        words.push(add(30, 20));
        words.push(ldi(21, 0));
        words.push(adc(31, 21));
        words.push(stZ(17));
      }
      statementsCompiled++;
      return;
    }

    // 4. Scalar assignment & compound assignment: x = expr, x += expr, x -= expr
    m = /^([A-Za-z_]\w*)\s*(\+=|-=|=)\s*(.+)$/.exec(stmt);
    if (m && vars.has(m[1])) {
      const addr = vars.get(m[1]).addr;
      if (m[2] === '=') {
        if (!emitExpr(m[3], 16, lineNo)) return;
        words.push(...sts(addr, 16));
      } else {
        if (!emitExpr(m[3], 17, lineNo)) return;
        words.push(...lds(16, addr));
        words.push(m[2] === '+=' ? add(16, 17) : sub(16, 17));
        words.push(...sts(addr, 16));
      }
      statementsCompiled++;
      return;
    }

    // 5. GPIO: pinMode / digitalWrite
    m = /^pinMode\s*\(\s*([^,]+)\s*,\s*(OUTPUT|INPUT|INPUT_PULLUP)\s*\)$/.exec(stmt);
    if (m) {
      const pin = resolvePin(m[1], defines);
      if (!pin) { diagnostics.push(`Line ${lineNo}: invalid Arduino Uno pin '${m[1].trim()}'`); return; }
      if (m[2] === 'OUTPUT') {
        words.push(sbi(pin.ddr, pin.bit));
      } else {
        words.push(cbi(pin.ddr, pin.bit));
        if (m[2] === 'INPUT_PULLUP') words.push(sbi(pin.portReg, pin.bit));
      }
      statementsCompiled++;
      return;
    }

    m = /^digitalWrite\s*\(\s*([^,]+)\s*,\s*(.+)\s*\)$/.exec(stmt);
    if (m) {
      const pin = resolvePin(m[1], defines);
      if (!pin) { diagnostics.push(`Line ${lineNo}: invalid Arduino Uno pin '${m[1].trim()}'`); return; }
      const valStr = m[2].trim();
      const lit = parseIntLit(valStr, defines);
      if (lit !== null) {
        words.push(lit ? sbi(pin.portReg, pin.bit) : cbi(pin.portReg, pin.bit));
      } else {
        if (!emitExpr(valStr, 16, lineNo)) return;
        words.push(cpi(16, 0));
        words.push(breq(2));
        words.push(sbi(pin.portReg, pin.bit));
        words.push(rjmp(1));
        words.push(cbi(pin.portReg, pin.bit));
      }
      statementsCompiled++;
      return;
    }

    // 6. Hardware PWM across all 6 ATmega328P pins (3, 5, 6, 9, 10, 11)
    m = /^analogWrite\s*\(\s*([^,]+)\s*,\s*(.+)\s*\)$/.exec(stmt);
    if (m) {
      const pin = resolvePin(m[1], defines);
      const pwmMap = {
        6: { ddr: DDRD, bit: 6, ocr: OCR0A, tccrA: TCCR0A, tccrB: TCCR0B, aVal: 0x83, bVal: 0x01, isIo: true },
        5: { ddr: DDRD, bit: 5, ocr: OCR0B, tccrA: TCCR0A, tccrB: TCCR0B, aVal: 0x23, bVal: 0x01, isIo: true },
        9: { ddr: DDRB, bit: 1, ocr: OCR1AL, ocrH: OCR1AH, tccrA: TCCR1A, tccrB: TCCR1B, aVal: 0x81, bVal: 0x09, isIo: false },
        10: { ddr: DDRB, bit: 2, ocr: OCR1BL, ocrH: OCR1BH, tccrA: TCCR1A, tccrB: TCCR1B, aVal: 0x21, bVal: 0x09, isIo: false },
        11: { ddr: DDRB, bit: 3, ocr: OCR2A, tccrA: TCCR2A, tccrB: TCCR2B, aVal: 0x83, bVal: 0x01, isIo: false },
        3: { ddr: DDRD, bit: 3, ocr: OCR2B, tccrA: TCCR2A, tccrB: TCCR2B, aVal: 0x23, bVal: 0x01, isIo: false },
      };
      if (!pin || !pwmMap[pin.num]) {
        diagnostics.push(`Line ${lineNo}: pin '${m[1].trim()}' is not an ATmega328P hardware PWM pin (3, 5, 6, 9, 10, 11)`);
        return;
      }
      const cfg = pwmMap[pin.num];
      const dutyLit = parseIntLit(m[2].trim(), defines);
      if (dutyLit !== null && (dutyLit < 0 || dutyLit > 255)) {
        diagnostics.push(`Line ${lineNo}: analogWrite duty must be in [0, 255]`);
        return;
      }
      words.push(sbi(cfg.ddr, cfg.bit));
      if (!emitExpr(m[2], 16, lineNo)) return;
      if (cfg.isIo) {
        words.push(ioOut(cfg.ocr, 16));
        words.push(ldi(16, cfg.aVal));
        words.push(ioOut(cfg.tccrA, 16));
        words.push(ldi(16, cfg.bVal));
        words.push(ioOut(cfg.tccrB, 16));
      } else {
        if (cfg.ocrH) {
          words.push(ldi(17, 0));
          words.push(...sts(cfg.ocrH, 17));
        }
        words.push(...sts(cfg.ocr, 16));
        words.push(ldi(16, cfg.aVal));
        words.push(...sts(cfg.tccrA, 16));
        words.push(ldi(16, cfg.bVal));
        words.push(...sts(cfg.tccrB, 16));
      }
      statementsCompiled++;
      return;
    }

    // 7. Serial UART: begin / print / println / write
    if (/^Serial\.begin\s*\(\s*\d+\s*\)$/.test(stmt)) {
      ensureUart();
      statementsCompiled++;
      return;
    }
    m = /^Serial\.(print|println)\s*\(\s*"((?:\\.|[^"\\])*)"\s*\)$/.exec(stmt);
    if (m) {
      emitUartBytes(unescapeStringLiteral(m[2]) + (m[1] === 'println' ? '\n' : ''));
      statementsCompiled++;
      return;
    }
    m = /^Serial\.(print|println)\s*\(\s*(.+)\s*\)$/.exec(stmt);
    if (m) {
      ensureUart();
      if (!emitExpr(m[2], 16, lineNo)) return;
      needsPrintU8Helper = true;
      printU8Calls.push(words.length);
      words.push(NOP_WORD); // patched to rcall(__ep_uart_print_u8)
      if (m[1] === 'println') emitUartBytes('\n');
      statementsCompiled++;
      return;
    }
    m = /^Serial\.write\s*\(\s*(.+)\s*\)$/.exec(stmt);
    if (m) {
      ensureUart();
      if (!emitExpr(m[1], 16, lineNo)) return;
      words.push(...sts(UDR0, 16));
      statementsCompiled++;
      return;
    }

    // 8. SPI & Wire (I2C) helpers
    if (/^SPI\.begin\s*\(\s*\)$/.test(stmt)) {
      // PB2 (SS), PB3 (MOSI), PB5 (SCK) outputs + SPCR = SPE|MSTR (0x50)
      words.push(sbi(DDRB, 2), sbi(DDRB, 3), sbi(DDRB, 5));
      words.push(ldi(16, 0x50), ioOut(SPCR, 16));
      state.spiEnabled = true;
      statementsCompiled++;
      return;
    }
    if (/^SPI\.transfer\s*\(/.test(stmt)) {
      if (emitExpr(stmt, 16, lineNo)) statementsCompiled++;
      return;
    }
    if (/^Wire\.begin\s*\(\s*\)$/.test(stmt)) {
      state.twiEnabled = true;
      statementsCompiled++;
      return;
    }
    m = /^Wire\.beginTransmission\s*\(\s*([^)]+)\s*\)$/.exec(stmt);
    if (m) {
      const addr = parseIntLit(m[1], defines);
      if (addr === null || addr < 0 || addr > 127) {
        diagnostics.push(`Line ${lineNo}: invalid 7-bit I2C address '${m[1].trim()}'`);
        return;
      }
      words.push(ldi(16, 0xa4), ...sts(TWCR, 16)); // START
      words.push(ldi(16, (addr << 1) & 0xfe), ...sts(TWDR, 16));
      words.push(ldi(16, 0x84), ...sts(TWCR, 16)); // SLA+W
      statementsCompiled++;
      return;
    }
    m = /^Wire\.write\s*\(\s*(.+)\s*\)$/.exec(stmt);
    if (m) {
      if (!emitExpr(m[1], 16, lineNo)) return;
      words.push(...sts(TWDR, 16));
      words.push(ldi(16, 0x84), ...sts(TWCR, 16));
      statementsCompiled++;
      return;
    }
    if (/^Wire\.endTransmission\s*\(\s*\)$/.test(stmt)) {
      words.push(ldi(16, 0x94), ...sts(TWCR, 16)); // STOP
      statementsCompiled++;
      return;
    }

    // 9. shiftOut(dataPin, clockPin, MSBFIRST|LSBFIRST, value)
    m = /^shiftOut\s*\(\s*([^,]+)\s*,\s*([^,]+)\s*,\s*(MSBFIRST|LSBFIRST)\s*,\s*(.+)\s*\)$/.exec(stmt);
    if (m) {
      const dPin = resolvePin(m[1], defines);
      const cPin = resolvePin(m[2], defines);
      if (!dPin || !cPin) { diagnostics.push(`Line ${lineNo}: invalid pin in shiftOut`); return; }
      const msb = m[3] === 'MSBFIRST';
      if (!emitExpr(m[4], 26, lineNo)) return;
      for (let b = 0; b < 8; b++) {
        const mask = msb ? (1 << (7 - b)) : (1 << b);
        words.push(mov(16, 26), andi(16, mask), breq(2), sbi(dPin.portReg, dPin.bit), rjmp(1), cbi(dPin.portReg, dPin.bit));
        words.push(sbi(cPin.portReg, cPin.bit), cbi(cPin.portReg, cPin.bit));
      }
      statementsCompiled++;
      return;
    }

    // 10. Interrupt controls & attachInterrupt
    if (/^(?:sei|interrupts)\s*\(\s*\)$/.test(stmt)) { words.push(SEI_WORD); statementsCompiled++; return; }
    if (/^(?:cli|noInterrupts)\s*\(\s*\)$/.test(stmt)) { words.push(CLI_WORD); statementsCompiled++; return; }
    m = /^attachInterrupt\s*\(\s*digitalPinToInterrupt\s*\(\s*(\d+)\s*\)\s*,\s*([A-Za-z_]\w*)\s*,\s*(LOW|CHANGE|FALLING|RISING)\s*\)$/.exec(stmt);
    if (m) {
      const pinNum = Number(m[1]);
      const fnName = m[2];
      const modeVal = { LOW: 0, CHANGE: 1, FALLING: 2, RISING: 3 }[m[3]];
      if (pinNum !== 2 && pinNum !== 3) {
        diagnostics.push(`Line ${lineNo}: ATmega328P external interrupts require pin 2 (INT0) or pin 3 (INT1)`);
        return;
      }
      if (!functions.has(fnName)) {
        diagnostics.push(`Line ${lineNo}: ISR callback '${fnName}' is not defined`);
        return;
      }
      const isInt0 = pinNum === 2;
      isrAttachMap.set(isInt0 ? 'INT0_vect' : 'INT1_vect', fnName);
      words.push(...lds(16, EICRA));
      words.push(ori(16, isInt0 ? modeVal : (modeVal << 2)));
      words.push(...sts(EICRA, 16));
      words.push(sbi(EIMSK, isInt0 ? 0 : 1));
      words.push(SEI_WORD);
      statementsCompiled++;
      return;
    }

    // 11. Standalone analogRead / delay / return
    if (/^analogRead\s*\(/.test(stmt)) {
      if (emitExpr(stmt, 18, lineNo)) statementsCompiled++;
      return;
    }
    m = /^Serial\.write\s*\(\s*([^)]+)\s*\)$/.exec(stmt);
    if (m) {
      if (!emitExpr(m[1], 16, lineNo)) return;
      words.push(...sts(UDR0, 16));
      statementsCompiled++;
      return;
    }

    m = /^delay(?:Microseconds)?\s*\(\s*(\d+)\s*\)$/.exec(stmt);
    if (m) {
      const nops = Math.min(8, Math.max(1, Number(m[1])));
      for (let k = 0; k < nops; k++) words.push(NOP_WORD);
      statementsCompiled++;
      return;
    }
    if (stmt === 'return') { words.push(RET_WORD); statementsCompiled++; return; }

    // 12. User-defined function call: fn(arg0, ...)
    m = /^([A-Za-z_]\w*)\s*\(([^)]*)\)$/.exec(stmt);
    if (m && functions.has(m[1])) {
      const fn = functions.get(m[1]);
      const args = splitTopLevelCommas(m[2]);
      if (args.length !== fn.params.length) {
        diagnostics.push(`Line ${lineNo}: function '${m[1]}' expects ${fn.params.length} args, got ${args.length}`);
        return;
      }
      for (let k = 0; k < args.length; k++) {
        const pSym = allocVar(`__arg_${m[1]}_${fn.params[k]}`, 1);
        if (!emitExpr(args[k], 16, lineNo)) return;
        words.push(...sts(pSym.addr, 16));
      }
      callFixups.push({ idx: words.length, targetName: m[1] });
      words.push(NOP_WORD);
      statementsCompiled++;
      return;
    }

    diagnostics.push(`Line ${lineNo}: unsupported Arduino statement '${stmt}'`);
  };

  const emitBlock = (stmts) => {
    for (const s of stmts) {
      if (s.kind === 'raw') {
        emitRawStatement(s.text, s.line);
      } else if (s.kind === 'if') {
        const falseJmpIdx = emitJumpIfFalse(s.cond, s.line);
        if (falseJmpIdx < 0) continue;
        emitBlock(s.thenBody);
        if (s.elseBody) {
          const skipElseIdx = words.length;
          words.push(NOP_WORD);
          const elseStart = words.length;
          words[falseJmpIdx] = rjmp(elseStart - (falseJmpIdx + 1));
          emitBlock(s.elseBody);
          words[skipElseIdx] = rjmp(words.length - (skipElseIdx + 1));
        } else {
          words[falseJmpIdx] = rjmp(words.length - (falseJmpIdx + 1));
        }
        statementsCompiled++;
      } else if (s.kind === 'while') {
        const loopStart = words.length;
        const exitJmpIdx = emitJumpIfFalse(s.cond, s.line);
        if (exitJmpIdx < 0) continue;
        emitBlock(s.body);
        words.push(rjmp(loopStart - (words.length + 1)));
        words[exitJmpIdx] = rjmp(words.length - (exitJmpIdx + 1));
        statementsCompiled++;
      } else if (s.kind === 'for') {
        if (s.init) emitRawStatement(s.init, s.line);
        const loopStart = words.length;
        const exitJmpIdx = s.cond ? emitJumpIfFalse(s.cond, s.line) : -1;
        emitBlock(s.body);
        if (s.step) emitRawStatement(s.step, s.line);
        words.push(rjmp(loopStart - (words.length + 1)));
        if (exitJmpIdx >= 0) words[exitJmpIdx] = rjmp(words.length - (exitJmpIdx + 1));
        statementsCompiled++;
      }
    }
  };

  // Reserve ATmega328P vector table (0x0000..0x0033) whenever any ISR or attachInterrupt is present
  const usesVectors = isrs.size > 0 || /\battachInterrupt\s*\(/.test(topSrc);
  const VECTOR_TABLE_WORDS = 0x34;
  if (usesVectors) {
    for (let k = 0; k < VECTOR_TABLE_WORDS; k++) words.push(NOP_WORD);
    words[0] = rjmp(VECTOR_TABLE_WORDS - 1);
  }

  // Emit globals -> setup() -> loop() (either continuous rjmp or single-pass BREAK)
  emitBlock(globals);
  if (/\bmillis\s*\(\s*\)/.test(topSrc)) {
    words.push(ldi(16, 0x03), ioOut(TCCR0B, 16));
  }
  if (functions.has('setup')) emitBlock(functions.get('setup').body);
  const loopEntryPc = words.length;
  if (functions.has('loop')) {
    emitBlock(functions.get('loop').body);
    if (continuousLoop) {
      words.push(rjmp(loopEntryPc - (words.length + 1)));
    } else {
      words.push(BREAK_WORD);
    }
  } else {
    words.push(BREAK_WORD);
  }

  // Emit user helper functions
  const fnAddresses = new Map();
  for (const [name, fn] of functions.entries()) {
    if (name === 'setup' || name === 'loop') continue;
    fnAddresses.set(name, words.length);
    // Bind parameter aliases
    const saved = new Map();
    for (const p of fn.params) {
      if (vars.has(p)) saved.set(p, vars.get(p));
      vars.set(p, allocVar(`__arg_${name}_${p}`, 1));
    }
    emitBlock(fn.body);
    words.push(RET_WORD);
    for (const p of fn.params) {
      if (saved.has(p)) vars.set(p, saved.get(p));
      else vars.delete(p);
    }
  }

  // Emit ISR routines and wire vector table
  const emitIsrWrapper = (vectName, emitInner) => {
    const vecAddr = ISR_VECTORS[vectName];
    const isrStart = words.length;
    words[vecAddr] = rjmp(isrStart - (vecAddr + 1));
    words.push(push(16), push(17), ioIn(17, SREG), push(17));
    emitInner();
    words.push(pop(17), ioOut(SREG, 17), pop(17), pop(16), RETI_WORD);
  };

  for (const [vectName, isr] of isrs.entries()) {
    emitIsrWrapper(vectName, () => emitBlock(isr.body));
  }
  for (const [vectName, fnName] of isrAttachMap.entries()) {
    if (!isrs.has(vectName) && fnAddresses.has(fnName)) {
      emitIsrWrapper(vectName, () => {
        words.push(rcall(fnAddresses.get(fnName) - (words.length + 1)));
      });
    }
  }

  // Emit built-in AVR8 u8->ASCII decimal UART printer subroutine if used
  if (needsPrintU8Helper) {
    const helperAddr = words.length;
    // Input: r16 = unsigned byte (0..255). Preserves r17, r18.
    words.push(push(17), push(18));
    // Hundreds digit (r17)
    words.push(ldi(17, 0));
    const hLoop = words.length;
    words.push(cpi(16, 100), brlo(3), subi(16, 100), inc(17));
    words.push(rjmp(hLoop - (words.length + 1)));
    // Tens digit (r18)
    words.push(ldi(18, 0));
    const tLoop = words.length;
    words.push(cpi(16, 10), brlo(3), subi(16, 10), inc(18));
    words.push(rjmp(tLoop - (words.length + 1)));
    // If hundreds > 0: emit hundreds + tens (7 words to cpi(18, 0))
    words.push(cpi(17, 0), breq(7));
    words.push(subi(17, (-48) & 0xff), ...sts(UDR0, 17));
    words.push(subi(18, (-48) & 0xff), ...sts(UDR0, 18));
    words.push(rjmp(5));
    // Else if tens > 0: emit tens
    words.push(cpi(18, 0), breq(3));
    words.push(subi(18, (-48) & 0xff), ...sts(UDR0, 18));
    // Always emit ones
    words.push(subi(16, (-48) & 0xff), ...sts(UDR0, 16));
    words.push(pop(18), pop(17), RET_WORD);

    for (const cIdx of printU8Calls) {
      words[cIdx] = rcall(helperAddr - (cIdx + 1));
    }
  }

  // Patch user function RCALL fixups
  for (const fx of callFixups) {
    const target = fnAddresses.get(fx.targetName);
    if (target === undefined) {
      diagnostics.push(`Unresolved function '${fx.targetName}'`);
    } else {
      words[fx.idx] = rcall(target - (fx.idx + 1));
    }
  }

  if (diagnostics.length > 0 || statementsCompiled === 0) {
    if (statementsCompiled === 0 && diagnostics.length === 0) {
      diagnostics.push('No executable Arduino statements found in sketch.');
    }
    return {
      ok: false,
      toolchain: 'builtin-avr-v8',
      intelHex: null,
      wordCount: 0,
      statementsCompiled,
      resolvedFiles: resolved.resolvedFiles,
      systemIncludes: resolved.systemIncludes,
      diagnostics,
    };
  }

  return {
    ok: true,
    toolchain: 'builtin-avr-v8',
    intelHex: encodeIntelHex(words),
    wordCount: words.length,
    statementsCompiled,
    continuousLoop,
    loopEntryPc,
    resolvedFiles: resolved.resolvedFiles,
    systemIncludes: resolved.systemIncludes,
    flattenedSource: resolved.flattenedSource,
    diagnostics: [],
  };
}

/**
 * Wave 6B (#178 / audit 3.9) — Multi-File Arduino Compiler with Local `avr-gcc` Bridge Fallback.
 *
 * 1. Always resolves and validates multi-file `#include` graphs fail-closed first.
 * 2. When `preferLocalAvrGcc` is true and a desktop bridge exposing `compileArduinoSketch` is supplied,
 *    compiles the flattened multi-file translation unit through local `avr-gcc` and tags provenance.
 * 3. Falls back cleanly to `builtin-avr-v8` unless `requireLocalAvrGcc: true`.
 */
export async function compileArduinoWithLocalBridge(source, options = {}) {
  const files = options && options.files ? options.files : {};
  const preferLocal = options && options.preferLocalAvrGcc !== false;
  const requireLocal = Boolean(options && options.requireLocalAvrGcc);
  const bridge = options && options.bridge ? options.bridge : null;

  const resolved = resolveArduinoProjectSources(source, files, {
    mainFile: options && options.mainFile ? options.mainFile : 'sketch.ino',
  });
  if (!resolved.ok) {
    return {
      ok: false,
      toolchain: 'preprocessor-refused',
      intelHex: null,
      wordCount: 0,
      statementsCompiled: 0,
      resolvedFiles: resolved.resolvedFiles,
      systemIncludes: resolved.systemIncludes,
      diagnostics: resolved.diagnostics,
    };
  }

  if (preferLocal && bridge && typeof bridge.compileArduinoSketch === 'function') {
    try {
      const localRes = await bridge.compileArduinoSketch(resolved.flattenedSource, { files });
      if (localRes && localRes.available && localRes.ok && typeof localRes.intelHex === 'string' && localRes.intelHex.trim()) {
        return {
          ok: true,
          toolchain: localRes.toolchain || 'local-avr-gcc',
          intelHex: localRes.intelHex,
          wordCount: Number(localRes.wordCount || 0),
          statementsCompiled: Number(localRes.statementsCompiled || 0),
          resolvedFiles: resolved.resolvedFiles,
          systemIncludes: resolved.systemIncludes,
          flattenedSource: resolved.flattenedSource,
          diagnostics: Array.isArray(localRes.diagnostics) ? localRes.diagnostics : [],
        };
      }
      if (requireLocal) {
        return {
          ok: false,
          toolchain: 'local-avr-gcc-unavailable',
          intelHex: null,
          wordCount: 0,
          statementsCompiled: 0,
          resolvedFiles: resolved.resolvedFiles,
          systemIncludes: resolved.systemIncludes,
          diagnostics: [
            (localRes && (localRes.error || (Array.isArray(localRes.diagnostics) && localRes.diagnostics.join('; ')))) ||
              'Local avr-gcc bridge unavailable or refused compilation.',
          ],
        };
      }
    } catch (err) {
      if (requireLocal) {
        return {
          ok: false,
          toolchain: 'local-avr-gcc-error',
          intelHex: null,
          wordCount: 0,
          statementsCompiled: 0,
          resolvedFiles: resolved.resolvedFiles,
          systemIncludes: resolved.systemIncludes,
          diagnostics: [err instanceof Error ? err.message : String(err)],
        };
      }
    }
  } else if (requireLocal) {
    return {
      ok: false,
      toolchain: 'local-avr-gcc-unavailable',
      intelHex: null,
      wordCount: 0,
      statementsCompiled: 0,
      resolvedFiles: resolved.resolvedFiles,
      systemIncludes: resolved.systemIncludes,
      diagnostics: ['Local avr-gcc desktop bridge is not connected.'],
    };
  }

  return compileArduinoSketchToHex(source, {
    continuousLoop: Boolean(options && options.continuousLoop),
    files,
    mainFile: options && options.mainFile ? options.mainFile : 'sketch.ino',
  });
}