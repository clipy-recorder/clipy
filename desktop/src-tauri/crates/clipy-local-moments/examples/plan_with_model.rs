//! Runs `plan_with_provider` on lines read from stdin, each
//! `{"input": {...}, "baseUrl": "http://127.0.0.1:<port>/v1"}`, and writes
//! `{"planner": ..., "moments": [...]}` (or `{"error": "..."}`) per line, in
//! the same order. The model is whatever answers at `baseUrl`: in
//! `packages/moments/scripts/parity-fuzz.mjs --model`, a local stub that
//! gives both planners the same replies and records what each one sent.
//!
//!   cargo run --release --example plan_with_model < cases.jsonl

use std::io::{self, BufRead, Write};
use std::time::Duration;

use clipy_local_moments::{plan_with_provider, Input, ProviderConfig};
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    input: Input,
    base_url: String,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    let stdin = io::stdin();
    let mut out = io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let answer = match serde_json::from_str::<Case>(&line) {
            Ok(case) => {
                let mut config =
                    ProviderConfig::new(case.base_url, "test/model").with_api_key("test-key");
                config.retry_delays = vec![Duration::ZERO, Duration::ZERO];
                match plan_with_provider(&case.input, &config).await {
                    Ok(plan) => json!({ "planner": plan.planner, "moments": plan.moments }),
                    Err(error) => json!({ "error": error.to_string() }),
                }
            }
            Err(error) => json!({ "error": error.to_string() }),
        };
        writeln!(out, "{answer}")?;
        out.flush()?;
    }
    Ok(())
}
