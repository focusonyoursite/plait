//! Generic Unix CLI runner for any `DomainKernel`.

use plait_kernel::{DomainKernel, ExportOpts, Session};
use plait_lang::eval_script;
use std::io::{self, Read};
use std::path::PathBuf;
use std::process;
use std::time::Instant;

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn print_help(kernel_name: &str) {
    println!(
        "{kernel_name} (plait {VERSION}) — headless, transactional, agent-native engine\n\
         \n\
         USAGE:\n\
           {kernel_name} eval [--strict|--no-strict] [--json] [--out FILE] [--target NAME] [--bundle] [--size N] [file|-]\n\
           {kernel_name} spec [--gbnf] [--topic NAME]\n\
           {kernel_name} version\n\
           {kernel_name} --help"
    );
}

pub fn run_cli<K: DomainKernel>(kernel: &K) {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        print_help(kernel.name());
        return;
    }

    match args[0].as_str() {
        "version" | "--version" | "-V" => {
            println!("{} {VERSION}", kernel.name());
            return;
        }
        "spec" => {
            let mut gbnf = false;
            let mut topic: Option<String> = None;
            let mut i = 1;
            while i < args.len() {
                if args[i] == "--gbnf" {
                    gbnf = true;
                    i += 1;
                } else if (args[i] == "--topic" || args[i] == "-t") && i + 1 < args.len() {
                    topic = Some(args[i + 1].clone());
                    i += 2;
                } else if !args[i].starts_with('-') && topic.is_none() {
                    topic = Some(args[i].clone());
                    i += 1;
                } else {
                    i += 1;
                }
            }
            if gbnf {
                println!("{}", kernel.spec_gbnf());
            } else if let Some(t) = topic {
                match kernel.spec_topic(&t) {
                    Ok(s) => println!("{s}"),
                    Err(e) => {
                        eprintln!("ERR: {e}");
                        process::exit(2);
                    }
                }
            } else {
                println!("{}", kernel.spec());
            }
            return;
        }
        "eval" => {}
        other => {
            eprintln!("ERR: unknown subcommand '{other}'. Run `{} --help`.", kernel.name());
            process::exit(2);
        }
    }

    let mut strict = true;
    let mut as_json = false;
    let mut out_path: Option<PathBuf> = None;
    let mut target: Option<String> = None;
    let mut bundle = false;
    let mut size: usize = 512;
    let mut in_file: Option<String> = None;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--strict" => {
                strict = true;
                i += 1;
            }
            "--no-strict" => {
                strict = false;
                i += 1;
            }
            "--json" => {
                as_json = true;
                i += 1;
            }
            "--bundle" => {
                bundle = true;
                i += 1;
            }
            "--out" | "-o" if i + 1 < args.len() => {
                out_path = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--target" if i + 1 < args.len() => {
                target = Some(args[i + 1].clone());
                i += 2;
            }
            "--size" if i + 1 < args.len() => {
                size = args[i + 1].parse().unwrap_or(512);
                i += 2;
            }
            arg => {
                in_file = Some(arg.to_string());
                i += 1;
            }
        }
    }

    let src = match in_file.as_deref() {
        None | Some("-") => {
            let mut buf = String::new();
            if let Err(e) = io::stdin().read_to_string(&mut buf) {
                eprintln!("ERR: stdin read failed: {e}");
                process::exit(1);
            }
            buf
        }
        Some(path) => match std::fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("ERR: cannot read '{path}': {e}");
                process::exit(1);
            }
        },
    };

    let mut session = Session::new();
    session.strict_mode = strict;
    let t0 = Instant::now();
    match eval_script(kernel, &mut session, &src) {
        Ok(mut obs) => {
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            obs.elapsed_ms = ms;
            obs.text = obs.text.replace("[0.00ms]", &format!("[{ms:.2}ms]"));

            if let Some(ref out) = out_path {
                let ext = out
                    .extension()
                    .and_then(|s| s.to_str())
                    .map(|s| s.to_ascii_lowercase())
                    .unwrap_or_default();
                let opts = ExportOpts { size, bundle };
                match kernel.export_bytes(&session, &ext, target.as_deref(), &opts) {
                    Ok(bytes) => {
                        if let Err(e) = std::fs::write(out, bytes) {
                            eprintln!("ERR: write '{}' failed: {e}", out.display());
                            process::exit(1);
                        }
                    }
                    Err(e) => {
                        eprintln!("ERR: export failed: {e}");
                        process::exit(1);
                    }
                }
            }

            if as_json {
                println!("{}", serde_json::to_string(&obs).unwrap());
            } else {
                println!("{}", obs.text);
            }
            if strict && !obs.ok {
                process::exit(3);
            }
        }
        Err(e) => {
            if as_json {
                println!("{}", serde_json::json!({ "ok": false, "error": e }));
            } else {
                eprintln!("ERR: {e}");
            }
            process::exit(1);
        }
    }
}
