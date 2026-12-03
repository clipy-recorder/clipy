//! Runs `plan_rules` on planner inputs read from stdin, one JSON object per
//! line, and writes each plan's moments to stdout as one JSON array per line,
//! in the same order. Used by `packages/moments/scripts/parity-fuzz.mjs` to
//! compare this port with the TypeScript planner on generated inputs.
//!
//!   cargo run --release --example plan_rules < inputs.jsonl
//!
//! A line that does not deserialize as an `Input` is answered with
//! `{"error": "..."}` on its own line, so the caller stays in step.

use std::io::{self, BufRead, Write};

use clipy_local_moments::{plan_rules, Input};

fn main() -> io::Result<()> {
    let stdin = io::stdin();
    let mut out = io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let answer = match serde_json::from_str::<Input>(&line) {
            Ok(input) => serde_json::to_string(&plan_rules(&input).moments)
                .unwrap_or_else(|e| error_line(&e.to_string())),
            Err(e) => error_line(&e.to_string()),
        };
        writeln!(out, "{answer}")?;
        // One answer per question: the caller waits for each line.
        out.flush()?;
    }
    Ok(())
}

fn error_line(message: &str) -> String {
    serde_json::json!({ "error": message }).to_string()
}
