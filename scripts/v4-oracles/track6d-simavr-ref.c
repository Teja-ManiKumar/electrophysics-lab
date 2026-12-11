/*
 * Track 6D — Independent libsimavr ATmega328P Reference Runner.
 *
 * Loads the exact same Intel HEX image executed by `ep-avr` into libsimavr's
 * ATmega328P core (16 MHz), captures USART0 TX bytes via UART_IRQ_OUTPUT,
 * runs until `cpu_Done` (CLI + SLEEP) or cycle budget, and emits a canonical
 * JSON snapshot matching `avr_oracle_runner.rs`.
 */

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include <simavr/sim_avr.h>
#include <simavr/sim_hex.h>
#include <simavr/avr_uart.h>

#define MAILBOX_ADDR 0x0400
#define MAILBOX_LEN 16

typedef struct {
    uint8_t data[1024];
    size_t len;
} UartCapture;

static void uart_tx_cb(struct avr_irq_t *irq, uint32_t value, void *param) {
    (void)irq;
    UartCapture *cap = (UartCapture *)param;
    if (cap->len < sizeof(cap->data)) {
        cap->data[cap->len++] = (uint8_t)(value & 0xFF);
    }
}

static void print_hex(const uint8_t *buf, size_t len) {
    for (size_t i = 0; i < len; i++) {
        printf("%02x", buf[i]);
    }
}

static void print_json_escaped(const uint8_t *buf, size_t len) {
    putchar('"');
    for (size_t i = 0; i < len; i++) {
        uint8_t c = buf[i];
        if (c == '"') fputs("\\\"", stdout);
        else if (c == '\\') fputs("\\\\", stdout);
        else if (c == '\n') fputs("\\n", stdout);
        else if (c == '\r') fputs("\\r", stdout);
        else if (c == '\t') fputs("\\t", stdout);
        else if (c >= 0x20 && c < 0x7F) putchar((int)c);
        else printf("\\u%04x", (unsigned)c);
    }
    putchar('"');
}

int main(int argc, char **argv) {
    if (argc < 2) {
        fprintf(stderr, "Usage: %s <firmware.hex> [max_cycles]\n", argv[0]);
        return 2;
    }
    const char *hex_path = argv[1];
    uint64_t max_cycles = (argc >= 3) ? strtoull(argv[2], NULL, 10) : 2000000ULL;

    avr_t *avr = avr_make_mcu_by_name("atmega328p");
    if (!avr) {
        fprintf(stderr, "simavr failed to create atmega328p\n");
        return 1;
    }
    avr->log = LOG_NONE;
    avr_init(avr);
    avr->frequency = 16000000;
    avr->vcc = 5000;
    avr->avcc = 5000;

    ihex_chunk_p chunks = NULL;
    int chunk_cnt = read_ihex_chunks(hex_path, &chunks);
    if (chunk_cnt <= 0) {
        fprintf(stderr, "simavr failed to read Intel HEX: %s\n", hex_path);
        avr_terminate(avr);
        return 1;
    }
    for (int i = 0; i < chunk_cnt; i++) {
        if (chunks[i].baseaddr <= avr->flashend) {
            avr_loadcode(avr, chunks[i].data, chunks[i].size, chunks[i].baseaddr);
        }
    }
    free_ihex_chunks(chunks);

    uint32_t uart_flags = 0;
    avr_ioctl(avr, AVR_IOCTL_UART_GET_FLAGS('0'), &uart_flags);
    uart_flags &= ~AVR_UART_FLAG_STDIO;
    avr_ioctl(avr, AVR_IOCTL_UART_SET_FLAGS('0'), &uart_flags);

    UartCapture uart_cap;
    memset(&uart_cap, 0, sizeof(uart_cap));
    avr_irq_t *tx_irq = avr_io_getirq(avr, AVR_IOCTL_UART_GETIRQ('0'), UART_IRQ_OUTPUT);
    if (tx_irq) {
        avr_irq_register_notify(tx_irq, uart_tx_cb, &uart_cap);
    }

    int halted_cleanly = 0;
    const char *halt_reason = "cycle_budget";
    avr->state = cpu_Running;
    while (avr->cycle < max_cycles) {
        int st = avr_run(avr);
        if (st == cpu_Done) {
            halted_cleanly = 1;
            halt_reason = "cli_sleep";
            break;
        }
        if (st == cpu_Crashed) {
            halt_reason = "crashed";
            break;
        }
    }

    printf("{");
    printf("\"engine\":\"simavr\",");
    printf("\"fCpuHz\":%u,", (unsigned)avr->frequency);
    printf("\"haltedCleanly\":%s,", halted_cleanly ? "true" : "false");
    printf("\"haltReason\":\"%s\",", halt_reason);
    printf("\"cycles\":%llu,", (unsigned long long)avr->cycle);
    printf("\"pcWord\":%u,", (unsigned)(avr->pc >> 1));
    printf("\"mailboxAddr\":%d,", MAILBOX_ADDR);
    printf("\"mailboxHex\":\"");
    print_hex(&avr->data[MAILBOX_ADDR], MAILBOX_LEN);
    printf("\",");
    printf("\"gpio\":{\"ddrb\":%u,\"portb\":%u,\"ddrc\":%u,\"portc\":%u,\"ddrd\":%u,\"portd\":%u},",
           (unsigned)avr->data[0x24], (unsigned)avr->data[0x25],
           (unsigned)avr->data[0x27], (unsigned)avr->data[0x28],
           (unsigned)avr->data[0x2A], (unsigned)avr->data[0x2B]);
    printf("\"timer0\":{\"tccr0a\":%u,\"tccr0b\":%u,\"ocr0a\":%u,\"ocr0b\":%u},",
           (unsigned)avr->data[0x44], (unsigned)avr->data[0x45],
           (unsigned)avr->data[0x47], (unsigned)avr->data[0x48]);
    printf("\"usartTxHex\":\"");
    print_hex(uart_cap.data, uart_cap.len);
    printf("\",");
    printf("\"usartTxUtf8\":");
    print_json_escaped(uart_cap.data, uart_cap.len);
    printf("}\n");

    avr_terminate(avr);
    return 0;
}