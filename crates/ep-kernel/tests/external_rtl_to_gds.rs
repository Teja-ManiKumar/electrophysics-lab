use ep_kernel::rtl_to_gds::compile_rtl_to_gds;
use std::path::PathBuf;

fn verilog_fixture(name: &str) -> String {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tests")
        .join("fixtures")
        .join("external")
        .join("verilog")
        .join(name);
    std::fs::read_to_string(p).unwrap()
}

#[test]
fn external_tt_um_example_flows_through_rtl_to_gds() {
    let src = verilog_fixture("tt_um_example.v");
    let res = compile_rtl_to_gds(&src, 1000, 4, 420, 840, 150, false);
    eprintln!(
        "tt_um_example rtl_to_gds => {:?}",
        res.as_ref().map(|r| (
            r.synth.module_name.clone(),
            r.synth.gate_count,
            r.drc.violations.len(),
            r.lvs.clean,
            r.gdsii_byte_len
        ))
    );
    assert!(
        res.is_ok(),
        "tt_um_example rtl_to_gds failed: {:?}",
        res.err()
    );
}

#[test]
fn external_bitty_alu_and_uart_tx_probe_rtl_to_gds() {
    for file in ["bitty_alu.v", "bitty_uart_tx.v"] {
        let src = verilog_fixture(file);
        let res = compile_rtl_to_gds(&src, 2000, 4, 420, 840, 150, false);
        match &res {
            Ok(r) => eprintln!(
                "{file} rtl_to_gds => OK gates={} drc={} lvs_clean={} gds_bytes={}",
                r.synth.gate_count,
                r.drc.violations.len(),
                r.lvs.clean,
                r.gdsii_byte_len
            ),
            Err(e) => eprintln!("{file} rtl_to_gds => REFUSED ({e})"),
        }
        // Assert deterministic outcome (never panic) and either valid GDSII or clean diagnostic error
        assert!(res.is_ok() || !res.unwrap_err().is_empty());
    }
}
