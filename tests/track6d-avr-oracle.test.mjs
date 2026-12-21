import test from 'node:test';
import assert from 'node:assert/strict';
import {
  AVR_FIRMWARE_CASES,
  compareAvrSnapshots,
  corruptIntelHexChecksum,
} from '../scripts/v4-oracles/track6d-avr-oracle.mjs';

function sampleSnap(overrides = {}) {
  return {
    haltedCleanly: true,
    haltReason: 'cli_sleep',
    mailboxHex: 'a55a11223344556677889900000000ee',
    gpio: { ddrb: 0xff, portb: 0x44, ddrc: 0, portc: 0, ddrd: 0x60, portd: 0 },
    timer0: { tccr0a: 0xa3, tccr0b: 0x02, ocr0a: 191, ocr0b: 63 },
    usartTxHex: '45502d4156523a4f4b0a',
    usartTxUtf8: 'EP-AVR:OK\n',
    ...overrides,
  };
}

test('Track 6D AVR differential comparator passes identical snapshots and fails closed on 1-byte SRAM, GPIO, or UART divergence', () => {
  const ep = sampleSnap();
  const sim = sampleSnap();
  assert.equal(compareAvrSnapshots('c1', ep, sim, 'EP-AVR:OK\n').ok, true);

  const badSram = compareAvrSnapshots('c2', ep, sampleSnap({ mailboxHex: 'a55a00223344556677889900000000ee' }));
  assert.equal(badSram.ok, false);
  assert.match(badSram.diffs[0], /SRAM mailbox mismatch/);

  const badGpio = compareAvrSnapshots(
    'c3',
    ep,
    sampleSnap({ gpio: { ...ep.gpio, portb: 0x45 } }),
  );
  assert.equal(badGpio.ok, false);
  assert.match(badGpio.diffs[0], /GPIO\.portb mismatch/);

  const badUart = compareAvrSnapshots(
    'c4',
    ep,
    sampleSnap({ usartTxHex: '4550', usartTxUtf8: 'EP' }),
  );
  assert.equal(badUart.ok, false);
  assert.match(badUart.diffs[0], /USART0 TX hex mismatch/);
});

test('Track 6D Intel HEX corruptor flips record checksum nibble and firmware suite includes all 11 benchmarks', () => {
  assert.equal(AVR_FIRMWARE_CASES.length, 11);
  const sampleHex = ':020000000000FE\n:00000001FF\n';
  const corrupted = corruptIntelHexChecksum(sampleHex);
  assert.notEqual(corrupted, sampleHex);
  assert.ok(corrupted.startsWith(':020000000000F'));
});