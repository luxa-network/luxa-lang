use std::env;
use std::fs;
use std::io::{self, Read};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();

    if args.len() < 2 {
        eprintln!("Usage: luxac <file.lx | -> [--json | --diagnostics]");
        eprintln!("  `-` legge il sorgente dallo stdin; --diagnostics stampa i problemi come JSON");
        return ExitCode::FAILURE;
    }

    let file_path = &args[1];
    let json_mode = args.iter().any(|arg| arg == "--json");
    let diagnostics_mode = args.iter().any(|arg| arg == "--diagnostics");

    let source = if file_path == "-" {
        let mut buf = String::new();
        match io::stdin().read_to_string(&mut buf) {
            Ok(_) => buf,
            Err(err) => {
                eprintln!("luxac: failed to read stdin: {}", err);
                return ExitCode::FAILURE;
            }
        }
    } else {
        match fs::read_to_string(file_path) {
            Ok(content) => content,
            Err(err) => {
                eprintln!("luxac: failed to read '{}': {}", file_path, err);
                return ExitCode::FAILURE;
            }
        }
    };

    // Per l'editor: un array JSON con TUTTI i problemi (vuoto = valido).
    if diagnostics_mode {
        let diags = luxac::diagnose(&source);
        println!("{}", serde_json::to_string(&diags).unwrap());
        return if diags.is_empty() { ExitCode::SUCCESS } else { ExitCode::FAILURE };
    }

    match luxac::compile_luxa(&source) {
        Ok(result) => {
            if json_mode {
                println!("{}", serde_json::to_string_pretty(&result).unwrap());
            } else {
                println!("// ========================================================");
                println!("// LX Native Compiler (luxac) -> Target: CosmWasm");
                println!("// Contract: {}", result.contract_name);
                println!("// ========================================================\n");
                println!("{}", result.cosmwasm_code);
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}