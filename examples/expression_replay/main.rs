//! Standalone JSONL driver. Build and run with cargo run --example expression_replay.
mod diff;
#[cfg(not(target_arch = "wasm32"))]
mod generate;
mod known;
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

const USAGE: &str = "expression_replay [--compare [--new-only]] [--generate COUNT [--generator typed|basic]] [--seed N]\n\
    Reads one JSON request per line. --compare uses ML_STYLE_SPEC and emits replayable differences.\n\
    --generate emits requests unless --compare is also set.\n\
    --generator selects the extended typed or untyped (basic) strategies.\n\
    --new-only reports and fails on differences without a confirmed known cause.";

#[derive(Clone, Copy)]
enum Generator {
    Typed,
    Basic,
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
            "--compare" => compare = true,
            "--new-only" => new_only = true,
            "--generate" => count = Some(args.next().ok_or(USAGE)?.parse()?),
            "--generator" => {
                generator = Some(match args.next().as_deref() {
                    Some("typed") => Generator::Typed,
                    Some("basic") => Generator::Basic,
                    _ => return Err(USAGE.into()),
                });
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
    let mut known = BTreeMap::<String, usize>::new();
    let mut process = |req: J| -> Result<(), Box<dyn Error>> {
        let input = req.get("input").unwrap_or(&req);
        requests += 1;
        if let Some(worker) = &mut oracle {
            match worker.check(input)? {
                Comparison::Match => matched += 1,
                Comparison::BothRejected => rejected += 1,
                Comparison::Difference(d) => {
                    differences += 1;
                    let mut report = classify(worker, input, d, new_only)?;
                    if let Some(cause) = report["known"].as_str() {
                        *known.entry(cause.to_owned()).or_default() += 1;
                        if new_only {
                            return Ok(());
                        }
                    }
                    report["request"] = json!(requests);
                    if count.is_some() {
                        report["seed"] = json!(seed);
                    }
                    if let Some(mode) = generator {
                        report["generator"] = json!(match mode {
                            Generator::Typed => "typed",
                            Generator::Basic => "basic",
                        });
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
    if compare {
        let new = differences - known.values().sum::<usize>();
        eprintln!("requests={requests} matched={matched} both_rejected={rejected} differences={differences} new={new}");
        for (cause, n) in &known {
            eprintln!("known {cause}={n}");
        }
        if requests == 0 {
            return Err("No input requests".into());
        }
    }
    let failures = if new_only { differences - known.values().sum::<usize>() } else { differences };
    Ok(ExitCode::from(u8::from(failures != 0)))
}

/// Reduce a difference and label it with a confirmed known cause. With `new_only`, a known
/// cause in one case must not hide a new difference in a later case of the same request.
fn classify(
    worker: &mut Oracle,
    input: &J,
    mut difference: diff::Difference,
    new_only: bool,
) -> Result<J, Box<dyn Error>> {
    let mut pending = std::borrow::Cow::Borrowed(input);
    loop {
        let case = difference.case;
        let mut report = diff::shrink(&pending, difference, |r| worker.check(r))?;
        let Some(cause) = known::cause(&report, worker)? else { return Ok(report) };
        report["known"] = json!(cause);
        if new_only
            && let Some(i) = case
            && i + 1 < pending["cases"].as_array().map_or(0, Vec::len)
        {
            pending.to_mut()["cases"].as_array_mut().unwrap().drain(..=i);
            if let Comparison::Difference(next) = worker.check(&pending)? {
                difference = next;
                continue;
            }
        }
        return Ok(report);
    }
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
