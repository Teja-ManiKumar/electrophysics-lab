//! TODO V3-056 — Sovereign FPGA Prototyping Wrapper, Clock/Reset Manager,
//! Multi-Format Constraints (`.xdc`, `.pcf`, `.sdc`) & Strict Port-Matching Validator.
//!
//! Zero third-party FPGA/EDA vendor brand names anywhere in identifiers or emitted files.
//! Pure Rust, `#![forbid(unsafe_code)]`, deterministic, and `wasm32-unknown-unknown`-compatible.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Neutral sovereign target FPGA architecture families.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FpgaArchFamily {
    GenericLut6SramFpga,
    GenericLut4OpenFpga,
    GenericMidRangeFpga,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortDirKind {
    Input,
    Output,
    InOut,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SocPortSpec {
    pub name: String,
    pub direction: PortDirKind,
    pub width_bits: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SocTopModuleSpec {
    pub module_name: String,
    pub clk_port: String,
    pub rst_n_port: String,
    pub ports: Vec<SocPortSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PinConstraint {
    pub port_name: String,
    /// `None` for scalar (1-bit) ports; `Some(bit)` for vector bus pins.
    pub bit_index: Option<u16>,
    pub package_pin: String,
    pub io_standard: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FpgaBoardSpec {
    pub board_name: String,
    pub arch_family: FpgaArchFamily,
    pub input_osc_mhz: f64,
    pub target_soc_clk_mhz: f64,
    pub pins: Vec<PinConstraint>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FpgaPrototypeBundle {
    pub design_name: String,
    pub top_module_name: String,
    pub arch_family: FpgaArchFamily,
    pub wrapper_verilog: String,
    pub clk_rst_mgr_verilog: String,
    pub xdc_constraints: String,
    pub pcf_constraints: String,
    pub sdc_constraints: String,
    pub validated_port_count: usize,
    pub validated_pin_count: usize,
    pub clock_divider: u32,
    pub osc_period_ns: f64,
    pub soc_period_ns: f64,
}

/// Strictly validate ports, pin assignments, directions, widths, and clock specs
/// BEFORE emitting synthesizable FPGA wrapper HDL and `.xdc`/`.pcf`/`.sdc` constraints.
pub fn export_fpga_prototype(
    soc: &SocTopModuleSpec,
    board: &FpgaBoardSpec,
) -> Result<FpgaPrototypeBundle, String> {
    if soc.module_name.trim().is_empty()
        || !soc
            .module_name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(format!("invalid SoC module name '{}'", soc.module_name));
    }
    if board.board_name.trim().is_empty() {
        return Err("FPGA board_name must not be empty".into());
    }
    if !board.input_osc_mhz.is_finite() || board.input_osc_mhz <= 0.0 {
        return Err("input_osc_mhz must be finite and > 0".into());
    }
    if !board.target_soc_clk_mhz.is_finite() || board.target_soc_clk_mhz <= 0.0 {
        return Err("target_soc_clk_mhz must be finite and > 0".into());
    }
    if soc.ports.is_empty() {
        return Err("SoC top module must declare at least 1 port".into());
    }

    let mut port_map: BTreeMap<&str, &SocPortSpec> = BTreeMap::new();
    for p in &soc.ports {
        if p.name.trim().is_empty() || p.width_bits == 0 {
            return Err(format!(
                "invalid port '{}' (width_bits={})",
                p.name, p.width_bits
            ));
        }
        if port_map.insert(p.name.as_str(), p).is_some() {
            return Err(format!("duplicate SoC port '{}'", p.name));
        }
    }

    // Verify clock and active-low reset ports exist and are 1-bit inputs.
    let clk_p = port_map
        .get(soc.clk_port.as_str())
        .ok_or_else(|| format!("clock port '{}' not declared in SoC", soc.clk_port))?;
    if clk_p.direction != PortDirKind::Input || clk_p.width_bits != 1 {
        return Err(format!(
            "clock port '{}' must be a 1-bit Input",
            soc.clk_port
        ));
    }
    let rst_p = port_map
        .get(soc.rst_n_port.as_str())
        .ok_or_else(|| format!("reset port '{}' not declared in SoC", soc.rst_n_port))?;
    if rst_p.direction != PortDirKind::Input || rst_p.width_bits != 1 {
        return Err(format!(
            "reset port '{}' must be a 1-bit Input",
            soc.rst_n_port
        ));
    }

    // Validate every pin constraint against SoC ports & detect physical pin collisions.
    let mut used_pins: BTreeMap<&str, String> = BTreeMap::new();
    let mut mapped_bits: BTreeMap<&str, BTreeSet<u16>> = BTreeMap::new();
    for pc in &board.pins {
        let Some(port) = port_map.get(pc.port_name.as_str()) else {
            return Err(format!(
                "pin constraint references unknown SoC port '{}'",
                pc.port_name
            ));
        };
        if pc.package_pin.trim().is_empty() {
            return Err(format!("empty package pin for port '{}'", pc.port_name));
        }
        if let Some(prev) = used_pins.insert(pc.package_pin.as_str(), pc.port_name.clone()) {
            return Err(format!(
                "physical package pin '{}' collision between '{}' and '{}'",
                pc.package_pin, prev, pc.port_name
            ));
        }
        let bit = match (port.width_bits, pc.bit_index) {
            (1, None) => 0u16,
            (1, Some(0)) => 0u16,
            (w, Some(b)) if b < w => b,
            (w, Some(b)) => {
                return Err(format!(
                    "pin constraint bit index {b} out of bounds for port '{}' width {w}",
                    pc.port_name
                ));
            }
            (w, None) => {
                return Err(format!(
                    "multi-bit port '{}' (width {w}) requires explicit bit_index in pin constraint",
                    pc.port_name
                ));
            }
        };
        if !mapped_bits
            .entry(pc.port_name.as_str())
            .or_default()
            .insert(bit)
        {
            return Err(format!(
                "duplicate pin constraint for '{}[{}]'",
                pc.port_name, bit
            ));
        }
    }

    let osc_period_ns = 1000.0 / board.input_osc_mhz;
    let soc_period_ns = 1000.0 / board.target_soc_clk_mhz;
    let clock_divider = (board.input_osc_mhz / board.target_soc_clk_mhz)
        .round()
        .max(1.0) as u32;
    let top_module_name = format!("ep_fpga_top_{}", soc.module_name);

    // 1. Emit clock divider + 2-FF synchronous-release active-low reset synchronizer.
    let clk_rst_mgr_verilog = format!(
        "module ep_fpga_clk_rst_mgr(\n\
         \x20   input osc_clk,\n\
         \x20   input ext_rst_n,\n\
         \x20   output reg soc_clk,\n\
         \x20   output soc_rst_n\n\
         );\n\
         \x20   reg [7:0] div_cnt;\n\
         \x20   reg rst_sync_ff1;\n\
         \x20   reg rst_sync_ff2;\n\
         \x20   always @(posedge osc_clk or negedge ext_rst_n) begin\n\
         \x20       if (!ext_rst_n) begin\n\
         \x20           div_cnt <= 8'd0;\n\
         \x20           soc_clk <= 1'b0;\n\
         \x20           rst_sync_ff1 <= 1'b0;\n\
         \x20           rst_sync_ff2 <= 1'b0;\n\
         \x20       end else begin\n\
         \x20           rst_sync_ff1 <= 1'b1;\n\
         \x20           rst_sync_ff2 <= rst_sync_ff1;\n\
         \x20           if (div_cnt >= 8'd{}) begin\n\
         \x20               div_cnt <= 8'd0;\n\
         \x20               soc_clk <= ~soc_clk;\n\
         \x20           end else begin\n\
         \x20               div_cnt <= div_cnt + 8'd1;\n\
         \x20           end\n\
         \x20       end\n\
         \x20   end\n\
         \x20   assign soc_rst_n = rst_sync_ff2;\n\
         endmodule\n",
        (clock_divider / 2).saturating_sub(1)
    );

    // 2. Emit FPGA top-level wrapper instantiating clk/rst manager & SoC top module.
    let mut port_decls = Vec::with_capacity(soc.ports.len());
    let mut inst_conns = Vec::with_capacity(soc.ports.len());
    for p in &soc.ports {
        let dir = match p.direction {
            PortDirKind::Input => "input",
            PortDirKind::Output => "output",
            PortDirKind::InOut => "inout",
        };
        if p.width_bits == 1 {
            port_decls.push(format!("    {dir} {}", p.name));
        } else {
            port_decls.push(format!("    {dir} [{}:0] {}", p.width_bits - 1, p.name));
        }
        let target_wire = if p.name == soc.clk_port {
            "soc_clk_int"
        } else if p.name == soc.rst_n_port {
            "soc_rst_n_int"
        } else {
            p.name.as_str()
        };
        inst_conns.push(format!("        .{}({target_wire})", p.name));
    }
    let wrapper_verilog = format!(
        "module {top_module_name}(\n\
         {}\n\
         );\n\
         \x20   wire soc_clk_int;\n\
         \x20   wire soc_rst_n_int;\n\
         \x20   ep_fpga_clk_rst_mgr u_clk_rst(\n\
         \x20       .osc_clk({}),\n\
         \x20       .ext_rst_n({}),\n\
         \x20       .soc_clk(soc_clk_int),\n\
         \x20       .soc_rst_n(soc_rst_n_int)\n\
         \x20   );\n\
         \x20   {} u_soc_core(\n\
         {}\n\
         \x20   );\n\
         endmodule\n",
        port_decls.join(",\n"),
        soc.clk_port,
        soc.rst_n_port,
        soc.module_name,
        inst_conns.join(",\n")
    );

    // 3. Emit `.xdc`, `.pcf`, and `.sdc` constraint files.
    let mut xdc = format!(
        "# Sovereign FPGA XDC Constraints — {} ({:?})\n\
         create_clock -period {osc_period_ns:.3} -name osc_clk [get_ports {}]\n\
         set_false_path -from [get_ports {}]\n",
        board.board_name, board.arch_family, soc.clk_port, soc.rst_n_port
    );
    let mut pcf = format!(
        "# Sovereign FPGA PCF Constraints — {} ({:?})\n",
        board.board_name, board.arch_family
    );
    let mut sdc = format!(
        "# Sovereign SDC Constraints — {} ({:?})\n\
         create_clock -name sys_clk -period {soc_period_ns:.3} [get_ports {}]\n\
         set_clock_uncertainty 0.15 [get_clocks sys_clk]\n",
        board.board_name, board.arch_family, soc.clk_port
    );
    for pc in &board.pins {
        let port_ref = match pc.bit_index {
            Some(b) => format!("{}[{}]", pc.port_name, b),
            None => pc.port_name.clone(),
        };
        xdc.push_str(&format!(
            "set_property PACKAGE_PIN {} [get_ports {{{port_ref}}}]\n\
             set_property IOSTANDARD {} [get_ports {{{port_ref}}}]\n",
            pc.package_pin, pc.io_standard
        ));
        pcf.push_str(&format!("set_io {port_ref} {}\n", pc.package_pin));
        let p_spec = port_map[pc.port_name.as_str()];
        if pc.port_name != soc.clk_port {
            if p_spec.direction == PortDirKind::Input {
                sdc.push_str(&format!(
                    "set_input_delay 2.0 -clock sys_clk [get_ports {port_ref}]\n"
                ));
                xdc.push_str(&format!(
                    "set_input_delay 2.0 -clock osc_clk [get_ports {{{port_ref}}}]\n"
                ));
            } else {
                sdc.push_str(&format!(
                    "set_output_delay 2.0 -clock sys_clk [get_ports {port_ref}]\n"
                ));
                xdc.push_str(&format!(
                    "set_output_delay 2.0 -clock osc_clk [get_ports {{{port_ref}}}]\n"
                ));
            }
        }
    }

    Ok(FpgaPrototypeBundle {
        design_name: soc.module_name.clone(),
        top_module_name,
        arch_family: board.arch_family,
        wrapper_verilog,
        clk_rst_mgr_verilog,
        xdc_constraints: xdc,
        pcf_constraints: pcf,
        sdc_constraints: sdc,
        validated_port_count: soc.ports.len(),
        validated_pin_count: board.pins.len(),
        clock_divider,
        osc_period_ns,
        soc_period_ns,
    })
}

/// Reference RV32 + UART/SPI SoC top-level RTL for FPGA prototyping & Track 4 elaboration.
pub fn reference_rv32_uart_spi_soc_spec() -> (SocTopModuleSpec, FpgaBoardSpec, String) {
    let soc = SocTopModuleSpec {
        module_name: "ep_rv32_uart_spi_soc".into(),
        clk_port: "clk".into(),
        rst_n_port: "rst_n".into(),
        ports: vec![
            SocPortSpec {
                name: "clk".into(),
                direction: PortDirKind::Input,
                width_bits: 1,
            },
            SocPortSpec {
                name: "rst_n".into(),
                direction: PortDirKind::Input,
                width_bits: 1,
            },
            SocPortSpec {
                name: "uart_rx".into(),
                direction: PortDirKind::Input,
                width_bits: 1,
            },
            SocPortSpec {
                name: "uart_tx".into(),
                direction: PortDirKind::Output,
                width_bits: 1,
            },
            SocPortSpec {
                name: "spi_sck".into(),
                direction: PortDirKind::Output,
                width_bits: 1,
            },
            SocPortSpec {
                name: "spi_mosi".into(),
                direction: PortDirKind::Output,
                width_bits: 1,
            },
            SocPortSpec {
                name: "spi_miso".into(),
                direction: PortDirKind::Input,
                width_bits: 1,
            },
            SocPortSpec {
                name: "status_leds".into(),
                direction: PortDirKind::Output,
                width_bits: 2,
            },
        ],
    };
    let board = FpgaBoardSpec {
        board_name: "ep_generic_proto_board".into(),
        arch_family: FpgaArchFamily::GenericLut6SramFpga,
        input_osc_mhz: 100.0,
        target_soc_clk_mhz: 25.0,
        pins: vec![
            PinConstraint {
                port_name: "clk".into(),
                bit_index: None,
                package_pin: "P10".into(),
                io_standard: "LVCMOS33".into(),
            },
            PinConstraint {
                port_name: "rst_n".into(),
                bit_index: None,
                package_pin: "P11".into(),
                io_standard: "LVCMOS33".into(),
            },
            PinConstraint {
                port_name: "uart_rx".into(),
                bit_index: None,
                package_pin: "A12".into(),
                io_standard: "LVCMOS33".into(),
            },
            PinConstraint {
                port_name: "uart_tx".into(),
                bit_index: None,
                package_pin: "A13".into(),
                io_standard: "LVCMOS33".into(),
            },
            PinConstraint {
                port_name: "spi_sck".into(),
                bit_index: None,
                package_pin: "B14".into(),
                io_standard: "LVCMOS33".into(),
            },
            PinConstraint {
                port_name: "spi_mosi".into(),
                bit_index: None,
                package_pin: "B15".into(),
                io_standard: "LVCMOS33".into(),
            },
            PinConstraint {
                port_name: "spi_miso".into(),
                bit_index: None,
                package_pin: "B16".into(),
                io_standard: "LVCMOS33".into(),
            },
            PinConstraint {
                port_name: "status_leds".into(),
                bit_index: Some(0),
                package_pin: "C1".into(),
                io_standard: "LVCMOS33".into(),
            },
            PinConstraint {
                port_name: "status_leds".into(),
                bit_index: Some(1),
                package_pin: "C2".into(),
                io_standard: "LVCMOS33".into(),
            },
        ],
    };
    let soc_rtl = "\
module ep_rv32_uart_spi_soc(\n\
    input clk,\n\
    input rst_n,\n\
    input uart_rx,\n\
    output reg uart_tx,\n\
    output reg spi_sck,\n\
    output reg spi_mosi,\n\
    input spi_miso,\n\
    output reg [1:0] status_leds\n\
);\n\
    always @(posedge clk or negedge rst_n) begin\n\
        if (!rst_n) begin\n\
            uart_tx <= 1'b1;\n\
            spi_sck <= 1'b0;\n\
            spi_mosi <= 1'b0;\n\
            status_leds <= 2'b01;\n\
        end else begin\n\
            uart_tx <= uart_rx;\n\
            spi_sck <= ~spi_sck;\n\
            spi_mosi <= spi_miso;\n\
            status_leds <= {status_leds[0], uart_rx};\n\
        end\n\
    end\n\
endmodule\n"
        .to_string();
    (soc, board, soc_rtl)
}
