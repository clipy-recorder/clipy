//! Parity with the TypeScript planner: every golden file written by
//! `packages/moments/scripts/make-golden.mjs` is reproduced exactly
//! (moments, order, reasons, frame times, coordinates to 1e-6, and for the
//! model cases the request body byte for byte).

mod common;

use std::fs;
use std::path::PathBuf;

use clipy_local_moments::{
    plan_rules, plan_with_provider, Input, MomentSource, Planner, ProviderConfig, TranscriptSegment,
};
use serde_json::{json, Value};

fn golden_files() -> Vec<(String, Value)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("golden");
    let mut files: Vec<PathBuf> = fs::read_dir(&dir)
        .expect("tests/golden exists")
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    files.sort();
    assert!(
        files.len() >= 9,
        "expected the golden files, found {}",
        files.len()
    );
    files
        .into_iter()
        .map(|p| {
            let name = p.file_stem().unwrap().to_string_lossy().to_string();
            let value = serde_json::from_str(&fs::read_to_string(&p).unwrap()).unwrap();
            (name, value)
        })
        .collect()
}

/// Equal JSON, with numbers compared to 1e-6.
fn assert_same(case: &str, path: &str, got: &Value, want: &Value) {
    match (got, want) {
        (Value::Number(a), Value::Number(b)) => {
            let (a, b) = (a.as_f64().unwrap(), b.as_f64().unwrap());
            assert!((a - b).abs() <= 1e-6, "{case}: {path}: got {a}, want {b}");
        }
        (Value::Array(a), Value::Array(b)) => {
            assert_eq!(
                a.len(),
                b.len(),
                "{case}: {path}: length differs\ngot  {got}\nwant {want}"
            );
            for (i, (x, y)) in a.iter().zip(b).enumerate() {
                assert_same(case, &format!("{path}[{i}]"), x, y);
            }
        }
        (Value::Object(a), Value::Object(b)) => {
            let mut ka: Vec<&String> = a.keys().collect();
            let mut kb: Vec<&String> = b.keys().collect();
            ka.sort();
            kb.sort();
            assert_eq!(
                ka, kb,
                "{case}: {path}: keys differ\ngot  {got}\nwant {want}"
            );
            for k in ka {
                assert_same(case, &format!("{path}.{k}"), &a[k], &b[k]);
            }
        }
        _ => assert_eq!(got, want, "{case}: {path}"),
    }
}

fn input_of(golden: &Value) -> Input {
    serde_json::from_value(golden["input"].clone()).expect("golden input deserializes")
}

#[test]
fn rules_match_the_typescript_planner() {
    for (name, golden) in golden_files() {
        let plan = plan_rules(&input_of(&golden));
        assert_eq!(plan.planner, Planner::Rules, "{name}");
        let got = serde_json::to_value(&plan.moments).unwrap();
        assert_same(&name, "rules.moments", &got, &golden["rules"]["moments"]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn spoken_cues_match_the_typescript_planner() {
    let mut cases = 0;
    for (name, golden) in golden_files() {
        let Some(model) = golden.get("model") else {
            continue;
        };
        cases += 1;
        let reply = model["reply"].as_str().unwrap().to_string();
        let server = common::serve(move |_| common::Reply::completion(&reply)).await;
        let config =
            ProviderConfig::new(server.base_url.clone(), "test/model").with_api_key("test-key");
        let plan = plan_with_provider(&input_of(&golden), &config)
            .await
            .unwrap_or_else(|e| panic!("{name}: {e}"));

        let want_planner = model["planner"].as_str().unwrap();
        assert_eq!(
            serde_json::to_value(plan.planner).unwrap(),
            want_planner,
            "{name}"
        );
        let got = serde_json::to_value(&plan.moments).unwrap();
        assert_same(&name, "model.moments", &got, &model["moments"]);

        let requests = server.requests();
        let want = &model["request"];
        assert_eq!(
            requests.len() as u64,
            want["requests"].as_u64().unwrap(),
            "{name}: request count"
        );
        if let Some(seen) = requests.first() {
            assert_eq!(seen.method, "POST", "{name}");
            assert_eq!(seen.path, want["path"].as_str().unwrap(), "{name}");
            assert_eq!(
                seen.header("authorization"),
                want["authorization"].as_str(),
                "{name}"
            );
            assert_eq!(
                seen.header("content-type"),
                Some("application/json"),
                "{name}"
            );
            let want_body = want["body"].as_str().unwrap();
            if seen.body != want_body {
                let at = seen
                    .body
                    .bytes()
                    .zip(want_body.bytes())
                    .position(|(a, b)| a != b)
                    .unwrap_or(0);
                let from = at.saturating_sub(80);
                panic!(
                    "{name}: request body differs at byte {at}\ngot  ...{}\nwant ...{}",
                    seen.body
                        .get(from..(at + 80).min(seen.body.len()))
                        .unwrap_or(""),
                    want_body
                        .get(from..(at + 80).min(want_body.len()))
                        .unwrap_or("")
                );
            }
        }
    }
    assert!(cases >= 6, "expected model cases, found {cases}");
}

#[test]
fn moving_capture_timeline_changes_coordinates() {
    let golden = golden_files()
        .into_iter()
        .find(|(n, _)| n == "moving-timeline")
        .unwrap()
        .1;
    let with_timeline = plan_rules(&input_of(&golden));
    let mut input = input_of(&golden);
    input.capture_timeline.clear();
    let without = plan_rules(&input);
    assert_ne!(with_timeline.moments, without.moments);
}

#[tokio::test]
async fn flare_uses_the_pointer_position_at_the_screenshot() {
    let server = common::serve(|_| {
        common::Reply::completion(
            r#"{"moments":[{"timestamp_ms":1900,"reason":"Highlights the item."}]}"#,
        )
    })
    .await;
    let config = ProviderConfig::new(server.base_url.clone(), "test/model");
    for later_x in [180, 240] {
        let mut input: Input = serde_json::from_value(json!({
            "durationMs": 4000,
            "capture": { "x": 0, "y": 0, "width": 200, "height": 200 },
            "interactions": [
                { "kind": "move", "time_ms": 0, "x": 40, "y": 40 },
                { "kind": "key_down", "time_ms": 500, "key_code": 59 },
                { "kind": "move", "time_ms": 2990, "x": later_x, "y": 40 },
                { "kind": "key_up", "time_ms": 3000, "key_code": 59 },
            ],
        }))
        .unwrap();
        let rules = plan_rules(&input);
        input.transcript.push(TranscriptSegment {
            start_ms: 1500.0,
            end_ms: 2300.0,
            text: "Look here.".into(),
        });
        let spoken = plan_with_provider(&input, &config).await.unwrap();
        assert_eq!(spoken.planner, Planner::RulesAndModel);

        for (plan, timestamp_ms) in [(rules, 620), (spoken, 1900)] {
            let flare = plan
                .moments
                .iter()
                .find(|moment| moment.source == MomentSource::Flare)
                .expect("the pointer at the frame is inside the capture");
            assert_eq!(flare.timestamp_ms, timestamp_ms);
            assert_eq!(flare.frame_at_ms, 2880);
            assert_eq!((flare.x, flare.y), (Some(0.2), Some(0.2)));
        }

        input.interactions.remove(0);
        assert!(plan_rules(&input)
            .moments
            .iter()
            .all(|moment| moment.source != MomentSource::Flare));
    }
}
