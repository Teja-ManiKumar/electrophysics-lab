#!/usr/bin/env node
/**
 * Track 6D — Live `avr-gcc` + `simavr` Differential Oracle for `ep-avr`.
 *
 * Compiles 3 real ATmega328P C firmware programs with `avr-gcc -mmcu=atmega328p -Os`,
 * converts them to Intel HEX via `avr-objcopy -O ihex`, executes the identical
 * `.hex` binary in both `ep-avr` (`avr_oracle_runner`) and live `libsimavr`
 * (`track6d-simavr-ref`), and asserts byte-for-byte architectural agreement on:
 *   - 16-byte SRAM result mailbox (0x0400..0x040F)
 *   - GPIO direction & output registers (DDRB/PORTB/DDRC/PORTC/DDRD/PORTD)
 *   - Timer0 Fast PWM configuration (TCCR0A/TCCR0B/OCR0A/OCR0B) + overflow ISR
 *   - USART0 polled TX byte stream (9600 8N1)
 *   - Fail-closed corrupted Intel HEX checksum negative control
 *
 * Usage:
 *   node scripts/v4-oracles/track6d-avr-oracle.mjs [--runner <path>] [--require-live]
 */

import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path, { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, '..', '..');
const SIMAVR_REF_C = join(here, 'track6d-simavr-ref.c');

export const AVR_FIRMWARE_CASES = [
  {
    id: 'avr-alu-crc8-sram',
    title: 'ATmega328P PROGMEM LPM + Hardware MUL + CRC-8 + 16-bit ALU/SRAM Mailbox',
    maxCycles: 500_000,
    expectUsartUtf8: '',
    sourceC: `
#include <avr/io.h>
#include <avr/interrupt.h>
#include <avr/pgmspace.h>
#include <stdint.h>

static const uint8_t PAYLOAD[16] PROGMEM = {
    0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38,
    0x39, 0xA5, 0x5A, 0x10, 0x20, 0x40, 0x80, 0xFF
};

static uint8_t crc8_poly07(void) {
    uint8_t crc = 0x00;
    for (uint8_t i = 0; i < 16; i++) {
        crc ^= pgm_read_byte(&PAYLOAD[i]);
        for (uint8_t b = 0; b < 8; b++) {
            crc = (crc & 0x80) ? (uint8_t)((crc << 1) ^ 0x07) : (uint8_t)(crc << 1);
        }
    }
    return crc;
}

int main(void) {
    volatile uint8_t *mb = (volatile uint8_t *)0x0400;
    for (uint8_t i = 0; i < 16; i++) mb[i] = 0;

    uint8_t crc = crc8_poly07();
    uint16_t mac = 0;
    int16_t smac = 0;
    for (uint8_t i = 0; i < 16; i++) {
        uint8_t v = pgm_read_byte(&PAYLOAD[i]);
        mac += (uint16_t)v * (uint16_t)(i + 3);
        smac += (int16_t)((int8_t)v) * (int16_t)((i & 1) ? -3 : 5);
    }
    uint8_t rot = (uint8_t)((crc >> 4) | (crc << 4)); // exercises SWAP / shifts
    uint8_t inv = (uint8_t)(~crc);
    uint8_t neg = (uint8_t)(-inv);

    mb[0] = 0xA5;
    mb[1] = 0x5A;
    mb[2] = crc;
    mb[3] = (uint8_t)(mac & 0xFF);
    mb[4] = (uint8_t)(mac >> 8);
    mb[5] = (uint8_t)((uint16_t)smac & 0xFF);
    mb[6] = (uint8_t)((uint16_t)smac >> 8);
    mb[7] = rot;
    mb[8] = inv;
    mb[9] = neg;

    uint8_t xsum = 0;
    for (uint8_t i = 0; i < 10; i++) xsum ^= mb[i];
    mb[10] = xsum;
    mb[15] = 0xEE;

    DDRB = 0xFF;
    PORTB = crc;
    DDRD = 0xF0;
    PORTD = (uint8_t)(xsum & 0xF0);

    SMCR = (1 << SE);
    cli();
    __asm__ __volatile__("sleep");
    for (;;) {}
}
`,
  },
  {
    id: 'avr-gpio-timer0-pwm',
    title: 'ATmega328P Hardware PINB Toggle + Timer0 Fast PWM + Overflow ISR Counter',
    maxCycles: 500_000,
    expectUsartUtf8: '',
    sourceC: `
#include <avr/io.h>
#include <avr/interrupt.h>
#include <stdint.h>

static volatile uint8_t ovf_count = 0;
static volatile uint8_t isr_trace = 0x11;

ISR(TIMER0_OVF_vect) {
    ovf_count++;
    isr_trace = (uint8_t)((isr_trace << 1) ^ 0x1D);
    PINB = (1 << PB0); // hardware write-1-to-toggle on PINB
}

int main(void) {
    volatile uint8_t *mb = (volatile uint8_t *)0x0400;
    for (uint8_t i = 0; i < 16; i++) mb[i] = 0;

    DDRB = 0x3F;
    PORTB = 0x15;
    PINB = 0x05; // toggles bits 0 and 2 -> PORTB becomes 0x10

    DDRD = (uint8_t)((1 << PD6) | (1 << PD5));
    OCR0A = 191; // ~75% Fast PWM on OC0A (PD6)
    OCR0B = 63;  // ~25% Fast PWM on OC0B (PD5)
    TCNT0 = 0;
    TCCR0A = (uint8_t)((1 << COM0A1) | (1 << COM0B1) | (1 << WGM01) | (1 << WGM00));
    TIMSK0 = (1 << TOIE0);
    sei();
    TCCR0B = (1 << CS01); // prescaler /8 -> 2048 cycles per overflow

    while (ovf_count < 8) {
        __asm__ __volatile__("nop");
    }
    cli();

    mb[0] = 0xB1;
    mb[1] = ovf_count;
    mb[2] = isr_trace;
    mb[3] = PORTB;
    mb[4] = OCR0A;
    mb[5] = OCR0B;
    mb[6] = TCCR0A;
    mb[7] = TCCR0B;
    mb[15] = 0x77;

    SMCR = (1 << SE);
    __asm__ __volatile__("sleep");
    for (;;) {}
}
`,
  },
  {
    id: 'avr-timer2-ctc-isr',
    title: 'ATmega328P Timer2 CTC Mode + COMPA ISR Counter + Live OCR2A Reload',
    maxCycles: 500_000,
    expectUsartUtf8: '',
    sourceC: `
#include <avr/io.h>
#include <avr/interrupt.h>
#include <stdint.h>

static volatile uint8_t ctc_count = 0;
static volatile uint8_t ctc_trace = 0x29;

ISR(TIMER2_COMPA_vect) {
    ctc_count++;
    ctc_trace = (uint8_t)(((ctc_trace << 1) | (ctc_trace >> 7)) ^ (uint8_t)(0x35 + ctc_count));
    PINB = (1 << PB1);
    if (ctc_count == 5) {
        OCR2A = 149; // live period change mid-run
    }
}

int main(void) {
    volatile uint8_t *mb = (volatile uint8_t *)0x0400;
    for (uint8_t i = 0; i < 16; i++) mb[i] = 0;

    DDRB = (uint8_t)((1 << PB1) | (1 << PB3));
    PORTB = 0x00;

    TCCR2A = (uint8_t)((1 << COM2A0) | (1 << WGM21)); // CTC mode, toggle OC2A on match
    OCR2A = 99;
    TCNT2 = 0;
    TIFR2 = (1 << OCF2A);
    TIMSK2 = (1 << OCIE2A);
    sei();
    TCCR2B = (1 << CS21); // prescaler /8

    while (ctc_count < 10) {
        __asm__ __volatile__("nop");
    }
    cli();
    TCCR2B = 0; // stop Timer2 before snapshot

    mb[0] = 0xC2;
    mb[1] = ctc_count;
    mb[2] = ctc_trace;
    mb[3] = PORTB;
    mb[4] = OCR2A;
    mb[5] = TCCR2A;
    mb[6] = TIMSK2;
    mb[15] = 0x99;

    SMCR = (1 << SE);
    __asm__ __volatile__("sleep");
    for (;;) {}
}
`,
  },  {
    id: 'avr-timer1-ctc-sbc',
    title: 'ATmega328P 16-bit Timer1 CTC COMPA/COMPB/TOIE1 + 32-bit SBC/CPC Borrow Chain',
    maxCycles: 500_000,
    expectUsartUtf8: '',
    sourceC: `
#include <avr/io.h>
#include <avr/interrupt.h>
#include <stdint.h>

static volatile uint8_t t1_compa = 0;
static volatile uint8_t t1_compb = 0;
static volatile uint8_t t1_ovf = 0;
static volatile uint32_t acc = 0x00010000UL;

ISR(TIMER1_COMPA_vect) {
    t1_compa++;
    acc -= 0x0000FFFFUL; // exercises SBC across b=0xFF with incoming borrow C=1
    PINB = (1 << PB0);
}

ISR(TIMER1_COMPB_vect) {
    t1_compb++;
    PINB = (1 << PB2);
}

ISR(TIMER1_OVF_vect) {
    t1_ovf++; // must stay 0 in CTC mode when OCR1A < 0xFFFF
}

int main(void) {
    volatile uint8_t *mb = (volatile uint8_t *)0x0400;
    for (uint8_t i = 0; i < 16; i++) mb[i] = 0;

    volatile uint32_t a1 = 0x00010000UL;
    volatile uint32_t b1 = 0x0000FFFFUL;
    volatile uint32_t d1 = a1 - b1; // 0x00000001 (borrow propagation through 0xFF)

    volatile uint32_t a2 = 0x00000000UL;
    volatile uint32_t b2 = 0x0000FFFFUL;
    volatile uint32_t d2 = a2 - b2; // 0xFFFF0001 (multi-byte borrow wrap)

    volatile uint32_t c_lo = 0x0000FFFFUL;
    volatile uint32_t c_hi = 0x00010000UL;
    uint8_t cmp_flags = 0;
    if (c_lo < c_hi) cmp_flags |= 0x01;
    if (c_hi > c_lo) cmp_flags |= 0x02;
    if (d1 == 1UL) cmp_flags |= 0x04;
    if (d2 == 0xFFFF0001UL) cmp_flags |= 0x08;

    DDRB = (uint8_t)((1 << PB0) | (1 << PB2));
    PORTB = 0x00;

    TCCR1A = 0x00;
    TCCR1B = 0x00;
    TCNT1 = 0;
    OCR1A = 499;
    OCR1B = 249;
    // Phase 1: CTC (TOP=OCR1A, prescaler /8). TOIE1 is masked during CTC because
    // libsimavr 1.6 erroneously raises TOV1 on CTC TOP wrap instead of MAX (0xFFFF).
    TIFR1 = (uint8_t)((1 << OCF1A) | (1 << OCF1B) | (1 << TOV1));
    TIMSK1 = (uint8_t)((1 << OCIE1A) | (1 << OCIE1B));
    sei();
    TCCR1B = (uint8_t)((1 << WGM12) | (1 << CS11));

    while (t1_compa < 6) {
        __asm__ __volatile__("nop");
    }
    cli();
    TCCR1B = 0;

    // Phase 2: Normal-mode MAX overflow (0xFF80 -> 0xFFFF -> 0x0000) exercises TIMER1_OVF_vect.
    // Start Normal mode (/1) before preloading TCNT1 so libsimavr 1.6 schedules TOV1 from TCNT1
    // rather than resetting to a full 65536-tick period on TCCR1B clock start.
    TCNT1 = 0;
    TCCR1B = (uint8_t)(1 << CS10);
    TCNT1 = 0xFF80;
    TIFR1 = (uint8_t)((1 << OCF1A) | (1 << OCF1B) | (1 << TOV1));
    TIMSK1 = (uint8_t)(1 << TOIE1);
    sei();

    while (t1_ovf < 1) {
        __asm__ __volatile__("nop");
    }
    cli();
    TCCR1B = 0;

    uint32_t final_acc = acc;
    mb[0] = 0xD1;
    mb[1] = t1_compa;
    mb[2] = t1_compb;
    mb[3] = t1_ovf;
    mb[4] = cmp_flags;
    mb[5] = (uint8_t)(d1 & 0xFF);
    mb[6] = (uint8_t)((d1 >> 16) & 0xFF);
    mb[7] = (uint8_t)(d2 & 0xFF);
    mb[8] = (uint8_t)((d2 >> 16) & 0xFF);
    mb[9] = (uint8_t)(final_acc & 0xFF);
    mb[10] = (uint8_t)((final_acc >> 8) & 0xFF);
    mb[11] = (uint8_t)((final_acc >> 16) & 0xFF);
    mb[12] = (uint8_t)((final_acc >> 24) & 0xFF);
    mb[13] = PORTB;
    mb[15] = 0xAA;

    SMCR = (1 << SE);
    __asm__ __volatile__("sleep");
    for (;;) {}
}
`,
  },  {
    id: 'avr-timer0-ctc-lpm',
    title: 'ATmega328P Timer0 CTC COMPA/COMPB + PROGMEM LPM & 16-bit ADIW/SBIW',
    maxCycles: 400_000,
    expectUsartUtf8: '',
    sourceC: `
#include <avr/io.h>
#include <avr/interrupt.h>
#include <avr/pgmspace.h>
#include <stdint.h>

static const uint8_t lut[16] PROGMEM = {
    0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88,
    0x99, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xF1, 0x0D
};

static volatile uint8_t t0_compa = 0;
static volatile uint8_t t0_compb = 0;

ISR(TIMER0_COMPA_vect) {
    t0_compa++;
    PINB = (1 << PB0);
}

ISR(TIMER0_COMPB_vect) {
    t0_compb++;
    PINB = (1 << PB1);
}

int main(void) {
    volatile uint8_t *mb = (volatile uint8_t *)0x0400;
    for (uint8_t i = 0; i < 16; i++) mb[i] = 0;

    uint16_t sum = 0;
    uint8_t xacc = 0;
    for (uint8_t i = 0; i < 16; i++) {
        uint8_t v = pgm_read_byte(&lut[i]);
        sum += (uint16_t)v * (uint16_t)(i + 1);
        xacc ^= v;
    }

    DDRB = (uint8_t)((1 << PB0) | (1 << PB1));
    PORTB = 0x00;

    TCCR0A = (uint8_t)(1 << WGM01); // CTC (TOP = OCR0A)
    TCCR0B = 0x00;
    TCNT0 = 0;
    OCR0A = 99;
    OCR0B = 49;
    TIFR0 = (uint8_t)((1 << OCF0A) | (1 << OCF0B) | (1 << TOV0));
    TIMSK0 = (uint8_t)((1 << OCIE0A) | (1 << OCIE0B));
    sei();
    TCCR0B = (uint8_t)(1 << CS01); // prescaler /8

    while (t0_compa < 10) {
        __asm__ __volatile__("nop");
    }
    cli();
    TCCR0B = 0;

    mb[0] = 0xE0;
    mb[1] = t0_compa;
    mb[2] = t0_compb;
    mb[3] = (uint8_t)(sum & 0xFF);
    mb[4] = (uint8_t)((sum >> 8) & 0xFF);
    mb[5] = xacc;
    mb[6] = PORTB;
    mb[15] = 0x55;

    SMCR = (1 << SE);
    __asm__ __volatile__("sleep");
    for (;;) {}
}
`,
  },  {
    id: 'avr-usart0-tx-frame',
    title: 'ATmega328P 9600-8N1 Polled USART0 TX Frame & Checksum Mailbox',
    maxCycles: 1_500_000,
    expectUsartUtf8: 'EP-AVR:OK\n',
    sourceC: `
#include <avr/io.h>
#include <avr/interrupt.h>
#include <stdint.h>

static void usart0_send_byte(uint8_t b) {
    while (!(UCSR0A & (1 << UDRE0))) {}
    UCSR0A = (1 << TXC0);
    UDR0 = b;
    while (!(UCSR0A & (1 << TXC0))) {}
}

int main(void) {
    volatile uint8_t *mb = (volatile uint8_t *)0x0400;
    for (uint8_t i = 0; i < 16; i++) mb[i] = 0;

    // 16 MHz / (16 * (103 + 1)) = 9615 baud (0.16% error)
    UBRR0H = 0;
    UBRR0L = 103;
    UCSR0B = (1 << TXEN0);
    UCSR0C = (uint8_t)((1 << UCSZ01) | (1 << UCSZ00));

    static const char MSG[] = "EP-AVR:OK\\n";
    uint8_t xsum = 0;
    uint8_t count = 0;
    for (uint8_t i = 0; MSG[i] != '\\0'; i++) {
        uint8_t c = (uint8_t)MSG[i];
        usart0_send_byte(c);
        xsum ^= c;
        count++;
    }

    DDRB = 0x03;
    PORTB = 0x01;
    mb[0] = 0xC3;
    mb[1] = count;
    mb[2] = xsum;
    mb[3] = UBRR0L;
    mb[15] = 0x99;

    SMCR = (1 << SE);
    cli();
    __asm__ __volatile__("sleep");
    for (;;) {}
}
`,
  },
  {
    id: 'avr-extint-pcint-spi',
    title: 'ATmega328P INT0/INT1 + PCINT0/1 + SPI Master Polled/ISR + MULS/ASR/ROR/NEG/BST/ICALL',
    maxCycles: 400_000,
    expectUsartUtf8: '',
    sourceC: `
#include <stdint.h>
#include <avr/io.h>
#include <avr/interrupt.h>

static volatile uint8_t int0_cnt = 0;
static volatile uint8_t int1_cnt = 0;
static volatile uint8_t pcint0_cnt = 0;
static volatile uint8_t pcint1_cnt = 0;
static volatile uint8_t spi_stc_cnt = 0;

ISR(INT0_vect) { int0_cnt++; }
ISR(INT1_vect) { int1_cnt++; }
ISR(PCINT0_vect) { pcint0_cnt++; }
ISR(PCINT1_vect) { pcint1_cnt++; }
ISR(SPI_STC_vect) { spi_stc_cnt++; }

static inline void wait_nops(void) {
    __asm__ __volatile__("nop\\n\\tnop\\n\\tnop\\n\\tnop\\n\\t");
}

static uint8_t icall_fn_a(uint8_t x) { return (uint8_t)(x ^ 0x5Au); }
static uint8_t icall_fn_b(uint8_t x) { return (uint8_t)(x + 0x13u); }

int main(void) {
    volatile uint8_t *mb = (volatile uint8_t *)0x0400;
    for (uint8_t i = 0; i < 16; i++) mb[i] = 0;

    // 1. Configure GPIO outputs for software-driven INT0 (PD2), INT1 (PD3),
    //    PCINT0 (PB0; PB1 unmasked), PCINT1 (PC0), and SPI Master (PB2=SS high, PB3=MOSI, PB5=SCK).
    DDRB = (uint8_t)((1 << PB0) | (1 << PB1) | (1 << PB2) | (1 << PB3) | (1 << PB5));
    PORTB = (uint8_t)(1 << PB2);
    DDRC = (uint8_t)(1 << PC0);
    PORTC = 0;
    DDRD = (uint8_t)((1 << PD2) | (1 << PD3));
    PORTD = 0;
    wait_nops();

    // INT0 = rising edge (ISC0=11), INT1 = falling edge (ISC1=10)
    EICRA = (uint8_t)((1 << ISC01) | (1 << ISC00) | (1 << ISC11));
    EIFR = (uint8_t)((1 << INTF0) | (1 << INTF1));
    EIMSK = (uint8_t)((1 << INT0) | (1 << INT1));

    // PCINT0 on PB0 only; PCINT1 on PC0 only
    PCMSK0 = (uint8_t)(1 << PCINT0);
    PCMSK1 = (uint8_t)(1 << PCINT8);
    PCIFR = (uint8_t)((1 << PCIF0) | (1 << PCIF1));
    PCICR = (uint8_t)((1 << PCIE0) | (1 << PCIE1));
    sei();

    // Drive INT0 rising (fires), falling (ignored), then PIND toggle 0->1 (fires #2)
    PORTD |= (uint8_t)(1 << PD2);
    wait_nops();
    PORTD &= (uint8_t)~(1 << PD2);
    wait_nops();
    PIND = (uint8_t)(1 << PD2);
    wait_nops();

    // Drive INT1 rising (ignored), falling (fires #1)
    PORTD |= (uint8_t)(1 << PD3);
    wait_nops();
    PORTD &= (uint8_t)~(1 << PD3);
    wait_nops();

    // Drive PCINT0 on PB0 (2 edges -> 2 fires) and unmasked PB1 (2 edges -> 0 fires)
    PORTB |= (uint8_t)(1 << PB0);
    wait_nops();
    PORTB &= (uint8_t)~(1 << PB0);
    wait_nops();
    PORTB |= (uint8_t)(1 << PB1);
    wait_nops();
    PORTB &= (uint8_t)~(1 << PB1);
    wait_nops();

    // Drive PCINT1 on PC0 (3 edges -> 3 fires)
    PORTC |= (uint8_t)(1 << PC0);
    wait_nops();
    PORTC &= (uint8_t)~(1 << PC0);
    wait_nops();
    PORTC |= (uint8_t)(1 << PC0);
    wait_nops();

    EIMSK = 0;
    PCICR = 0;

    // 2. SPI Master Phase A: Polled transfer (fosc/16) + SPSR->SPDR SPIF clear
    SPSR = 0;
    SPCR = (uint8_t)((1 << SPE) | (1 << MSTR) | (1 << SPR0));
    SPDR = 0x5A;
    while (!(SPSR & (1 << SPIF))) {
        __asm__ __volatile__("nop");
    }
    uint8_t spif_before = (uint8_t)((SPSR & (1 << SPIF)) ? 1 : 0);
    volatile uint8_t spi_sink = SPDR;
    (void)spi_sink;
    uint8_t spif_after = (uint8_t)((SPSR & (1 << SPIF)) ? 1 : 0);

    // 3. SPI Master Phase B: Interrupt-driven (SPIE=1, SPI2X=1 -> fosc/2)
    SPSR = (uint8_t)(1 << SPI2X);
    SPCR = (uint8_t)((1 << SPIE) | (1 << SPE) | (1 << MSTR));
    static const uint8_t TX_BYTES[3] = { 0xA1, 0xB2, 0xC3 };
    for (uint8_t k = 0; k < 3; k++) {
        SPDR = TX_BYTES[k];
        while (spi_stc_cnt < (uint8_t)(k + 1)) {
            __asm__ __volatile__("nop");
        }
    }
    uint8_t spi2x_flag = (uint8_t)((SPSR & (1 << SPI2X)) ? 1 : 0);
    SPCR = 0;

    // 4. Extended ISA audit: MULS, ASR, ROR, SWAP, BST/BLD, NEG, and indirect ICALL
    cli();
    uint8_t muls_lo = 0, muls_hi = 0, muls_sreg = 0;
    uint8_t ma = (uint8_t)(-7), mb_op = 11;
    __asm__ __volatile__(
        "muls %3, %4\\n\\t"
        "in %2, __SREG__\\n\\t"
        "mov %0, r0\\n\\t"
        "mov %1, r1\\n\\t"
        "clr __zero_reg__\\n\\t"
        : "=&r"(muls_lo), "=&r"(muls_hi), "=&r"(muls_sreg)
        : "d"(ma), "d"(mb_op)
        : "r0"
    );

    uint8_t isa_val = 0xE9, isa_sreg = 0;
    __asm__ __volatile__(
        "asr %0\\n\\t"
        "ror %0\\n\\t"
        "swap %0\\n\\t"
        "bst %0, 7\\n\\t"
        "bld %0, 4\\n\\t"
        "neg %0\\n\\t"
        "in %1, __SREG__\\n\\t"
        : "+r"(isa_val), "=r"(isa_sreg)
    );

    typedef uint8_t (*op_fn)(uint8_t);
    volatile op_fn fn_a = icall_fn_a;
    volatile op_fn fn_b = icall_fn_b;
    uint8_t icall_res = fn_b(fn_a(0x3C));

    mb[0] = 0xE7;
    mb[1] = int0_cnt;
    mb[2] = int1_cnt;
    mb[3] = pcint0_cnt;
    mb[4] = pcint1_cnt;
    mb[5] = spif_before;
    mb[6] = spif_after;
    mb[7] = spi_stc_cnt;
    mb[8] = spi2x_flag;
    mb[9] = muls_lo;
    mb[10] = muls_hi;
    mb[11] = (uint8_t)(muls_sreg & 0x03);
    mb[12] = isa_val;
    mb[13] = (uint8_t)(isa_sreg & 0x7F);
    mb[14] = icall_res;
    mb[15] = 0x55;

    SMCR = (1 << SE);
    cli();
    __asm__ __volatile__("sleep");
    for (;;) {}
}
`,
  },
  {
    id: 'avr-eeprom-timer1-temp',
    title: 'ATmega328P Internal 1KB EEPROM (<avr/eeprom.h> + 10-bit EEARH + EEMPE Gate) & Timer1 16-bit TEMP/ICR1 CTC',
    maxCycles: 600_000,
    expectUsartUtf8: '',
    sourceC: `
#include <stdint.h>
#include <avr/io.h>
#include <avr/interrupt.h>
#include <avr/eeprom.h>

static volatile uint8_t t1_icr_compa = 0;

ISR(TIMER1_COMPA_vect) {
    t1_icr_compa++;
}

int main(void) {
    volatile uint8_t *mb = (volatile uint8_t *)0x0400;
    for (uint8_t i = 0; i < 16; i++) mb[i] = 0;

    // 1. Unprogrammed EEPROM byte at 0x0010 must read 0xFF
    uint8_t unprog = eeprom_read_byte((const uint8_t *)0x0010);

    // 2. Hardware EEMPE gate: attempting EEPE without EEMPE must NOT modify EEPROM
    eeprom_busy_wait();
    EEAR = 0x0010;
    EEDR = 0x5A;
    EECR = (uint8_t)(1 << EEPE);
    uint8_t after_ungated = eeprom_read_byte((const uint8_t *)0x0010);

    // 3. Standard <avr/eeprom.h> byte & 16-bit word round-trips
    eeprom_write_byte((uint8_t *)0x0010, 0xA5);
    uint8_t rd_byte = eeprom_read_byte((const uint8_t *)0x0010);

    eeprom_write_word((uint16_t *)0x0020, 0xBEEFu);
    uint16_t rd_word = eeprom_read_word((const uint16_t *)0x0020);

    // 4. eeprom_update_byte overwrite + 10-bit EEARH high-bank addressing (0x03A5 vs 0x00A5).
    // Note: libsimavr 1.6 avr_eeprom.c ignores EEPM[1:0] (always performs erase+write from EEDR);
    // ep-avr's EEPM=01 (erase-only) and EEPM=10 (write-only) datasheet modes are locked in Rust unit tests.
    eeprom_update_byte((uint8_t *)0x0010, 0x3C);
    eeprom_update_byte((uint8_t *)0x0010, 0x3C); // no-op update
    uint8_t after_update = eeprom_read_byte((const uint8_t *)0x0010);

    eeprom_write_byte((uint8_t *)0x03A5, 0x7E);
    uint8_t rd_hi = eeprom_read_byte((const uint8_t *)0x03A5);
    uint8_t rd_alias = eeprom_read_byte((const uint8_t *)0x00A5);

    // 6. Timer1 16-bit TEMP atomic write/read + CTC mode 12 (TOP = ICR1, OCR1A < ICR1)
    TCCR1A = 0;
    TCCR1B = 0;
    TCNT1 = 0x0000;
    ICR1 = 0x0120;
    OCR1A = 0x0090;
    uint16_t icr_rb = ICR1;
    TIFR1 = (uint8_t)((1 << OCF1A) | (1 << TOV1));
    TIMSK1 = (uint8_t)(1 << OCIE1A);
    sei();
    TCCR1B = (uint8_t)((1 << WGM13) | (1 << WGM12) | (1 << CS11)); // Mode 12, /8

    while (t1_icr_compa < 4) {
        __asm__ __volatile__("nop");
    }
    TCCR1B = 0;
    cli();

    DDRB = 0x0F;
    PORTB = (uint8_t)(t1_icr_compa & 0x0F);

    mb[0] = 0xEE;
    mb[1] = unprog;
    mb[2] = after_ungated;
    mb[3] = rd_byte;
    mb[4] = (uint8_t)(rd_word & 0xFF);
    mb[5] = (uint8_t)(rd_word >> 8);
    mb[6] = after_update;
    mb[7] = rd_hi;
    mb[8] = rd_alias;
    mb[9] = t1_icr_compa;
    mb[10] = (uint8_t)(icr_rb & 0xFF);
    mb[11] = (uint8_t)(icr_rb >> 8);
    mb[15] = 0xAA;

    SMCR = (1 << SE);
    cli();
    __asm__ __volatile__("sleep");
    for (;;) {}
}
`,
  },
  {
    id: 'avr-usart0-rx-isr',
    title: 'ATmega328P USART0 RX + RXCIE0 Interrupt Handler + Checksum & Echo TX',
    maxCycles: 600_000,
    expectUsartUtf8: 'RX:OK\n',
    usartRxSpec: '10000:25000:EP42!',
    sourceC: `
#include <avr/io.h>
#include <avr/interrupt.h>
#include <stdint.h>

static volatile uint8_t rx_buf[8];
static volatile uint8_t rx_cnt = 0;

ISR(USART_RX_vect) {
    uint8_t b = UDR0;
    if (rx_cnt < 8) {
        rx_buf[rx_cnt++] = b;
    }
}

static void uart_putc(uint8_t c) {
    while (!(UCSR0A & (1 << UDRE0))) {}
    UDR0 = c;
}

int main(void) {
    volatile uint8_t *mb = (volatile uint8_t *)0x0400;
    for (uint8_t i = 0; i < 16; i++) mb[i] = 0;

    UBRR0H = 0;
    UBRR0L = 103; // 9600 baud @ 16 MHz
    UCSR0A = 0;
    UCSR0C = (uint8_t)((1 << UCSZ01) | (1 << UCSZ00));
    UCSR0B = (uint8_t)((1 << RXEN0) | (1 << TXEN0) | (1 << RXCIE0));
    sei();

    while (rx_cnt < 5) {
        __asm__ __volatile__("nop");
    }
    cli();

    uint8_t xsum = 0;
    for (uint8_t i = 0; i < 5; i++) {
        mb[2 + i] = rx_buf[i];
        xsum ^= rx_buf[i];
    }
    mb[0] = 0x52;
    mb[1] = rx_cnt;
    mb[7] = xsum;
    mb[15] = 0xD1;

    const char *reply = "RX:OK\\n";
    for (const char *p = reply; *p; p++) uart_putc((uint8_t)*p);
    while (!(UCSR0A & (1 << TXC0))) {}

    DDRB = 0xFF;
    PORTB = xsum;
    SMCR = (1 << SE);
    cli();
    __asm__ __volatile__("sleep");
    for (;;) {}
}
`,
  },
  {
    id: 'avr-sar-adc-isr',
    title: 'ATmega328P 10-Bit SAR ADC + ADIE Interrupt + ADLAR Across 4 Channels',
    maxCycles: 600_000,
    expectUsartUtf8: '',
    adcMvSpec: '1000,2000,3300,5000',
    sourceC: `
#include <avr/io.h>
#include <avr/interrupt.h>
#include <stdint.h>

static volatile uint16_t adc_val = 0;
static volatile uint8_t adc_done = 0;
static volatile uint8_t isr_hits = 0;

ISR(ADC_vect) {
    uint8_t lo = ADCL;
    uint8_t hi = ADCH;
    adc_val = (uint16_t)lo | ((uint16_t)hi << 8);
    isr_hits++;
    adc_done = 1;
}

static uint16_t read_channel_isr(uint8_t mux_bits) {
    ADMUX = (uint8_t)((1 << REFS0) | mux_bits);
    adc_done = 0;
    ADCSRA = (uint8_t)((1 << ADEN) | (1 << ADSC) | (1 << ADIE) | (1 << ADPS2) | (1 << ADPS1) | (1 << ADPS0));
    while (!adc_done) {
        __asm__ __volatile__("nop");
    }
    return adc_val;
}

int main(void) {
    volatile uint8_t *mb = (volatile uint8_t *)0x0400;
    for (uint8_t i = 0; i < 16; i++) mb[i] = 0;

    sei();
    uint16_t c0 = read_channel_isr(0); // 1000 mV -> 204 (0x00CC)
    uint16_t c1 = read_channel_isr(1); // 2000 mV -> 409 (0x0199)
    uint16_t c2 = read_channel_isr(2); // 3300 mV -> 675 (0x02A3)
    uint16_t c3 = read_channel_isr(3); // 5000 mV -> 1023 (0x03FF)
    // Left-adjusted 8-bit conversion on CH2 (ADLAR=1): ADCH = 675 >> 2 = 168 (0xA8)
    uint16_t c2_lar = read_channel_isr((uint8_t)((1 << ADLAR) | 2));

    mb[0] = 0xAD;
    mb[1] = isr_hits;
    mb[2] = (uint8_t)(c0 & 0xFF);
    mb[3] = (uint8_t)(c0 >> 8);
    mb[4] = (uint8_t)(c1 & 0xFF);
    mb[5] = (uint8_t)(c1 >> 8);
    mb[6] = (uint8_t)(c2 & 0xFF);
    mb[7] = (uint8_t)(c2 >> 8);
    mb[8] = (uint8_t)(c3 & 0xFF);
    mb[9] = (uint8_t)(c3 >> 8);
    mb[10] = (uint8_t)(c2_lar & 0xFF);
    mb[11] = (uint8_t)(c2_lar >> 8);
    mb[15] = 0xC4;

    DDRB = 0xFF;
    PORTB = (uint8_t)(c2_lar >> 8);
    SMCR = (1 << SE);
    cli();
    __asm__ __volatile__("sleep");
    for (;;) {}
}
`,
  },
  {
    id: 'avr-wdt-isr-wdr',
    title: 'ATmega328P Watchdog Timer WDCE Sequence + WDR Pet + WDT_vect Interrupt Mode',
    maxCycles: 1_500_000,
    expectUsartUtf8: '',
    sourceC: `
#include <avr/io.h>
#include <avr/interrupt.h>
#include <avr/wdt.h>
#include <stdint.h>

static volatile uint8_t wdt_hits = 0;
static volatile uint8_t wdt_acc = 0x33;

ISR(WDT_vect) {
    wdt_hits++;
    wdt_acc = (uint8_t)((wdt_acc << 1) ^ 0x2B);
    // Re-arm WDIE in Interrupt + System Reset mode so the next timeout fires WDT_vect
    if (wdt_hits < 2) {
        WDTCSR |= (uint8_t)(1 << WDIE);
    }
}

int main(void) {
    volatile uint8_t *mb = (volatile uint8_t *)0x0400;
    for (uint8_t i = 0; i < 16; i++) mb[i] = 0;

    cli();
    wdt_reset();
    MCUSR &= (uint8_t)~(1 << WDRF);
    // 4-cycle WDCE timed sequence: enable WDT Interrupt + System Reset Mode (WDIE=1, WDE=1, WDP=0 -> 16 ms)
    WDTCSR = (uint8_t)((1 << WDCE) | (1 << WDE));
    WDTCSR = (uint8_t)((1 << WDIE) | (1 << WDE));
    sei();

    // Pet the watchdog before 16 ms -> must NOT fire prematurely
    for (uint16_t k = 0; k < 4000; k++) {
        __asm__ __volatile__("nop");
    }
    wdt_reset();
    uint8_t early_hits = wdt_hits;

    // Wait for 2 real 16 ms WDT interrupts
    while (wdt_hits < 2) {
        __asm__ __volatile__("nop");
    }

    // Disable WDT cleanly via 4-cycle WDCE sequence
    cli();
    wdt_reset();
    WDTCSR = (uint8_t)((1 << WDCE) | (1 << WDE));
    WDTCSR = 0;

    mb[0] = 0x57;
    mb[1] = early_hits;
    mb[2] = wdt_hits;
    mb[3] = wdt_acc;
    mb[4] = WDTCSR;
    mb[15] = 0xD7;

    DDRB = 0xFF;
    PORTB = wdt_acc;
    SMCR = (1 << SE);
    cli();
    __asm__ __volatile__("sleep");
    for (;;) {}
}
`,
  },];

export function sha256Hex(buf) {
  return createHash('sha256').update(buf).digest('hex');
}

export function corruptIntelHexChecksum(hexText) {
  const lines = hexText.split(/\r?\n/);
  const idx = lines.findIndex((l) => l.startsWith(':') && l.length >= 11);
  if (idx < 0) throw new Error('No Intel HEX record found to corrupt');
  const line = lines[idx];
  const last = line[line.length - 1];
  const flipped = last === '0' ? '1' : '0';
  lines[idx] = line.slice(0, -1) + flipped;
  return lines.join('\n');
}

/** Compare an `ep-avr` architectural snapshot against a `simavr` reference snapshot. */
export function compareAvrSnapshots(caseId, epSnap, simSnap, expectUsartUtf8 = '') {
  const diffs = [];
  if (!epSnap?.haltedCleanly) {
    diffs.push(`${caseId}: ep-avr did not halt cleanly (reason=${epSnap?.haltReason})`);
  }
  if (!simSnap?.haltedCleanly) {
    diffs.push(`${caseId}: simavr did not halt cleanly (reason=${simSnap?.haltReason})`);
  }
  if (epSnap?.mailboxHex !== simSnap?.mailboxHex) {
    diffs.push(`${caseId}: SRAM mailbox mismatch ep=${epSnap?.mailboxHex} simavr=${simSnap?.mailboxHex}`);
  }
  for (const reg of ['ddrb', 'portb', 'ddrc', 'portc', 'ddrd', 'portd']) {
    if (epSnap?.gpio?.[reg] !== simSnap?.gpio?.[reg]) {
      diffs.push(`${caseId}: GPIO.${reg} mismatch ep=${epSnap?.gpio?.[reg]} simavr=${simSnap?.gpio?.[reg]}`);
    }
  }
  for (const reg of ['tccr0a', 'tccr0b', 'ocr0a', 'ocr0b']) {
    if (epSnap?.timer0?.[reg] !== simSnap?.timer0?.[reg]) {
      diffs.push(`${caseId}: Timer0.${reg} mismatch ep=${epSnap?.timer0?.[reg]} simavr=${simSnap?.timer0?.[reg]}`);
    }
  }
  if (epSnap?.usartTxHex !== simSnap?.usartTxHex) {
    diffs.push(`${caseId}: USART0 TX hex mismatch ep=${epSnap?.usartTxHex} simavr=${simSnap?.usartTxHex}`);
  }
  if (expectUsartUtf8 && epSnap?.usartTxUtf8 !== expectUsartUtf8) {
    diffs.push(`${caseId}: USART0 TX text mismatch got=${JSON.stringify(epSnap?.usartTxUtf8)} expect=${JSON.stringify(expectUsartUtf8)}`);
  }
  return { ok: diffs.length === 0, diffs };
}

function probeCmd(cmd, args) {
  try {
    return execFileSync(cmd, args, {
      encoding: 'utf8',
      timeout: 10_000,
      stdio: ['ignore', 'pipe', 'ignore'],
    }).trim();
  } catch {
    return null;
  }
}

export function detectLiveAvrToolchain() {
  const avrGcc = probeCmd('avr-gcc', ['--version'])?.split(/\r?\n/)[0] ?? null;
  const avrObjcopy = probeCmd('avr-objcopy', ['--version'])?.split(/\r?\n/)[0] ?? null;
  const hostGcc = probeCmd('gcc', ['--version'])?.split(/\r?\n/)[0] ?? null;
  const hasSimavrHeader = existsSync('/usr/include/simavr/sim_avr.h');
  return {
    ready: Boolean(avrGcc && avrObjcopy && hostGcc && hasSimavrHeader),
    avrGcc,
    avrObjcopy,
    hostGcc,
    hasSimavrHeader,
  };
}

function resolveRunnerCmd(explicitRunner) {
  if (explicitRunner) return { bin: explicitRunner, prefixArgs: [] };
  const exe = process.platform === 'win32' ? 'avr_oracle_runner.exe' : 'avr_oracle_runner';
  const candidate = join(repoRoot, 'target', 'debug', 'examples', exe);
  if (existsSync(candidate)) return { bin: candidate, prefixArgs: [] };
  return {
    bin: 'cargo',
    prefixArgs: ['run', '--quiet', '--locked', '-p', 'ep-kernel', '--example', 'avr_oracle_runner', '--'],
  };
}

export function runTrack6dAvrOracle({ runnerPath = null, requireLive = false } = {}) {
  const runner = resolveRunnerCmd(runnerPath);

  // 1. Always verify ep-avr built-in self-test + corrupted HEX rejection locally
  const selfOut = execFileSync(runner.bin, [...runner.prefixArgs, '--self-test'], {
    cwd: repoRoot,
    encoding: 'utf8',
    timeout: 120_000,
  });
  const selfReport = JSON.parse(selfOut);
  if (!selfReport.selfTestPass || !selfReport.corruptedHexRejected) {
    throw new Error(`ep-avr self-test failed: ${selfOut}`);
  }
  console.log(
    `[EP-AVR SELF-TEST PASS=true] portb=0x${selfReport.snapshot.gpio.portb.toString(16)} mailbox=${selfReport.snapshot.mailboxHex.slice(0, 8)} corruptedHexRejected=true`,
  );

  // 2. Check live avr-gcc + libsimavr availability
  const tc = detectLiveAvrToolchain();
  if (!tc.ready) {
    const missing = [
      !tc.avrGcc && 'avr-gcc',
      !tc.avrObjcopy && 'avr-objcopy',
      !tc.hostGcc && 'gcc',
      !tc.hasSimavrHeader && 'libsimavr-dev',
    ]
      .filter(Boolean)
      .join(', ');
    const msg = `TRACK6D-AVR-ORACLE-SKIP: external tool(s) not available: ${missing} (ep-avr built-in Intel HEX self-test & checksum negative control verified locally).`;
    if (requireLive) {
      throw new Error(`FAIL-CLOSED (--require-live): ${msg}`);
    }
    console.log(msg);
    console.error(msg);
    return { skipped: true, passed: false, results: [] };
  }

  const workDir = mkdtempSync(join(process.env.RUNNER_TEMP ?? tmpdir(), 'track6d-avr-'));
  const failures = [];
  const results = [];

  try {
    // 3. Compile independent libsimavr reference binary
    const simavrBin = join(workDir, 'track6d-simavr-ref');
    execFileSync('gcc', ['-O2', '-Wall', '-Wextra', SIMAVR_REF_C, '-o', simavrBin, '-lsimavr'], {
      encoding: 'utf8',
      timeout: 30_000,
    });

    // 4. Compile & differentially execute all 3 ATmega328P C firmwares
    for (const fw of AVR_FIRMWARE_CASES) {
      const cPath = join(workDir, `${fw.id}.c`);
      const elfPath = join(workDir, `${fw.id}.elf`);
      const hexPath = join(workDir, `${fw.id}.hex`);
      writeFileSync(cPath, fw.sourceC, 'utf8');

      execFileSync(
        'avr-gcc',
        ['-mmcu=atmega328p', '-DF_CPU=16000000UL', '-Os', '-Wall', '-Wextra', cPath, '-o', elfPath],
        { encoding: 'utf8', timeout: 30_000 },
      );
      execFileSync('avr-objcopy', ['-O', 'ihex', '-R', '.eeprom', elfPath, hexPath], {
        encoding: 'utf8',
        timeout: 15_000,
      });

      const hexText = readFileSync(hexPath, 'utf8');
      const hexSha = sha256Hex(Buffer.from(hexText, 'utf8')).slice(0, 12);

      const stimArgs = [];
      if (fw.usartRxSpec) stimArgs.push('--usart-rx', fw.usartRxSpec);
      if (fw.adcMvSpec) stimArgs.push('--adc-mv', fw.adcMvSpec);

      const epJson = execFileSync(
        runner.bin,
        [...runner.prefixArgs, '--hex', hexPath, '--max-cycles', String(fw.maxCycles), ...stimArgs],
        { cwd: repoRoot, encoding: 'utf8', timeout: 60_000 },
      );
      const epSnap = JSON.parse(epJson);

      const simJson = execFileSync(simavrBin, [hexPath, String(fw.maxCycles), ...stimArgs], {
        encoding: 'utf8',
        timeout: 60_000,
      });
      const simSnap = JSON.parse(simJson);

      const cmp = compareAvrSnapshots(fw.id, epSnap, simSnap, fw.expectUsartUtf8);
      if (!cmp.ok) {
        failures.push(...cmp.diffs);
      }

      results.push({ id: fw.id, hexSha, ok: cmp.ok, epSnap, simSnap });
      console.log(
        `[AVR-DIFF PASS=${cmp.ok}] ${fw.id.padEnd(22)} hex=${hexSha} | epCyc=${epSnap.cycles} simCyc=${simSnap.cycles} | mb=${epSnap.mailboxHex} | PORTB=0x${epSnap.gpio.portb.toString(16).padStart(2, '0')} OCR0A=${epSnap.timer0.ocr0a} UART=${JSON.stringify(epSnap.usartTxUtf8)}`,
      );
    }

    // 5. Fail-closed corrupted Intel HEX negative control against compiled firmware
    const badHexPath = join(workDir, 'corrupted_negctrl.hex');
    const origHex = readFileSync(join(workDir, `${AVR_FIRMWARE_CASES[0].id}.hex`), 'utf8');
    writeFileSync(badHexPath, corruptIntelHexChecksum(origHex), 'utf8');
    let rejected = false;
    try {
      execFileSync(runner.bin, [...runner.prefixArgs, '--hex', badHexPath], {
        cwd: repoRoot,
        encoding: 'utf8',
        timeout: 15_000,
        stdio: ['ignore', 'pipe', 'pipe'],
      });
    } catch {
      rejected = true;
    }
    if (!rejected) {
      failures.push('corrupted_negctrl: ep-avr failed to reject corrupted Intel HEX checksum');
    }
    console.log(`[AVR-NEGCTRL PASS=${rejected}] corrupted-intel-hex-checksum rejected fail-closed by ep-avr`);
  } finally {
    rmSync(workDir, { recursive: true, force: true });
  }

  if (failures.length > 0) {
    throw new Error(`Track 6D live avr-gcc + simavr differential audit FAILED:\n  - ${failures.join('\n  - ')}`);
  }

  console.log(
    `TRACK6D-AVR-ORACLE-PASS: ${results.length} real avr-gcc ATmega328P firmwares matched live libsimavr byte-for-byte on SRAM, GPIO, Timer0 PWM/ISR, and USART0 TX (${tc.avrGcc}).`,
  );
  return { skipped: false, passed: true, results };
}

function main() {
  const argv = process.argv.slice(2);
  const requireLive = argv.includes('--require-live');
  const rIdx = argv.indexOf('--runner');
  const runnerPath = rIdx >= 0 && rIdx + 1 < argv.length ? argv[rIdx + 1] : null;
  runTrack6dAvrOracle({ runnerPath, requireLive });
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  main();
}