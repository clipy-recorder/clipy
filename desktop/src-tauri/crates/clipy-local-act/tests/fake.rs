//! `cargo test --features fake`: the made-up run a user interface is built on.
#![cfg(feature = "fake")]

use std::time::Duration;

use clipy_local_act::{start, ActConfig, ActEvent, Mode, Outcome, PlannerConfig, StepStatus};

fn config(mode: Mode) -> ActConfig {
    ActConfig::new(mode, PlannerConfig::Fake)
}

#[tokio::test]
async fn a_run_asks_then_finishes() {
    let (handle, mut events) = start("Add Ada".into(), config(Mode::Background));
    let mut seen = Vec::new();
    while let Some(event) = events.recv().await {
        if let ActEvent::Confirm { id, .. } = &event {
            assert!(handle.answer(id, true));
            assert!(!handle.answer(id, true), "answered once");
        }
        seen.push(event);
    }
    assert!(matches!(seen[0], ActEvent::Started { .. }));
    assert!(matches!(
        seen.last(),
        Some(ActEvent::Finished {
            outcome: Outcome::Done,
            steps: 3,
            ..
        })
    ));
    let json = serde_json::to_value(&seen[0]).unwrap();
    assert_eq!(json["type"], "started");
    assert_eq!(json["runId"], "fake-run");
}

#[tokio::test]
async fn stop_and_drop_end_it_at_once() {
    for by_drop in [false, true] {
        let (handle, mut events) = start("x".into(), config(Mode::Background));
        assert!(events.recv().await.is_some());
        let at = std::time::Instant::now();
        if by_drop {
            drop(handle);
        } else {
            handle.stop();
        }
        let mut last = None;
        while let Some(e) = events.recv().await {
            last = Some(e);
        }
        assert!(at.elapsed() < Duration::from_millis(300));
        assert!(matches!(
            last,
            Some(ActEvent::Finished {
                outcome: Outcome::Stopped,
                ..
            })
        ));
    }
}

#[tokio::test]
async fn guide_draws_and_waits() {
    let (handle, mut events) = start("x".into(), config(Mode::Guide));
    let mut overlays = 0;
    while let Some(event) = events.recv().await {
        match event {
            ActEvent::Overlay { .. } => overlays += 1,
            ActEvent::Step {
                status: StepStatus::Waiting,
                ..
            } => handle.resume(),
            _ => {}
        }
    }
    assert!(overlays >= 4);
}
