// Integrated Multi-Protocol Serial Controller:
//   1. UART 8N1 TX Framer with programmable baud prescaler
//   2. SPI Mode-0 16-bit Full-Duplex Master Engine
//   3. USB-CDC Bit-Stuffing + NRZI Encoder + CRC-5 Token Generator
//   4. 2-FF CDC Synchronizer for asynchronous host SOF/wake pulse
module comm_uart_spi_usb_cdc (
    input  logic        clk,
    input  logic        rst,
    // UART TX interface
    input  logic        uart_start,
    input  logic [7:0]  uart_tx_data,
    input  logic [3:0]  uart_baud_div,
    output logic        uart_tx,
    output logic        uart_busy,
    // SPI Master 16-bit interface
    input  logic        spi_start,
    input  logic [15:0] spi_tx_word,
    input  logic        spi_miso,
    output logic        spi_sclk,
    output logic        spi_mosi,
    output logic        spi_cs_n,
    output logic [15:0] spi_rx_word,
    output logic        spi_done,
    // USB-CDC NRZI + Bit-Stuffer + CRC5 interface
    input  logic        usb_valid,
    input  logic        usb_bit_in,
    input  logic [10:0] usb_token_data,
    output logic        usb_nrzi_out,
    output logic        usb_stuff_active,
    output logic [4:0]  usb_crc5,
    // Async wake/SOF CDC input
    input  logic        async_sof_in,
    output logic        sof_sync_out
);
    // ---- 1. UART 8N1 Transmitter ----
    logic [9:0] uart_shift;
    logic [3:0] uart_bit_cnt;
    logic [3:0] uart_baud_cnt;
    logic       uart_active;

    // ---- 2. SPI Mode-0 16-bit Master ----
    logic [15:0] spi_tx_sr;
    logic [15:0] spi_rx_sr;
    logic [4:0]  spi_half_cnt;
    logic        spi_active;
    logic        spi_sclk_q;
    logic        spi_done_q;

    // ---- 3. USB-CDC Bit-Stuffer + NRZI + CRC-5 ----
    logic [2:0] usb_ones_cnt;
    logic       usb_nrzi_q;
    logic       usb_stuff_q;

    // ---- 4. 2-FF CDC Synchronizer ----
    logic cdc_sync_ff1;
    logic cdc_sync_ff2;

    // Combinational USB CRC-5 (polynomial x^5 + x^2 + 1 over 11-bit token)
    logic       crc_b0, crc_b1, crc_b2, crc_b3, crc_b4;
    logic [4:0] crc_c;
    assign crc_b0 = usb_token_data[10] ^ usb_token_data[9] ^ usb_token_data[6] ^ usb_token_data[5] ^ usb_token_data[3] ^ usb_token_data[0] ^ 1'b1;
    assign crc_b1 = usb_token_data[10] ^ usb_token_data[7] ^ usb_token_data[6] ^ usb_token_data[4] ^ usb_token_data[1] ^ 1'b1;
    assign crc_b2 = usb_token_data[10] ^ usb_token_data[9] ^ usb_token_data[8] ^ usb_token_data[7] ^ usb_token_data[6] ^ usb_token_data[3] ^ usb_token_data[2] ^ usb_token_data[0];
    assign crc_b3 = usb_token_data[10] ^ usb_token_data[9] ^ usb_token_data[8] ^ usb_token_data[7] ^ usb_token_data[4] ^ usb_token_data[3] ^ usb_token_data[1];
    assign crc_b4 = usb_token_data[10] ^ usb_token_data[9] ^ usb_token_data[8] ^ usb_token_data[5] ^ usb_token_data[4] ^ usb_token_data[2];
    assign crc_c  = {crc_b4, crc_b3, crc_b2, crc_b1, crc_b0};

    logic usb_need_stuff;
    assign usb_need_stuff = (usb_ones_cnt == 3'd6);

    always_ff @(posedge clk) begin
        if (rst) begin
            uart_shift    <= 10'h3FF;
            uart_bit_cnt  <= 4'd0;
            uart_baud_cnt <= 4'd0;
            uart_active   <= 1'b0;

            spi_tx_sr     <= 16'd0;
            spi_rx_sr     <= 16'd0;
            spi_half_cnt  <= 5'd0;
            spi_active    <= 1'b0;
            spi_sclk_q    <= 1'b0;
            spi_done_q    <= 1'b0;

            usb_ones_cnt  <= 3'd0;
            usb_nrzi_q    <= 1'b1;
            usb_stuff_q   <= 1'b0;

            cdc_sync_ff1  <= 1'b0;
            cdc_sync_ff2  <= 1'b0;
        end else begin
            // 2-FF CDC chain
            cdc_sync_ff2 <= cdc_sync_ff1;
            cdc_sync_ff1 <= async_sof_in;

            // UART TX FSM
            if (!uart_active) begin
                if (uart_start) begin
                    uart_shift    <= {1'b1, uart_tx_data, 1'b0}; // stop(1), data[7:0], start(0)
                    uart_bit_cnt  <= 4'd9;
                    uart_baud_cnt <= uart_baud_div;
                    uart_active   <= 1'b1;
                end
            end else begin
                if (uart_baud_cnt == 4'd0) begin
                    uart_baud_cnt <= uart_baud_div;
                    uart_shift    <= {1'b1, uart_shift[9:1]};
                    if (uart_bit_cnt == 4'd0) begin
                        uart_active <= 1'b0;
                    end else begin
                        uart_bit_cnt <= uart_bit_cnt - 4'd1;
                    end
                end else begin
                    uart_baud_cnt <= uart_baud_cnt - 4'd1;
                end
            end

            // SPI Mode-0 16-bit Master FSM
            if (!spi_active) begin
                spi_done_q <= 1'b0;
                spi_sclk_q <= 1'b0;
                if (spi_start) begin
                    spi_tx_sr    <= spi_tx_word;
                    spi_rx_sr    <= 16'd0;
                    spi_half_cnt <= 5'd31;
                    spi_active   <= 1'b1;
                end
            end else begin
                if (!spi_sclk_q) begin
                    // Rising edge of SCLK: sample MISO
                    spi_sclk_q <= 1'b1;
                    spi_rx_sr  <= {spi_rx_sr[14:0], spi_miso};
                end else begin
                    // Falling edge of SCLK: shift MOSI
                    spi_sclk_q <= 1'b0;
                    spi_tx_sr  <= {spi_tx_sr[14:0], 1'b0};
                end
                if (spi_half_cnt == 5'd0) begin
                    spi_active <= 1'b0;
                    spi_done_q <= 1'b1;
                end else begin
                    spi_half_cnt <= spi_half_cnt - 5'd1;
                    spi_done_q   <= 1'b0;
                end
            end

            // USB-CDC Bit-Stuffer + NRZI Encoder
            if (usb_valid) begin
                if (usb_need_stuff) begin
                    // Insert stuffed 0 -> NRZI toggles, reset consecutive-ones counter
                    usb_stuff_q  <= 1'b1;
                    usb_ones_cnt <= 3'd0;
                    usb_nrzi_q   <= ~usb_nrzi_q;
                end else begin
                    usb_stuff_q <= 1'b0;
                    if (usb_bit_in) begin
                        usb_ones_cnt <= usb_ones_cnt + 3'd1;
                        usb_nrzi_q   <= usb_nrzi_q; // NRZI '1' = no transition
                    end else begin
                        usb_ones_cnt <= 3'd0;
                        usb_nrzi_q   <= ~usb_nrzi_q; // NRZI '0' = transition
                    end
                end
            end else begin
                usb_stuff_q <= 1'b0;
            end
        end
    end

    assign uart_tx          = uart_active ? uart_shift[0] : 1'b1;
    assign uart_busy        = uart_active;
    assign spi_sclk         = spi_sclk_q;
    assign spi_mosi         = spi_tx_sr[15];
    assign spi_cs_n         = ~spi_active;
    assign spi_rx_word      = spi_rx_sr;
    assign spi_done         = spi_done_q;
    assign usb_nrzi_out     = usb_nrzi_q;
    assign usb_stuff_active = usb_stuff_q;
    assign usb_crc5         = crc_c;
    assign sof_sync_out     = cdc_sync_ff2;
endmodule