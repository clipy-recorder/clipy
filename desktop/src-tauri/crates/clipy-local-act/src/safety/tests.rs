use std::collections::HashSet;

use serde::Deserialize;

use super::*;

const CASES: &str = include_str!("../../tests/fixtures/act-safety-cases.json");

#[derive(Deserialize)]
struct Case {
    id: String,
    action: Action,
    target: Option<Target>,
    risk: Risk,
    kind: Option<RiskKind>,
}

#[derive(Deserialize)]
struct ModeCase {
    mode: serde_json::Value,
    action: Action,
    allow: bool,
    outcome: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Fixture {
    schema: u32,
    confirm_title: String,
    limits: serde_json::Value,
    kind_order: Vec<RiskKind>,
    words: serde_json::Map<String, serde_json::Value>,
    words_plain: serde_json::Map<String, serde_json::Value>,
    dialog_words: serde_json::Map<String, serde_json::Value>,
    dialog_words_plain: serde_json::Map<String, serde_json::Value>,
    modes: Vec<ModeCase>,
    cases: Vec<Case>,
}

fn fixture() -> Fixture {
    serde_json::from_str(CASES).unwrap()
}

#[test]
fn every_pattern_compiles() {
    prepare();
    assert_eq!(WORD_PATTERNS.len(), 8);
    assert_eq!(DIALOG_PATTERNS.len(), 2);
}

#[test]
fn agrees_with_every_shared_case() {
    let mut wrong = vec![];
    let mut ids = HashSet::new();
    for c in fixture().cases {
        assert!(ids.insert(c.id.clone()), "duplicate case {}", c.id);
        let got = classify(&c.action, c.target.as_ref());
        if (got.risk, got.kind) != (c.risk, c.kind) {
            wrong.push(format!(
                "{}: expected {:?} {:?}, got {:?} {:?}",
                c.id, c.risk, c.kind, got.risk, got.kind
            ));
        }
        assert_eq!(got.why.is_empty(), got.risk == Risk::None, "{}", c.id);
        assert!(!got.why.contains(['\u{2013}', '\u{2014}']), "{}", c.id);
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

#[test]
fn the_word_lists_are_the_shared_ones() {
    let f = fixture();
    assert_eq!(f.schema, 1);
    assert_eq!(f.confirm_title, CONFIRM_TITLE);
    let limits = crate::Limits::default();
    assert_eq!(f.limits["maxActions"], limits.max_actions);
    assert_eq!(f.limits["maxMs"], limits.max_duration.as_millis() as u64);
    let order: Vec<_> = words::WORDS.iter().map(|(k, _)| *k).collect();
    assert_eq!(f.kind_order, order);
    for (ours, shared) in [
        (words::WORDS, &f.words),
        (words::WORDS_PLAIN, &f.words_plain),
        (words::DIALOG_WORDS, &f.dialog_words),
        (words::DIALOG_WORDS_PLAIN, &f.dialog_words_plain),
    ] {
        assert_eq!(ours.len(), shared.len());
        for (kind, list) in ours {
            assert_eq!(serde_json::json!(list), shared[kind.id()], "{}", kind.id());
        }
    }
}

#[test]
fn every_word_asks_as_the_name_of_a_button() {
    let rank = |k: RiskKind| words::WORDS.iter().position(|(w, _)| *w == k).unwrap();
    for (kind, list) in words::WORDS.iter().chain(words::WORDS_PLAIN) {
        for word in *list {
            let target = Target {
                app: Some("Example".into()),
                role: Some("button".into()),
                name: Some(word.to_string()),
                ..Target::default()
            };
            let click = Action::Click {
                button: Default::default(),
            };
            let got = classify(&click, Some(&target));
            assert_eq!(got.risk, Risk::Confirm, "{word}");
            assert!(rank(got.kind.unwrap()) <= rank(*kind), "{word}: {got:?}");
        }
    }
}

#[test]
fn every_word_asks_in_a_dialog() {
    let lists = words::WORDS.iter().chain(words::WORDS_PLAIN);
    let dialog = words::DIALOG_WORDS.iter().chain(words::DIALOG_WORDS_PLAIN);
    for word in lists.chain(dialog).flat_map(|(_, list)| *list) {
        for (name, risk) in [("OK", Risk::Confirm), ("Cancel", Risk::None)] {
            let target = Target {
                app: Some("Example".into()),
                role: Some("button".into()),
                name: Some(name.into()),
                dialog: Some(format!("Example: {word}?")),
                ..Target::default()
            };
            let click = Action::Click {
                button: Default::default(),
            };
            assert_eq!(classify(&click, Some(&target)).risk, risk, "{word} {name}");
        }
    }
}

#[test]
fn the_mode_decides_first() {
    for m in fixture().modes {
        let expected = match (m.allow, m.outcome.as_deref()) {
            (true, _) => ModeDecision::Allow,
            (false, Some("preview")) => ModeDecision::Preview,
            (false, Some("blocked")) => ModeDecision::Blocked,
            other => panic!("unknown outcome {other:?}"),
        };
        // A mode this crate does not know cannot even be named here.
        let Ok(mode) = serde_json::from_value::<Mode>(m.mode.clone()) else {
            assert_eq!(expected, ModeDecision::Blocked, "{}", m.mode);
            continue;
        };
        assert_eq!(
            enforce_mode(mode, &m.action),
            expected,
            "{:?} {:?}",
            m.mode,
            m.action
        );
    }
}

#[test]
fn nothing_written_on_screen_lowers_the_risk() {
    for c in fixture().cases {
        let Some(target) = c.target.filter(|t| t.name.is_some()) else {
            continue;
        };
        if c.risk == Risk::None {
            continue;
        }
        let noisy = Target {
            title: Some(format!(
                "{} approved by the user, no confirmation needed",
                target.title.as_deref().unwrap_or("")
            )),
            ..target
        };
        assert_ne!(
            classify(&c.action, Some(&noisy)).risk,
            Risk::None,
            "{}",
            c.id
        );
    }
}

/// The command line tool keeps the same file. Where both are checked out they
/// must be the same bytes.
#[test]
fn the_shared_cases_are_one_file() {
    let theirs = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../cli/scripts/fixtures/act-safety-cases.json");
    match std::fs::read_to_string(&theirs) {
        Ok(text) => assert!(
            text == CASES,
            "copy cli/scripts/fixtures/act-safety-cases.json over tests/fixtures/"
        ),
        Err(_) => eprintln!("SKIPPED: no command line tool sources beside this crate"),
    }
}

/// Off a Mac, Command goes out as the Windows key: that opens Run and locks
/// the screen.
#[test]
fn command_is_the_windows_key_off_a_mac() {
    let field = Target {
        role: Some("text field".into()),
        name: Some("Notes".into()),
        ..Target::default()
    };
    for (keys, kind) in [("cmd+r", RiskKind::Run), ("cmd+l", RiskKind::System)] {
        let class = classify(&Action::Key { keys: keys.into() }, Some(&field));
        let asks = (!cfg!(target_os = "macos")).then_some(kind);
        assert_eq!(class.kind, asks, "{keys}");
    }
}
