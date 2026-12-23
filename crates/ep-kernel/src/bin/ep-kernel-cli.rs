//! TODO 8.1.1 — Headless `ep-kernel-cli` stdio / file / NDJSON batch runner.
//!
//! Zero external CLI dependencies: reads either a single JSON document
//! (`ep-kernel/batch/1` or `ep-kernel/live/1`) or newline-delimited JSON (`--ndjson`)
//! from stdin or `--input <path>` and writes deterministic JSON to stdout or `--output <path>`.

use ep_kernel::batch_runner::{run_json_document, BATCH_PROTOCOL_VERSION};
use ep_kernel::KERNEL_PROTOCOL_VERSION;
use std::env;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::process::ExitCode;

struct CliArgs {
    input_path: Option<String>,
    output_path: Option<String>,
    ndjson: bool,
    fail_on_error: bool,
    backend: String,
    show_help: bool,
    show_version: bool,
}

fn parse_args() -> Result<CliArgs, String> {
    let mut cfg = CliArgs {
        input_path: None,
        output_path: None,
        ndjson: false,
        fail_on_error: false,
        backend: "native-cli".into(),
        show_help: false,
        show_version: false,
    };

    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => cfg.show_help = true,
            "-V" | "--version" => cfg.show_version = true,
            "--ndjson" => cfg.ndjson = true,
            "--fail-on-error" => cfg.fail_on_error = true,
            "-i" | "--input" => {
                let val = args
                    .next()
                    .ok_or_else(|| format!("missing file path after {arg}"))?;
                cfg.input_path = Some(val);
            }
            "-o" | "--output" => {
                let val = args
                    .next()
                    .ok_or_else(|| format!("missing file path after {arg}"))?;
                cfg.output_path = Some(val);
            }
            "--backend" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing backend label after --backend".to_string())?;
                cfg.backend = val;
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(cfg)
}

fn print_usage() {
    println!(
        "ep-kernel-cli {}\n\
         Headless deterministic physics & Co-Inventor batch runner\n\
         Protocols: live={KERNEL_PROTOCOL_VERSION}, batch={BATCH_PROTOCOL_VERSION}\n\n\
         USAGE:\n\
           ep-kernel-cli [OPTIONS]\n\n\
         OPTIONS:\n\
           -i, --input <FILE>     Read JSON/NDJSON from FILE (default: stdin)\n\
           -o, --output <FILE>    Write JSON/NDJSON to FILE (default: stdout)\n\
               --ndjson           Process newline-delimited JSON line-by-line\n\
               --backend <NAME>   Backend label in responses (default: native-cli)\n\
               --fail-on-error    Exit with code 1 if any request/candidate fails\n\
           -V, --version          Print version and protocol identifiers\n\
           -h, --help             Print this help message",
        env!("CARGO_PKG_VERSION")
    );
}

fn run_ndjson_stream<R: BufRead, W: Write>(
    reader: R,
    mut writer: W,
    backend: &str,
) -> io::Result<bool> {
    let mut all_ok = true;
    for line_res in reader.lines() {
        let line = line_res?;
        if line.trim().is_empty() {
            continue;
        }
        let (resp_json, ok) = run_json_document(&line, backend);
        if !ok {
            all_ok = false;
        }
        writeln!(writer, "{resp_json}")?;
        writer.flush()?;
    }
    Ok(all_ok)
}

fn main() -> ExitCode {
    let cfg = match parse_args() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ep-kernel-cli argument error: {e}");
            return ExitCode::from(2);
        }
    };

    if cfg.show_help {
        print_usage();
        return ExitCode::SUCCESS;
    }
    if cfg.show_version {
        println!(
            "ep-kernel-cli {} (live={KERNEL_PROTOCOL_VERSION} batch={BATCH_PROTOCOL_VERSION})",
            env!("CARGO_PKG_VERSION")
        );
        return ExitCode::SUCCESS;
    }

    let result: io::Result<bool> = if cfg.ndjson {
        let reader: Box<dyn BufRead> = match &cfg.input_path {
            Some(path) => match File::open(path) {
                Ok(f) => Box::new(BufReader::new(f)),
                Err(e) => {
                    eprintln!("ep-kernel-cli failed to open input '{path}': {e}");
                    return ExitCode::from(2);
                }
            },
            None => Box::new(BufReader::new(io::stdin())),
        };
        let writer: Box<dyn Write> = match &cfg.output_path {
            Some(path) => match File::create(path) {
                Ok(f) => Box::new(BufWriter::new(f)),
                Err(e) => {
                    eprintln!("ep-kernel-cli failed to create output '{path}': {e}");
                    return ExitCode::from(2);
                }
            },
            None => Box::new(BufWriter::new(io::stdout())),
        };
        run_ndjson_stream(reader, writer, &cfg.backend)
    } else {
        let input_str = match &cfg.input_path {
            Some(path) => match fs::read_to_string(path) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("ep-kernel-cli failed to read input '{path}': {e}");
                    return ExitCode::from(2);
                }
            },
            None => {
                let mut buf = String::new();
                if let Err(e) = io::stdin().read_to_string(&mut buf) {
                    eprintln!("ep-kernel-cli failed to read stdin: {e}");
                    return ExitCode::from(2);
                }
                buf
            }
        };
        let (out_json, ok) = run_json_document(&input_str, &cfg.backend);
        match &cfg.output_path {
            Some(path) => fs::write(path, format!("{out_json}\n")).map(|()| ok),
            None => {
                let mut stdout = io::stdout().lock();
                writeln!(stdout, "{out_json}")
                    .and_then(|()| stdout.flush())
                    .map(|()| ok)
            }
        }
    };

    match result {
        Ok(all_ok) => {
            if cfg.fail_on_error && !all_ok {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(e) => {
            eprintln!("ep-kernel-cli I/O error: {e}");
            ExitCode::from(2)
        }
    }
}
