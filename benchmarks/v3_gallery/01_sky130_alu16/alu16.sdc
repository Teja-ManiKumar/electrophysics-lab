# SDC timing constraints for SKY130A 16-bit hierarchical ALU (TODO V3-096)
create_clock -name clk -period 10.0 [get_ports clk]
set_input_delay -clock clk 1.5 [get_ports {a b op rst}]
set_output_delay -clock clk 1.5 [get_ports {y cout zero}]
set_clock_uncertainty 0.25 [get_clocks clk]
