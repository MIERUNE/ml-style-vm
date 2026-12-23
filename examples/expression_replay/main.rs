//! Standalone JSONL driver. Build and run with cargo run --example expression_replay.
mod diff;
#[cfg(not(target_arch = "wasm32"))]
mod generate;
mod known;
mod style;
#[cfg(test)]
mod tests;
mod wire;

use diff::{Comparison, Oracle};
use serde_json::{Value as J, json};
use std::{
    collections::BTreeMap,
    env,
    error::Error,
    io::{self, BufRead, Write},
    path::PathBuf,
    process::ExitCode,
};

const USAGE: &str = "expression_replay [--compare [--new-only]] [--generate COUNT [--generator typed|basic|filter|function|function-convert]] [--seed N]\n\
    Reads one JSON request per line. --compare uses ML_STYLE_SPEC and emits replayable differences.\n\
    --new-only skips confirmed differences and checks subsequent cases.\n\
    --generate emits requests unless --compare is also set.\n\
    --generator selects the extended typed or untyped (basic) strategies, legacy filters\n\
    (filter) or legacy property functions loaded in a style (function) or converted (function-convert).";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Generator {
    Typed,
    Basic,
    Filter,
    Function,
    FunctionConvert,
}

impl Generator {
    const ALL: [(&str, Self); 5] = [
        ("typed", Self::Typed),
        ("basic", Self::Basic),
        ("filter", Self::Filter),
        ("function", Self::Function),
        ("function-convert", Self::FunctionConvert),
    ];

    fn name(self) -> &'static str {
        Self::ALL.iter().find(|(_, g)| *g == self).unwrap().0
    }
}

fn run() -> Result<ExitCode, Box<dyn Error>> {
    let mut args = env::args().skip(1);
    let mut compare = false;
    let mut new_only = false;
    let mut count = None::<usize>;
    let mut generator = None;
    let mut seed = 42_u64;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--new-only" => new_only = true,
            "--compare" => compare = true,
            "--generate" => count = Some(args.next().ok_or(USAGE)?.parse()?),
            "--generator" => {
                let name = args.next().ok_or(USAGE)?;
                generator = Some(Generator::ALL.iter().find(|(n, _)| *n == name).ok_or(USAGE)?.1);
            }
            "--seed" => seed = args.next().ok_or(USAGE)?.parse()?,
            "--help" | "-h" => {
                println!("{USAGE}");
                return Ok(ExitCode::SUCCESS);
            }
            _ => return Err(USAGE.into()),
        }
    }
    if new_only && !compare {
        return Err("--new-only requires --compare".into());
    }
    if generator.is_some() && count.is_none() {
        return Err("--generator requires --generate COUNT".into());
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
    let mut groups = BTreeMap::<String, usize>::new();
    let mut process = |req: J| -> Result<(), Box<dyn Error>> {
        let input = req.get("input").unwrap_or(&req);
        requests += 1;
        if let Some(worker) = &mut oracle {
            match worker.check(input)? {
                Comparison::Match => matched += 1,
                Comparison::BothRejected => rejected += 1,
                Comparison::Difference(d) => {
                    differences += 1;
                    let mut report = known::classify(worker, input, d, new_only)?;
                    if let Some(cause) = report["known"].as_str() {
                        *groups.entry(cause.to_owned()).or_default() += 1;
                        if new_only {
                            return Ok(());
                        }
                    }
                    report["request"] = json!(requests);
                    if count.is_some() {
                        report["seed"] = json!(seed);
                    }
                    if let Some(mode) = generator {
                        report["generator"] = json!(mode.name());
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
        for req in generate::requests(count, seed, generator) {
            process(req)?;
        }
        #[cfg(target_arch = "wasm32")]
        return Err(format!("Generating {count} requests requires a native host").into());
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
    let new = differences - groups.values().sum::<usize>();
    if compare {
        eprintln!("requests={requests} matched={matched} both_rejected={rejected} differences={differences} new={new}");
        for (name, count) in groups {
            eprintln!("known {name}={count}");
        }
        if requests == 0 {
            return Err("No input requests".into());
        }
    }
    Ok(ExitCode::from(u8::from(if new_only { new != 0 } else { differences != 0 })))
}

fn serve(reader: impl BufRead, mut out: impl Write) -> Result<(), Box<dyn Error>> {
    for line in reader.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let result = serde_json::from_str::<J>(&line)
            .map_err(|e| e.to_string())
            .and_then(|req| wire::evaluate(req.get("input").unwrap_or(&req)))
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
