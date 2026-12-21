//! Standalone JSONL driver. Build and run with cargo run --example expression_replay.
mod diff;
#[cfg(not(target_arch = "wasm32"))]
mod generate;
#[cfg(test)]
mod tests;
mod wire;

use diff::{Comparison, Oracle};
use serde_json::{Value as J, json};
use std::{
    env,
    error::Error,
    io::{self, BufRead, Write},
    path::PathBuf,
    process::ExitCode,
};

const USAGE: &str = "expression_replay [--compare] [--generate COUNT] [--seed N]\n\
    Reads one JSON request per line. --compare uses ML_STYLE_SPEC and emits replayable differences.\n\
    --generate emits requests unless --compare is also set.";

fn run() -> Result<ExitCode, Box<dyn Error>> {
    let mut args = env::args().skip(1);
    let mut compare = false;
    let mut count = None::<usize>;
    let mut seed = 42_u64;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--compare" => compare = true,
            "--generate" => count = Some(args.next().ok_or(USAGE)?.parse()?),
            "--seed" => seed = args.next().ok_or(USAGE)?.parse()?,
            "--help" | "-h" => {
                println!("{USAGE}");
                return Ok(ExitCode::SUCCESS);
            }
            _ => return Err(USAGE.into()),
        }
    }
    let mut oracle = if compare {
        let path =
            PathBuf::from(env::var_os("ML_STYLE_SPEC").ok_or("Set ML_STYLE_SPEC to the Style Spec package directory")?);
        Some(Oracle::start(&path)?)
    } else {
        None
    };
    let mut out = io::stdout().lock();
    if !compare && count.is_none() {
        return serve(io::stdin().lock(), &mut out).map(|()| ExitCode::SUCCESS);
    }
    let (mut requests, mut matched, mut rejected, mut differences) = (0, 0, 0, 0);
    let mut process = |req: J| -> Result<(), Box<dyn Error>> {
        let input = req.get("input").unwrap_or(&req);
        requests += 1;
        if let Some(worker) = &mut oracle {
            match worker.check(input)? {
                Comparison::Match => matched += 1,
                Comparison::BothRejected => rejected += 1,
                Comparison::Difference(d) => {
                    differences += 1;
                    let mut report = diff::shrink(input, d, |r| worker.check(r))?;
                    report["request"] = json!(requests);
                    if count.is_some() {
                        report["seed"] = json!(seed);
                    }
                    writeln!(out, "{report}")?;
                    out.flush()?;
                }
            }
        } else {
            writeln!(out, "{input}")?;
        }
        Ok(())
    };
    if let Some(count) = count {
        #[cfg(not(target_arch = "wasm32"))]
        for req in generate::requests(count, seed) {
            process(req)?;
        }
        #[cfg(target_arch = "wasm32")]
        return Err("Generation requires a native host".into());
    } else {
        for (i, line) in io::stdin().lock().lines().enumerate() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            let req = serde_json::from_str::<J>(&line).map_err(|e| format!("line {}: {e}", i + 1))?;
            process(req)?;
        }
    }
    if compare {
        eprintln!("requests={requests} matched={matched} both_rejected={rejected} differences={differences}");
        if requests == 0 {
            return Err("No input requests".into());
        }
    }
    Ok(ExitCode::from(u8::from(differences != 0)))
}

fn serve(reader: impl BufRead, mut out: impl Write) -> Result<(), Box<dyn Error>> {
    for line in reader.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let result = serde_json::from_str::<J>(&line)
            .map_err(|e| e.to_string())
            .and_then(|req| wire::evaluate(req.get("input").unwrap_or(&req)).map_err(String::from))
            .unwrap_or_else(|e| json!({"status":"input_error","message":e}));
        writeln!(out, "{result}")?;
        out.flush()?;
    }
    Ok(())
}

fn main() -> ExitCode {
    run().unwrap_or_else(|e| {
        eprintln!("{e}");
        ExitCode::from(2)
    })
}
