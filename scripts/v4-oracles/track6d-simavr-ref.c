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
#include <simavr/avr_adc.h>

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
    uint64_t max_cycles = (argc >= 3 && argv[2][0] != '-') ? strtoull(argv[2], NULL, 10) : 2000000ULL;
    uint64_t rx_start_cycle = 0;
    uint64_t rx_step_cycles = 25000ULL;
    const char *rx_payload = NULL;
    size_t rx_len = 0;
    uint32_t adc_mv[8] = {0};
    int adc_has[8] = {0};

    for (int ai = 2; ai < argc; ai++) {
        if (strcmp(argv[ai], "--usart-rx") == 0 && ai + 1 < argc) {
            const char *spec = argv[++ai];
            const char *c1 = strchr(spec, ':');
            const char *c2 = c1 ? strchr(c1 + 1, ':') : NULL;
            if (c1 && c2) {
                rx_start_cycle = strtoull(spec, NULL, 10);
                rx_step_cycles = strtoull(c1 + 1, NULL, 10);
                rx_payload = c2 + 1;
                rx_len = strlen(rx_payload);
            }
        } else if (strcmp(argv[ai], "--adc-mv") == 0 && ai + 1 < argc) {
            const char *p = argv[++ai];
            int ch = 0;
            while (*p && ch < 8) {
                char *endp = NULL;
                unsigned long mv = strtoul(p, &endp, 10);
                if (endp == p) break;
                adc_mv[ch] = (uint32_t)mv;
                adc_has[ch] = 1;
                ch++;
                if (*endp == ',') p = endp + 1;
                else break;
            }
        }
    }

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

    avr_irq_t *rx_irq = avr_io_getirq(avr, AVR_IOCTL_UART_GETIRQ('0'), UART_IRQ_INPUT);
    for (int ch = 0; ch < 8; ch++) {
        if (adc_has[ch]) {
            avr_irq_t *adc_irq = avr_io_getirq(avr, AVR_IOCTL_ADC_GETIRQ, ADC_IRQ_ADC0 + ch);
            if (adc_irq) {
                avr_raise_irq(adc_irq, adc_mv[ch]);
            }
        }
    }

    size_t next_rx_idx = 0;
    uint64_t next_rx_cycle = rx_start_cycle;
    int halted_cleanly = 0;
    const char *halt_reason = "cycle_budget";
    avr->state = cpu_Running;
    while (avr->cycle < max_cycles) {
        if (rx_irq && rx_payload && next_rx_idx < rx_len && avr->cycle >= next_rx_cycle) {
            avr_raise_irq(rx_irq, (uint8_t)rx_payload[next_rx_idx]);
            next_rx_idx++;
            next_rx_cycle += rx_step_cycles;
        }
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