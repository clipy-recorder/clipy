//! Settings migrations: how an update changes a setting the user already
//! has (since 1.1.103).
//!
//! A stored setting always wins over the app's defaults; the defaults only
//! answer for a key that was never saved. Sometimes an update has to change
//! a stored value anyway, such as moving a slow PC's transcription to Clipy
//! cloud. That is a migration: an entry in [`MIGRATIONS`] with an id higher
//! than the last, the version that ships it and the keys it overrides.
//!
//! At launch, before anything reads the settings, [`run`] applies every
//! migration newer than `settings_migrations_applied` once, writes the
//! highest id it evaluated and the app version that ran them
//! (`settings_app_version`), and saves. A migration runs once per install:
//! a setting the user changes after it is honoured from then on. One that
//! does not apply to this computer (a fast PC) is still marked done, so it
//! never fires later. A failed save runs the same migrations again on the
//! next launch, with the same result.
//!
//! Keys and ids are logged, never values.

use serde_json::Value;
use tauri::{AppHandle, Runtime};
use tauri_plugin_store::StoreExt;

use crate::commands::SETTINGS_STORE;

/// The highest migration id applied on this install.
const APPLIED_KEY: &str = "settings_migrations_applied";
/// The app version that last ran the migrations.
const VERSION_KEY: &str = "settings_app_version";

/// What a migration may depend on.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Machine {
    /// The official app (Clipy Local has no Clipy cloud).
    official: bool,
    /// A Windows or Linux PC too slow for speech on its CPU
    /// (`transcription_choice::low_end`). Always false on the Mac.
    low_end_pc: bool,
}

struct Migration {
    id: u32,
    /// The release that ships it, for the record.
    #[allow(dead_code)]
    since: &'static str,
    /// The settings it writes on this computer; empty when it does not
    /// apply here.
    overrides: fn(&Machine) -> Vec<(&'static str, Value)>,
}

/// Every migration, ids strictly increasing. Never reuse or renumber an id:
/// installs remember the highest one they ran.
const MIGRATIONS: &[Migration] = &[Migration {
    id: 1,
    since: "1.1.103",
    overrides: low_end_pc_transcribes_with_clipy_cloud,
}];

/// 1: a lower-spec Windows or Linux PC transcribes with Clipy cloud, even
/// where "On this PC" was chosen before. A model on
/// such a PC held hundreds of MB and took seconds of its CPU for each
/// dictation. "Your own key" is a separate setting and is not touched; the
/// model stays as the fallback.
fn low_end_pc_transcribes_with_clipy_cloud(machine: &Machine) -> Vec<(&'static str, Value)> {
    if machine.official && machine.low_end_pc {
        vec![("clipy_transcription", Value::Bool(true))]
    } else {
        Vec::new()
    }
}

#[derive(Debug, PartialEq)]
struct Write {
    migration: u32,
    key: &'static str,
    value: Value,
}

#[derive(Debug, PartialEq)]
struct Plan {
    writes: Vec<Write>,
    /// The highest id evaluated, to store.
    applied: u32,
}

/// The writes for the migrations newer than `applied`. A key that already
/// holds the value is not written again.
fn plan(
    applied: u32,
    machine: &Machine,
    stored: impl Fn(&str) -> Option<Value>,
    migrations: &[Migration],
) -> Plan {
    let mut writes = Vec::new();
    let mut highest = applied;
    for migration in migrations.iter().filter(|m| m.id > applied) {
        for (key, value) in (migration.overrides)(machine) {
            if stored(key).as_ref() != Some(&value) {
                writes.push(Write { migration: migration.id, key, value });
            }
        }
        highest = highest.max(migration.id);
    }
    Plan { writes, applied: highest }
}

fn machine() -> Machine {
    Machine {
        official: false,
        low_end_pc: low_end_pc(),
    }
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn low_end_pc() -> bool {
    crate::transcription_models::pc::low_end()
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn low_end_pc() -> bool {
    false
}

/// Applies the pending migrations. Call once, at the start of setup.
pub(crate) fn run<R: Runtime>(app: &AppHandle<R>) {
    let Ok(store) = app.store(SETTINGS_STORE) else {
        tracing::warn!("settings migrations skipped: the settings file did not open");
        return;
    };
    let applied = store
        .get(APPLIED_KEY)
        .and_then(|value| value.as_u64())
        .map_or(0, |id| u32::try_from(id).unwrap_or(u32::MAX));
    let version = app.package_info().version.to_string();
    let ran_by = store
        .get(VERSION_KEY)
        .and_then(|value| value.as_str().map(str::to_owned));
    let plan = plan(applied, &machine(), |key| store.get(key), MIGRATIONS);
    if plan.writes.is_empty() && plan.applied == applied && ran_by.as_deref() == Some(version.as_str()) {
        return;
    }
    for write in &plan.writes {
        store.set(write.key, write.value.clone());
        tracing::info!(
            migration = write.migration,
            key = write.key,
            "settings migration overrode a stored setting"
        );
    }
    store.set(APPLIED_KEY, plan.applied);
    store.set(VERSION_KEY, version);
    if let Err(error) = store.save() {
        tracing::warn!("settings migrations were not saved and run again next launch: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SLOW: Machine = Machine { official: true, low_end_pc: true };
    const FAST: Machine = Machine { official: true, low_end_pc: false };

    fn nothing(_: &str) -> Option<Value> {
        None
    }

    #[test]
    fn ids_only_go_up() {
        assert!(MIGRATIONS.windows(2).all(|pair| pair[0].id < pair[1].id));
        assert!(MIGRATIONS.iter().all(|m| m.id > 0));
    }

    #[test]
    fn a_slow_pc_is_moved_to_clipy_cloud_even_after_choosing_this_pc() {
        let chose_this_pc = |key: &str| (key == "clipy_transcription").then_some(Value::Bool(false));
        let plan = plan(0, &SLOW, chose_this_pc, MIGRATIONS);
        assert_eq!(
            plan.writes,
            vec![Write { migration: 1, key: "clipy_transcription", value: Value::Bool(true) }]
        );
        assert_eq!(plan.applied, 1);
    }

    #[test]
    fn a_fast_pc_keeps_its_choice_and_never_gets_the_migration_later() {
        let plan = plan(0, &FAST, nothing, MIGRATIONS);
        assert!(plan.writes.is_empty());
        assert_eq!(plan.applied, 1);
    }

    #[test]
    fn a_migration_runs_once_so_a_later_choice_is_honoured() {
        let chose_this_pc_again = |_: &str| Some(Value::Bool(false));
        let plan = plan(1, &SLOW, chose_this_pc_again, MIGRATIONS);
        assert!(plan.writes.is_empty());
        assert_eq!(plan.applied, 1);
    }

    #[test]
    fn a_value_already_stored_is_not_written_again() {
        let on = |_: &str| Some(Value::Bool(true));
        assert!(plan(0, &SLOW, on, MIGRATIONS).writes.is_empty());
    }

    #[test]
    fn clipy_local_is_never_moved_to_the_cloud() {
        let local = Machine { official: false, low_end_pc: true };
        assert!(plan(0, &local, nothing, MIGRATIONS).writes.is_empty());
    }
}
