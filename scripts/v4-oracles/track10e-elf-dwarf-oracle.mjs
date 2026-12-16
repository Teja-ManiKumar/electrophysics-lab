#!/usr/bin/env node
/**
 * Track 10E (#186) — Live `avr-gcc -g` + `libsimavr` ELF32/DWARF Differential Oracle.
 *
 * Compiles real ATmega328P C firmware with DWARF debug info (`avr-gcc -g -gdwarf-4 -O1`),
 * executes the raw `.elf` directly inside `ep-avr` (`wave10e_avr_elf_runner`) verifying:
 *   - DWARF `.debug_line` & `.symtab` parsing (`main` breakpoint + C-source line stepping)
 *   - Hardware SRAM watchpoint hit on a named C global (`g_watch_var`)
 *   - Byte-for-byte architectural parity vs live `libsimavr` on SRAM mailbox, GPIO, Timer0 & USART0 TX
 *   - Fail-closed corrupted ELF refusal
 */

import { execFileSync } from 'node:child_process';
import { existsSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path, { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { compareAvrSnapshots, detectLiveAvrToolchain } from './track6d-avr-oracle.mjs';

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, '..', '..');
const SIMAVR_REF_C = join(here, 'track6d-simavr-ref.c');

export const WAVE10E_AVR_C_PROGRAM = `
#include <avr/io.h>
#include <avr/interrupt.h>
#include <stdint.h>

volatile uint8_t g_watch_var = 0;

static void uart_init_9600(void) {
    UBRR0H = 0;
    UBRR0L = 103;
    UCSR0B = (1 << TXEN0);
    UCSR0C = (1 << UCSZ01) | (1 << UCSZ00);
}

static void uart_putc(uint8_t c) {
    while (!(UCSR0A & (1 << UDRE0))) {}
    UDR0 = c;
}

static uint8_t mix_crc(uint8_t acc, uint8_t v) {
    acc ^= v;
    for (uint8_t b = 0; b < 8; b++) {
        acc = (acc & 0x80) ? (uint8_t)((acc << 1) ^ 0x07) : (uint8_t)(acc << 1);
    }
    return acc;
}

int main(void) {
    volatile uint8_t *mb = (volatile uint8_t *)0x0400;
    for (uint8_t i = 0; i < 16; i++) mb[i] = 0;

    uint8_t acc = 0x33;
    acc = mix_crc(acc, 0x10);
    acc = mix_crc(acc, 0x20);
    acc = mix_crc(acc, 0x30);

    // Hardware watchpoint trigger on named C global symbol!
    g_watch_var = acc;

    mb[0] = 0x10;
    mb[1] = 0xE5;
    mb[2] = g_watch_var;
    mb[3] = (uint8_t)(acc ^ 0xFF);
    mb[15] = 0xAA;

    DDRB = 0xFF;
    PORTB = g_watch_var;

    TCCR0A = (1 << WGM01) | (1 << WGM00) | (1 << COM0A1);
    TCCR0B = (1 << CS01);
    OCR0A = 128;

    uart_init_9600();
    uart_putc('E');
    uart_putc('L');
    uart_putc('F');
    uart_putc('!');

    SMCR = (1 << SE);
    cli();
    __asm__ __volatile__("sleep");
    for (;;) {}
}
`;

function resolveRunnerCmd(explicitRunner) {
  if (explicitRunner) return { bin: explicitRunner, prefixArgs: [] };
  const exe = process.platform === 'win32' ? 'wave10e_avr_elf_runner.exe' : 'wave10e_avr_elf_runner';
  const candidate = join(repoRoot, 'target', 'release', 'examples', exe);
  if (existsSync(candidate)) return { bin: candidate, prefixArgs: [] };
  return {
    bin: 'cargo',
    prefixArgs: ['run', '--quiet', '--locked', '--release', '-p', 'ep-kernel', '--example', 'wave10e_avr_elf_runner', '--'],
  };
}

export function verifyElfDebugAssertions(epSnap) {
  const issues = [];
  if (!epSnap?.haltedCleanly) issues.push(`AVR ELF did not halt cleanly: ${epSnap?.haltReason}`);
  if (!epSnap?.dwarfVersion || epSnap.dwarfVersion < 2 || epSnap.dwarfVersion > 5) {
    issues.push(`Expected DWARF v2-v5, got ${epSnap?.dwarfVersion}`);
  }
  if (!epSnap?.mainBreakpointHit) issues.push('main symbol breakpoint did not fire');
  if (!Array.isArray(epSnap?.sourceStepLines) || epSnap.sourceStepLines.length < 2) {
    issues.push(`Expected >=2 C source-stepped lines, got ${JSON.stringify(epSnap?.sourceStepLines)}`);
  }
  if (!epSnap?.watchpointHit || epSnap.watchpointHit.symbol !== 'g_watch_var') {
    issues.push(`Expected watchpoint hit on g_watch_var, got ${JSON.stringify(epSnap?.watchpointHit)}`);
  }
  return { ok: issues.length === 0, issues };
}

export function runTrack10eOracle({ runnerPath = null, requireLive = false } = {}) {
  const runner = resolveRunnerCmd(runnerPath);

  const selfOut = execFileSync(runner.bin, [...runner.prefixArgs, '--self-test'], {
    cwd: repoRoot,
    encoding: 'utf8',
    timeout: 120_000,
  });
  const selfRep = JSON.parse(selfOut);
  if (!selfRep.selfTestPass || !selfRep.corruptedElfRejected) {
    throw new Error(`Wave 10E ELF self-test failed: ${selfOut}`);
  }
  console.log(
    `[EP-AVR ELF+DWARF SELF-TEST PASS=true] dwarf=v${selfRep.snapshot.dwarfVersion} wp=${selfRep.snapshot.watchpointHit?.symbol}->0x${selfRep.snapshot.watchpointHit?.newValue?.toString(16)} corruptedElfRejected=true`,
  );

  const tc = detectLiveAvrToolchain();
  if (!tc.ready) {
    const msg = 'TRACK10E-ELF-ORACLE-SKIP: avr-gcc/libsimavr not installed locally (local ELF+DWARF self-test passed).';
    if (requireLive) throw new Error(`FAIL-CLOSED (--require-live): ${msg}`);
    console.log(msg);
    return { status: 'skipped' };
  }

  const tmp = mkdtempSync(join(tmpdir(), 'track10e-elf-'));
  try {
    const cPath = join(tmp, 'wave10e_fw.c');
    const elfPath = join(tmp, 'wave10e_fw.elf');
    const hexPath = join(tmp, 'wave10e_fw.hex');
    const simavrBin = join(tmp, 'simavr_ref');
    writeFileSync(cPath, WAVE10E_AVR_C_PROGRAM, 'utf8');

    execFileSync(
      'avr-gcc',
      ['-mmcu=atmega328p', '-DF_CPU=16000000UL', '-O1', '-g', '-gdwarf-4', '-o', elfPath, cPath],
      { encoding: 'utf8', timeout: 30_000 },
    );
    execFileSync('avr-objcopy', ['-O', 'ihex', '-R', '.eeprom', elfPath, hexPath], {
      encoding: 'utf8',
      timeout: 30_000,
    });
    execFileSync('gcc', ['-O2', '-Wall', '-Wextra', SIMAVR_REF_C, '-o', simavrBin, '-lsimavr'], {
      encoding: 'utf8',
      timeout: 30_000,
    });

    const epRaw = execFileSync(
      runner.bin,
      [...runner.prefixArgs, '--elf', elfPath, '--watch', 'g_watch_var', '--max-cycles', '1000000'],
      { cwd: repoRoot, encoding: 'utf8', timeout: 60_000 },
    );
    const epSnap = JSON.parse(epRaw);

    const dbgAudit = verifyElfDebugAssertions(epSnap);
    if (!dbgAudit.ok) {
      throw new Error(`Wave 10E ELF/DWARF debugger audit failed: ${dbgAudit.issues.join('; ')}`);
    }

    const simRaw = execFileSync(simavrBin, [hexPath, '1000000'], {
      encoding: 'utf8',
      timeout: 60_000,
    });
    const simSnap = JSON.parse(simRaw);

    const cmp = compareAvrSnapshots('wave10e-avr-elf-dwarf', epSnap, simSnap, 'ELF!');
    if (!cmp.ok) {
      throw new Error(`Wave 10E live avr-gcc/simavr differential mismatch:\n${cmp.diffs.join('\n')}`);
    }

    console.log(
      `[PASS] Live avr-gcc -g (DWARF v${epSnap.dwarfVersion}, ${epSnap.symbolCount} syms, ${epSnap.lineEntryCount} lines) == libsimavr: mailbox=${epSnap.mailboxHex.slice(0, 8)} usart=${JSON.stringify(epSnap.usartTxUtf8)} wp=${epSnap.watchpointHit.symbol}@0x${epSnap.watchpointHit.addr.toString(16)} line=${epSnap.watchpointHit.line}`,
    );
    return { status: 'passed', epSnap, simSnap };
  } finally {
    rmSync(tmp, { recursive: true, force: true });
  }
}

const isMain = process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1];
if (isMain) {
  const args = process.argv.slice(2);
  const idx = args.indexOf('--runner');
  const runnerPath = idx >= 0 ? args[idx + 1] : null;
  runTrack10eOracle({ runnerPath, requireLive: args.includes('--require-live') });
}