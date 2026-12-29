//! Saved tasks: what Do did once, done again with a click or by saying its
//! name. No AI decides anything then, so nothing has to be agreed to first.
//! Every rule of a run holds all the same (`super::launch`): the stop key, one
//! run at a time, and a question before anything that needs a yes.
//!
//! The tasks are small files on this computer only (`clipy_local_act`'s
//! `SavedTasks`). Naming one, and giving a text that is asked for each time,
//! happens in a small window that can take the keyboard, which the card of a
//! run never does.

use clipy_local_act::{Before, Draft, SaveError, SavedTask, SavedTasks, Unsaveable};

use super::*;

const WINDOW: &str = "act-task";
const EVENT_FORM: &str = "act-task-form";
const WIDTH: f64 = 480.0;
/// The window with a name, or with a title only, and what each text takes
/// there.
const SAVE_HEIGHTS: (f64, f64) = (196.0, 102.0);
const FILL_HEIGHTS: (f64, f64) = (152.0, 72.0);
/// More than these scroll.
const TEXTS_SHOWN: usize = 4;
pub(super) const STATEMENT: &str = "No AI was used: Clipy repeated the steps of a task saved on this computer, so nothing about the windows it worked in was sent to a model.";

/// What the last run did, until the next one ends. Only in memory, and it
/// has no typed text in it.
static DRAFT: Mutex<Option<Draft>> = parking_lot::const_mutex(None);
/// The saved task that stopped at a step, for "Finish with AI".
static REST: Mutex<Option<Rest>> = parking_lot::const_mutex(None);
static FORM: Mutex<Option<Form>> = parking_lot::const_mutex(None);
/// The app in front when the window opened.
static BEHIND: Mutex<Option<PasteTarget>> = parking_lot::const_mutex(None);

/// A saved task while it is done.
#[derive(Clone)]
pub(super) struct Repeating {
    task: SavedTask,
    /// Given for this time only.
    texts: Vec<String>,
}

#[derive(Clone)]
struct Rest {
    of: Repeating,
    done: Vec<String>,
    why: String,
}

/// What the small window shows.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Form {
    Save { name: String, texts: Vec<FormText> },
    /// The texts a task asks for each time.
    Fill { id: String, name: String, fields: Vec<String> },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FormText {
    field: String,
    text: String,
    /// It may not be kept.
    secret: bool,
}

fn tasks(app: &AppHandle) -> Option<SavedTasks> {
    let dir = app.path().app_data_dir().ok()?;
    Some(SavedTasks::new(dir.join("saved-tasks")))
}

fn all(app: &AppHandle) -> Vec<SavedTask> {
    tasks(app).map(|tasks| tasks.list()).unwrap_or_default()
}

/// Can one be started now, whatever is still missing for a task with an AI?
pub(super) fn may_run(app: &AppHandle) -> bool {
    check_here(app).is_ok() && !all(app).is_empty()
}

/// The saved task that these words name.
pub(super) fn named(app: &AppHandle, words: &str) -> Option<SavedTask> {
    tasks(app)?.named(words)
}

/// Can the words so far still turn into the name of one?
pub(super) fn may_be_named(app: &AppHandle, words: &str) -> bool {
    tasks(app).is_some_and(|tasks| tasks.may_be_named(words))
}

/// "Start over as a new user".
pub(crate) fn forget(app: &AppHandle) -> bool {
    *DRAFT.lock() = None;
    *REST.lock() = None;
    *FORM.lock() = None;
    tasks(app).is_none_or(|tasks| tasks.delete_all().is_ok())
}

/// Starts it, or asks for its texts first.
pub(super) async fn run(app: &AppHandle, task: SavedTask, said_at: Option<Instant>, target: Option<PasteTarget>) -> Result<(), String> {
    let fields = task.asks();
    if fields.is_empty() {
        return begin(app, Repeating { task, texts: Vec::new() }, said_at, target).await;
    }
    check_here(app)?;
    // The words are typed, so Do mode does not listen for them.
    crate::do_mode::task_over(false);
    overlay::set(app, None);
    let form = Form::Fill { id: task.id, name: task.name, fields };
    show(app, form, target)
}

async fn begin(app: &AppHandle, repeating: Repeating, said_at: Option<Instant>, target: Option<PasteTarget>) -> Result<(), String> {
    let stored = check_here(app)?;
    let mode = stored.effective_mode();
    if !mode.acts() {
        return Err(t("errors.doSavedMode"));
    }
    let mut config = base_config(&stored, clipy_local_act::PlannerConfig::Scripted(Vec::new()), target);
    config.said_at = said_at;
    let Repeating { task, texts } = repeating.clone();
    let name = task.name.clone();
    launch(app, name, mode, None, Some(repeating), move || {
        clipy_local_act::repeat(&task, texts, config).ok_or_else(|| t("errors.doSavedText"))
    })
    .await
    .map(drop)
}

/// A run got done: keep what it did until the next one, and say on its card
/// whether it can be saved.
pub(super) fn done(draft: Option<Draft>, why: Option<Unsaveable>) -> Saving {
    let saving = match (&draft, why) {
        (Some(_), _) => Saving::Offer,
        (None, Some(why)) => Saving::Cannot(why),
        (None, None) => Saving::No,
    };
    *DRAFT.lock() = draft;
    saving
}

/// Whether the card of a run that ended offers to save it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Saving {
    #[default]
    No,
    Offer,
    Cannot(Unsaveable),
}

/// A saved task stopped at a step that does not fit any more.
pub(super) fn stopped(of: &Repeating, steps: &BTreeMap<u32, StepLine>, why: &str) {
    let done = steps.values().filter(|s| s.status == StepStatus::Done);
    *REST.lock() = Some(Rest {
        of: of.clone(),
        done: done.map(|s| s.label.clone()).collect(),
        why: why.to_string(),
    });
}

/// The task for the AI that does the rest. What was done goes along as
/// something to know, apart from the person's own words.
fn rest_of(rest: &Rest) -> (String, Before) {
    let Repeating { task, texts } = &rest.of;
    // No count: an app that had to be opened first is no step of the task.
    let done = match rest.done.is_empty() {
        true => "This was tried just before, and nothing of it is done yet.",
        false => "This was begun just before, and the steps listed there are done. Look at the window and do only the rest.",
    };
    let mut words = format!("{}\n{done}", task.task);
    // Also the kept ones: they can have been changed when it was saved.
    let fills = task.fills(texts);
    if !fills.is_empty() {
        words += "\nThese texts count, also where the words above say something else:";
    }
    for (field, text) in fills {
        words += &format!("\n\"{field}\": \"{text}\"");
    }
    let before = Before {
        task: task.task.clone(),
        outcome: Some(Outcome::Lost),
        summary: rest.why.clone(),
        steps: rest.done.clone(),
    };
    (words, before)
}

fn problem(error: &SaveError) -> String {
    match error {
        SaveError::NoName => t("errors.doSavedName"),
        SaveError::NameTaken => t("errors.doSavedNameTaken"),
        SaveError::Secret => t("errors.doSavedSecret"),
        SaveError::Gone => t("errors.doSavedGone"),
        SaveError::TooMany | SaveError::Disk(_) => {
            t_with("errors.doSavedFailed", &[("reason", error.to_string().as_str())])
        }
    }
}

// ---------- The small window ----------

fn height(form: &Form) -> f64 {
    let ((bare, text), texts) = match form {
        Form::Save { texts, .. } => (SAVE_HEIGHTS, texts.len()),
        Form::Fill { fields, .. } => (FILL_HEIGHTS, fields.len()),
    };
    bare + text * texts.min(TEXTS_SHOWN) as f64
}

/// Off the main thread: it may build the window.
fn show(app: &AppHandle, form: Form, behind: Option<PasteTarget>) -> Result<(), String> {
    let size = tauri::LogicalSize::new(WIDTH, height(&form));
    *FORM.lock() = Some(form.clone());
    *BEHIND.lock() = behind;
    let window = match app.get_webview_window(WINDOW) {
        Some(window) => window,
        None => WebviewWindowBuilder::new(app, WINDOW, WebviewUrl::App("index.html#act-task".into()))
            .title(t("windowTitles.do"))
            .inner_size(size.width, size.height)
            .decorations(false)
            .transparent(true)
            .shadow(!cfg!(target_os = "windows"))
            .always_on_top(true)
            .skip_taskbar(true)
            .resizable(false)
            .accept_first_mouse(true)
            .visible(false)
            .build()
            .map_err(|e| format!("open the saved task: {e}"))?,
    };
    window.set_size(size).map_err(|e| e.to_string())?;
    let _ = window.center();
    let _ = app.emit_to(WINDOW, EVENT_FORM, &form);
    window.show().map_err(|e| e.to_string())?;
    window.set_focus().ok();
    Ok(())
}

/// Puts it away and gives the keyboard back. The app that has it now.
fn hide(app: &AppHandle) -> Option<PasteTarget> {
    *FORM.lock() = None;
    let behind = BEHIND.lock().take();
    // First: Windows only lets the app in front give the front away.
    if let Some(behind) = behind {
        crate::clipboard_history::activate_target(behind);
    }
    if let Some(window) = app.get_webview_window(WINDOW) {
        let _ = window.hide();
    }
    behind
}

#[tauri::command]
pub async fn act_task_form() -> Option<Form> {
    FORM.lock().clone()
}

#[tauri::command]
pub async fn act_task_close(app: AppHandle) {
    hide(&app);
}

/// "Save to repeat", on the card and in Settings.
#[tauri::command]
pub async fn act_task_name(app: AppHandle) -> Result<(), String> {
    let form = {
        let draft = DRAFT.lock();
        let draft = draft.as_ref().ok_or_else(|| t("errors.doSavedGone"))?;
        let texts = draft.texts.iter().map(|text| FormText {
            field: text.field.clone(),
            text: text.text.clone().unwrap_or_default(),
            secret: text.secret,
        });
        Form::Save {
            name: first_name(&draft.task),
            texts: texts.collect(),
        }
    };
    let behind = crate::clipboard_history::frontmost_target();
    show(&app, form, behind)?;
    if !running() {
        overlay::set(&app, None);
    }
    Ok(())
}

/// A name to begin with: the task, up to where a name gets too long.
fn first_name(task: &str) -> String {
    let words = task.trim().trim_end_matches(['.', '!', '?']);
    let mut name = String::new();
    for word in words.split_whitespace() {
        if !name.is_empty() && name.chars().count() + word.chars().count() >= 48 {
            break;
        }
        if !name.is_empty() {
            name.push(' ');
        }
        name += word;
    }
    name.chars().take(80).collect()
}

/// `texts`: for each text of the form, the one to keep, or null to ask for it
/// each time.
#[tauri::command]
pub async fn act_task_save(app: AppHandle, name: String, texts: Vec<Option<String>>) -> Result<(), String> {
    let gone = || t("errors.doSavedGone");
    let tasks = tasks(&app).ok_or_else(gone)?;
    let draft = DRAFT.lock().clone().ok_or_else(gone)?;
    tasks.save(&draft, &name, texts).map_err(|e| problem(&e))?;
    *DRAFT.lock() = None;
    tracing::info!("Do: a task was saved");
    hide(&app);
    let _ = app.emit(EVENT_SETTINGS, ());
    Ok(())
}

/// The texts are given: the task starts.
#[tauri::command]
pub async fn act_task_fill(app: AppHandle, texts: Vec<String>) -> Result<(), String> {
    let id = match &*FORM.lock() {
        Some(Form::Fill { id, .. }) => id.clone(),
        _ => return Err(t("errors.doSavedGone")),
    };
    let task = tasks(&app).and_then(|tasks| tasks.get(&id));
    let task = task.ok_or_else(|| t("errors.doSavedGone"))?;
    check_here(&app)?;
    let target = hide(&app);
    start(&app, begin(&app, Repeating { task, texts }, None, target)).await;
    Ok(())
}

/// Says why a run did not start: the window that asked for it is gone.
async fn start(app: &AppHandle, run: impl std::future::Future<Output = Result<(), String>>) {
    if let Err(message) = run.await {
        overlay::set(app, None);
        notify(app, &message);
    }
}

// ---------- Settings and the card ----------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedTaskDto {
    id: String,
    name: String,
    steps: usize,
    asks: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedTasksDto {
    tasks: Vec<SavedTaskDto>,
    /// The words of the last task, while it can still be saved.
    last: Option<String>,
}

#[tauri::command]
pub async fn get_saved_tasks(app: AppHandle) -> SavedTasksDto {
    let dto = |task: SavedTask| SavedTaskDto {
        steps: task.step_count(),
        asks: task.asks(),
        id: task.id,
        name: task.name,
    };
    SavedTasksDto {
        tasks: all(&app).into_iter().map(dto).collect(),
        last: DRAFT.lock().as_ref().map(|draft| draft.task.clone()),
    }
}

#[tauri::command]
pub async fn run_saved_task(app: AppHandle, id: String) -> Result<(), String> {
    let task = tasks(&app).and_then(|tasks| tasks.get(&id));
    let task = task.ok_or_else(|| t("errors.doSavedGone"))?;
    run(&app, task, None, None).await
}

#[tauri::command]
pub async fn rename_saved_task(app: AppHandle, id: String, name: String) -> Result<SavedTasksDto, String> {
    let tasks = tasks(&app).ok_or_else(|| t("errors.doSavedGone"))?;
    tasks.rename(&id, &name).map_err(|e| problem(&e))?;
    Ok(get_saved_tasks(app).await)
}

#[tauri::command]
pub async fn delete_saved_task(app: AppHandle, id: String) -> Result<SavedTasksDto, String> {
    let tasks = tasks(&app).ok_or_else(|| t("errors.doSavedGone"))?;
    tasks.delete(&id).map_err(|e| problem(&e))?;
    Ok(get_saved_tasks(app).await)
}

/// "Finish with AI": a run like any other, with the agreement it needs.
#[tauri::command]
pub async fn act_finish_with_ai(app: AppHandle) -> Result<(), String> {
    let rest = REST.lock().clone().ok_or_else(|| t("errors.doSavedGone"))?;
    if let Err(message) = check(&app) {
        if needs_setup(&app) {
            let _ = act_open_settings(app).await;
        }
        return Err(message);
    }
    let (words, before) = rest_of(&rest);
    let name = rest.of.task.name.clone();
    let target = crate::clipboard_history::frontmost_target();
    super::begin_as(&app, name, words, Vec::new(), None, target, None, false, Some(vec![before])).await?;
    *REST.lock() = None;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_task_gets_a_short_name() {
        assert_eq!(first_name(" Open the report. "), "Open the report");
        let long = first_name(&"every single word ".repeat(9));
        assert_eq!(long, "every single word every single word every single");
        assert_eq!(first_name(&"x".repeat(200)).chars().count(), 80);
    }

    #[test]
    fn the_window_has_room_for_what_it_asks() {
        let fill = |n: usize| Form::Fill {
            id: String::new(),
            name: String::new(),
            fields: vec![String::new(); n],
        };
        assert!(height(&fill(1)) > height(&fill(0)));
        assert_eq!(height(&fill(4)), height(&fill(40)));
    }

    #[test]
    fn the_card_says_why_a_task_cannot_be_saved() {
        let json = |saving: Saving| serde_json::to_value(saving).unwrap();
        assert_eq!(json(Saving::No), "no");
        assert_eq!(json(Saving::Offer), "offer");
        assert_eq!(json(Saving::Cannot(Unsaveable::Drag))["cannot"], "drag");
    }

    #[test]
    fn the_statement_names_nobody_who_got_something() {
        assert!(STATEMENT.contains("No AI was used"));
        assert!(!STATEMENT.contains('\u{2014}'));
    }
}
