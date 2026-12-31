//! What the person teaches Do with their own words: "remember, my mail means
//! Gmail". The engine says what is a lesson (`clipy_local_act::lesson`); this
//! keeps it with the other settings on this computer and says so on a card.
//!
//! Only words that the person said to the Do key or typed into the box come
//! here, and the list in Settings, Do. Never a run's: not what a model writes,
//! not what is on the screen, and not an agent's task.

use std::time::{Duration, Instant};

use clipy_local_act::{Lesson, NotTaught, Taught};
use parking_lot::Mutex;
use tauri::AppHandle;

use super::overlay::{self, Card, Phase, Ui};
use super::settings;
use crate::i18n::{t, t_with};

/// What "forget that" takes back.
static LAST: Mutex<Option<(Taught, Instant)>> = parking_lot::const_mutex(None);
const FORGET_THAT_FOR: Duration = Duration::from_secs(5 * 60);

/// The beta has it first.
pub(super) fn on(app: &AppHandle) -> bool {
    settings::ready_by_default(app) && !super::made_up()
}

/// What the list in Settings shows. None: there is none.
pub(super) fn listed(app: &AppHandle, taught: Vec<Taught>) -> Option<Vec<Taught>> {
    (on(app) || !taught.is_empty()).then_some(taught)
}

/// What came of a lesson.
struct Answer {
    text: String,
    learned: bool,
}

fn answer(key: &str, values: &[(&str, &str)]) -> Answer {
    Answer {
        text: t_with(&format!("doTeach.{key}"), values),
        learned: true,
    }
}

fn why_not(why: NotTaught) -> String {
    t(match why {
        NotTaught::Empty => "doTeach.empty",
        NotTaught::Secret => "doTeach.secret",
        NotTaught::Stop => "doTeach.stop",
        NotTaught::Full => "doTeach.full",
    })
}

fn learn(app: &AppHandle, new: Taught) -> Result<Taught, String> {
    let mut kept = Taught::default();
    super::change_settings(app, |stored| {
        kept = clipy_local_act::teach(&mut stored.taught, new).map_err(why_not)?;
        Ok(())
    })?;
    // Never the words: this file can be sent with a problem report.
    tracing::info!("Do: the person taught it something");
    Ok(kept)
}

/// None: nothing like it was taught.
fn forget(app: &AppHandle, what: &str) -> Option<Taught> {
    let mut gone = None;
    let saved = super::change_settings(app, |stored| {
        gone = clipy_local_act::forget(&mut stored.taught, what);
        gone.as_ref().map(|_| ()).ok_or_else(String::new)
    });
    saved.ok()?;
    gone
}

fn name(taught: &Taught) -> &str {
    if taught.said.is_empty() {
        &taught.means
    } else {
        &taught.said
    }
}

/// None: the words are a task.
fn take(app: &AppHandle, words: &str) -> Option<Answer> {
    match clipy_local_act::lesson(words)? {
        Lesson::Learn(new) => Some(match learn(app, new) {
            Ok(kept) => {
                *LAST.lock() = Some((kept.clone(), Instant::now()));
                saved(&kept)
            }
            Err(text) => Answer { text, learned: false },
        }),
        // A button can be called that too: then it is a task.
        Lesson::Forget(what) => forget(app, &what).map(|gone| answer("forgot", &[("what", name(&gone))])),
        Lesson::ForgetLast => {
            let (last, at) = LAST.lock().take()?;
            if at.elapsed() > FORGET_THAT_FOR {
                return None;
            }
            let gone = forget(app, name(&last))?;
            Some(answer("forgot", &[("what", name(&gone))]))
        }
        Lesson::Recall if settings::load(app).taught.is_empty() => Some(answer("nothing", &[])),
        Lesson::Recall => {
            let handle = app.clone();
            tauri::async_runtime::spawn(async move {
                let _ = super::act_open_settings(handle).await;
            });
            Some(answer("listed", &[]))
        }
    }
}

fn saved(kept: &Taught) -> Answer {
    if kept.said.is_empty() {
        answer("savedNote", &[("means", &kept.means)])
    } else {
        answer("saved", &[("said", &kept.said), ("means", &kept.means)])
    }
}

/// Words that the person said or typed for a new task. True: they taught
/// something, or asked about it, and the card says what came of it.
pub(super) fn heard(app: &AppHandle, words: &str) -> bool {
    if !on(app) {
        return false;
    }
    let Some(answer) = take(app, words) else {
        return false;
    };
    super::drop_prepared();
    let card = Card::Ended {
        how: if answer.learned { "taught" } else { "notTaught" },
        summary: answer.text,
        steps: Vec::new(),
        recording: false,
        guide: false,
        note: None,
        again_at_ms: None,
        saving: super::saved::Saving::No,
        finish: false,
    };
    let ui = Ui {
        phase: if answer.learned { Phase::Done } else { Phase::Stopped },
        task: words.trim().to_string(),
        card: Some(card),
        ..Ui::default()
    };
    overlay::set(app, Some(ui));
    // Do mode goes on listening.
    crate::do_mode::task_begins();
    crate::do_mode::task_over(answer.learned);
    true
}

/// The same for words to a run that is at work, which gets them as well: they
/// may be about what it does right now. Only a phrase and its meaning counts
/// here, since "remember that it has to be blue" is about the task.
pub(super) fn heard_by_a_run(app: &AppHandle, words: &str) {
    if !on(app) {
        return;
    }
    if let Some(Lesson::Learn(new)) = clipy_local_act::lesson(words) {
        if !new.said.is_empty() {
            let _ = learn(app, new);
        }
    }
}

// ---------- The list in Settings ----------

#[tauri::command]
pub async fn act_teach(app: AppHandle, taught: Taught) -> Result<super::ActSettingsDto, String> {
    if super::running() {
        return Err(t("errors.doRunning"));
    }
    learn(&app, taught)?;
    Ok(super::dto(&app))
}

#[tauri::command]
pub async fn act_forget(app: AppHandle, taught: Taught) -> Result<super::ActSettingsDto, String> {
    if super::running() {
        return Err(t("errors.doRunning"));
    }
    super::change_settings(&app, |stored| {
        stored.taught.retain(|old| *old != taught);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_says_what_it_keeps() {
        let phrase = Taught {
            said: "my mail".into(),
            means: "Gmail".into(),
        };
        let note = Taught {
            said: String::new(),
            means: "I use Brave".into(),
        };
        let text = saved(&phrase).text;
        assert!(text.contains("my mail") && text.contains("Gmail") && !text.contains('{'), "{text}");
        let text = saved(&note).text;
        assert!(text.contains("I use Brave") && !text.contains('{'), "{text}");
        assert_eq!((name(&phrase), name(&note)), ("my mail", "I use Brave"));
        for why in [NotTaught::Empty, NotTaught::Secret, NotTaught::Stop, NotTaught::Full] {
            assert!(!why_not(why).contains("doTeach"), "{why:?} has no words");
        }
    }
}
