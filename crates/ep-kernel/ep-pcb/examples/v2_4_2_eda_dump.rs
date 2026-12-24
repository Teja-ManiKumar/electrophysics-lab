//! Emit lossless S-expression symbol, footprint, and board files for live CI verification.

use ep_pcb::{
    build_reference_eda_artifacts, export_footprint_module, export_kicad_pcb_assembly,
    export_symbol_library, parse_footprint_module, parse_kicad_pcb_assembly, parse_symbol_library,
};
use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    let out_dir = PathBuf::from(
        env::args()
            .nth(1)
            .unwrap_or_else(|| "target/v2_4_2_eda_out".into()),
    );
    let fp_dir = out_dir.join("ep_ref.pretty");
    fs::create_dir_all(&fp_dir).expect("create output directory");

    let (sym_lib, fp_mod, assembly) = build_reference_eda_artifacts();

    let sym_text = export_symbol_library(&sym_lib);
    assert_eq!(parse_symbol_library(&sym_text).unwrap(), sym_lib);
    fs::write(out_dir.join("ep_ref.kicad_sym"), &sym_text).expect("write symbol lib");

    let fp_text = export_footprint_module(&fp_mod);
    assert_eq!(parse_footprint_module(&fp_text).unwrap(), fp_mod);
    fs::write(fp_dir.join("EP_SOIC_8.kicad_mod"), &fp_text).expect("write footprint");

    let pcb_text = export_kicad_pcb_assembly(&assembly);
    let parsed_pcb = parse_kicad_pcb_assembly(&pcb_text, &assembly.board.name).unwrap();
    assert_eq!(
        parsed_pcb.board.segments.len(),
        assembly.board.segments.len()
    );
    fs::write(out_dir.join("ep_ref.kicad_pcb"), &pcb_text).expect("write pcb");

    println!(
        "Emitted lossless EDA exchange bundle into {} (sym={}B, mod={}B, pcb={}B)",
        out_dir.display(),
        sym_text.len(),
        fp_text.len(),
        pcb_text.len()
    );
}
