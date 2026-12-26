//! The second model of a run, for when the first one's plan is used up: what
//! is known about a limit, and for how long.

use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::config::PlannerConfig;

/// When nobody said how long a limit lasts.
const UNKNOWN: Duration = Duration::from_secs(15 * 60);
/// A limit can be lifted before its time. Asking again costs a second or two.
const LONGEST: Duration = Duration::from_secs(60 * 60);

struct UsedUp {
    planner: String,
    until: Option<SystemTime>,
    forget: SystemTime,
}

/// In memory only: a new start of the app asks again.
static USED_UP: Mutex<Vec<UsedUp>> = Mutex::new(Vec::new());

fn list() -> std::sync::MutexGuard<'static, Vec<UsedUp>> {
    USED_UP.lock().unwrap_or_else(|p| p.into_inner())
}

/// None: too late or not a limit that is worth keeping.
fn forget(until: Option<SystemTime>, now: SystemTime) -> Option<SystemTime> {
    let left = match until {
        Some(until) => until.duration_since(now).ok()?.min(LONGEST),
        None => UNKNOWN,
    };
    now.checked_add(left)
}

/// The two command line tools take seconds to find out that a plan is used
/// up. An endpoint says so at once, so it is asked every time.
pub(crate) fn remember(planner: &PlannerConfig, until: Option<SystemTime>) {
    let plan = matches!(
        planner,
        PlannerConfig::ClaudeCli { .. } | PlannerConfig::CodexCli { .. }
    );
    let Some(forget) = forget(until, SystemTime::now()).filter(|_| plan) else {
        return;
    };
    let planner = format!("{planner:?}");
    let mut list = list();
    list.retain(|u| u.planner != planner);
    list.push(UsedUp {
        planner,
        until,
        forget,
    });
}

/// Is it known to be at its limit? Then with the time it is free again, where
/// that was said.
pub(crate) fn used_up(planner: &PlannerConfig) -> Option<Option<SystemTime>> {
    let now = SystemTime::now();
    let mut list = list();
    list.retain(|u| u.forget > now);
    let planner = format!("{planner:?}");
    list.iter().find(|u| u.planner == planner).map(|u| u.until)
}

/// What a person calls it.
pub(crate) fn name(planner: &PlannerConfig) -> String {
    match planner {
        PlannerConfig::ClaudeCli { .. } => "Claude".into(),
        PlannerConfig::CodexCli { .. } => "Codex".into(),
        PlannerConfig::OpenAi { provider, .. } => provider.model.clone(),
        PlannerConfig::Anthropic(config) => config.model.clone(),
        _ => "The model".into(),
    }
}

pub(crate) fn unix_ms(time: SystemTime) -> Option<i64> {
    let since = time.duration_since(UNIX_EPOCH).ok()?;
    i64::try_from(since.as_millis()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codex(model: &str) -> PlannerConfig {
        PlannerConfig::CodexCli {
            path: None,
            model: Some(model.into()),
        }
    }

    #[test]
    fn a_limit_is_known_for_a_while() {
        let now = SystemTime::now();
        let hours = |n: u64| now + Duration::from_secs(n * 60 * 60);
        assert_eq!(forget(None, now), Some(now + UNKNOWN));
        let soon = now + Duration::from_secs(60);
        assert_eq!(forget(Some(soon), now), Some(soon));
        assert_eq!(forget(Some(hours(90)), now), Some(hours(1)));
        assert_eq!(forget(Some(now - UNKNOWN), now), None);
    }

    #[test]
    fn a_limit_belongs_to_the_plan_that_has_it() {
        let until = SystemTime::now() + Duration::from_secs(600);
        remember(&codex("one"), Some(until));
        assert_eq!(used_up(&codex("one")), Some(Some(until)));
        assert_eq!(used_up(&codex("two")), None);
        // Over already.
        remember(&codex("two"), Some(UNIX_EPOCH));
        assert_eq!(used_up(&codex("two")), None);
        let script = PlannerConfig::Scripted(vec!["done".into()]);
        remember(&script, None);
        assert_eq!(used_up(&script), None);
    }
}
