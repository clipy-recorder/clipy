//! Does a saved task again. No model is asked: each step finds its control by
//! role and name, and then goes the way every action goes, through
//! [`Run::act`], with the same gate, the same questions and the same stop.

use super::*;
use crate::command::Button;
use crate::parse::parse_keys;
use crate::saved::{self, Direction, Place, SavedStep};

const LOOK_AGAIN: Duration = Duration::from_millis(250);
/// An action that could not begin, because its window was still moving.
const TRIES: u32 = 3;

const NO_DIALOG: &str = "The window it happens in is not open.";

/// Where the step before this one was done: the title then, and now.
struct Was {
    saved: String,
    here: String,
}

impl Run {
    pub(super) async fn repeat(&mut self, steps: Vec<SavedStep>) -> Result<Infallible, End> {
        // It takes no words. What is said now is a task of its own.
        self.control.close(false);
        if !self.config.mode.acts() {
            let why = "A saved task runs in Background or Drive.";
            return Err(End::Failed(why.into()));
        }
        let of = steps.len();
        let mut was = None;
        for (i, step) in steps.iter().enumerate() {
            if let Err(why) = self.again(step, &mut was).await? {
                let what = step.label();
                let summary = format!("Step {} of {of} could not be done: {what}. {why}", i + 1);
                return Err(End::Finished(Outcome::Lost, summary));
            }
        }
        let summary = match of {
            1 => "The step is done.".into(),
            _ => format!("All {of} steps are done."),
        };
        let end = End::Finished(Outcome::Done, summary);
        self.show_opened(&end).await;
        Err(end)
    }

    /// One step. The inner error says why it cannot be done as it was.
    async fn again(
        &mut self,
        step: &SavedStep,
        was: &mut Option<Was>,
    ) -> Result<Result<(), String>, End> {
        let mut since = Instant::now();
        let mut look = self.look_to_plan().await?;
        self.roll().await;
        let mut tries = 0;
        loop {
            self.limits()?;
            if self.hold().await? {
                since = Instant::now();
            }
            let why = match self.place(step, look, was.as_ref()).await? {
                Ok((command, look)) => {
                    let (sent, landed) = (self.actions, self.landed);
                    let (no, refused) = (self.said_no.len(), self.refused);
                    self.notes.clear();
                    self.act(&command, &look).await?;
                    if self.landed > landed {
                        *was = step.window().map(|(window, _)| Was {
                            saved: window.title.clone(),
                            here: look.window.title.clone(),
                        });
                        return self.is_typed(step).await;
                    }
                    if self.said_no.len() > no {
                        return Err(End::Finished(Outcome::Stopped, "Not done.".into()));
                    }
                    if self.refused > refused {
                        let summary = "Only you should do that.";
                        return Err(End::Finished(Outcome::Question, summary.into()));
                    }
                    tries += 1;
                    let why = self.notes.pop().unwrap_or_default();
                    let why = why
                        .rsplit_once(": not done. ")
                        .map(|(_, why)| why.to_string());
                    let why = why.unwrap_or_default();
                    // Twice could be once too often.
                    if self.actions > sent || tries >= TRIES {
                        return Ok(Err(why));
                    }
                    why
                }
                Err(why) => why,
            };
            if since.elapsed() >= self.config.limits.find_timeout {
                return Ok(Err(why));
            }
            tokio::time::sleep(LOOK_AGAIN).await;
            alive(self.desk.follow().await)?;
            look = alive(self.desk.look(true).await)?.unwrap_or_else(Look::nothing);
        }
    }

    /// The command for a step, and the look it is meant for. The inner error
    /// says what is missing.
    async fn place(
        &mut self,
        step: &SavedStep,
        mut look: Look,
        was: Option<&Was>,
    ) -> Result<Result<(Command, Look), String>, End> {
        if let SavedStep::Open { what, browser } = step {
            // Another browser than the one it was would be another page.
            let what = match browser {
                Some(browser) if !crate::config::system_open(&self.config) => {
                    return Ok(Err(format!("This can't be opened in {browser} here.")));
                }
                Some(browser) => saved::in_browser(what, browser).unwrap_or_default(),
                None => what.clone(),
            };
            return Ok(Ok((Command::Open { what }, look)));
        }
        let Some((window, url)) = step.window() else {
            return Ok(Err(String::new()));
        };
        match self.enter(window, &look).await? {
            Ok(false) => {}
            Ok(true) => look = alive(self.desk.look(true).await)?.unwrap_or_else(Look::nothing),
            Err(why) => return Ok(Err(why)),
        }
        if let Some(url) = url {
            if look.url.as_deref().and_then(saved::site_of).as_deref() != Some(url) {
                return Ok(Err(format!("The page from {url} is not open there.")));
            }
        }
        // The last step led somewhere else, and what is still shown can have
        // a control of the same name. It is waited for like a control.
        if let Some(was) = was {
            let turned = !saved::same_title(&was.saved, &window.title);
            let title = &look.window.title;
            if turned && *title == was.here && !saved::same_title(title, &window.title) {
                return Ok(Err("The window did not change.".into()));
            }
        }
        Ok(self.command_for(step, window, &look).map(|c| (c, look)))
    }

    fn command_for(
        &self,
        step: &SavedStep,
        window: &Place,
        look: &Look,
    ) -> Result<Command, String> {
        let find = |on| saved::find(look, on, window).map(|e| e.mark);
        let focus = look.focus(self.touched);
        // Keys go to what has the keyboard, so that has to be the same too.
        let has_keys = |mark| match focus {
            Some(e) if e.mark == mark => Ok(()),
            _ => Err("The keyboard is not in that control now."),
        };
        Ok(match step {
            SavedStep::Click {
                on, button, double, ..
            } => {
                let element = find(on)?;
                if window.point {
                    let (x, y) = middle(look, element).ok_or("It is not in view now.")?;
                    Command::Click {
                        x,
                        y,
                        button: button.unwrap_or(Button::Left),
                        count: if *double { 2 } else { 1 },
                    }
                } else {
                    Command::Press { element }
                }
            }
            SavedStep::Type { on, text, .. } => {
                let text = text.clone().ok_or("Its text was not given.")?;
                let mark = find(on)?;
                if window.keys {
                    has_keys(mark)?;
                }
                let element = (!window.keys).then_some(mark);
                Command::Type { element, text }
            }
            SavedStep::Press { on, key, .. } => {
                let keys = parse_keys(key).ok_or("That is not a key.")?;
                match on {
                    Some(on) => has_keys(find(on)?)?,
                    None if saved::is_shortcut(&keys) => {}
                    None if focus.is_some_and(|e| takes_text(&e.role)) => {
                        return Err("The keyboard is in a field now, and it was not before.".into())
                    }
                    None => {}
                }
                Command::Key { keys }
            }
            SavedStep::Scroll {
                at,
                direction,
                amount,
                ..
            } => {
                let (w, h) = look.size();
                let point = |part: f64, of: f64| (part * of).min(of - 1.0).max(0.0) as i32;
                let by = *amount as i32 * crate::instant::NOTCH;
                let (dx, dy) = match direction {
                    Direction::Up => (0, -by),
                    Direction::Down => (0, by),
                    Direction::Left => (-by, 0),
                    Direction::Right => (by, 0),
                };
                Command::Scroll {
                    at: Some((point(at.x, w), point(at.y, h))),
                    dx,
                    dy,
                }
            }
            SavedStep::Open { .. } => return Err(String::new()),
        })
    }

    /// Goes to the window a step belongs to. True when that is another one
    /// than `look` is of.
    async fn enter(&mut self, place: &Place, look: &Look) -> Result<Result<bool, String>, End> {
        let same = |a: &str| a.eq_ignore_ascii_case(&place.app);
        let windows = alive(self.desk.windows().await)?.unwrap_or_default();
        let own: Vec<_> = windows
            .into_iter()
            .filter(|w| same(&w.app) || w.id == look.window.id && same(&look.window.app))
            .collect();
        let here = own.iter().find(|w| w.id == look.window.id);
        let titled: Vec<_> = own
            .iter()
            .filter(|w| saved::same_title(&w.title, &place.title))
            .collect();
        if let Some(here) = here.filter(|_| self.entered || place.dialog) {
            if place.dialog == self.desk.is_over() {
                return Ok(Ok(false));
            }
            if !place.dialog {
                return Ok(Err("Another window came up over it.".into()));
            }
            // It came up, and there was nothing in it to read yet.
            return match titled.as_slice() {
                [one] if one.id != here.id && one.z > here.z => {
                    self.desk.work_in((*one).clone(), true);
                    Ok(Ok(true))
                }
                _ => Ok(Err(NO_DIALOG.into())),
            };
        }
        if place.dialog {
            return Ok(Err(NO_DIALOG.into()));
        }
        let window = match (titled.as_slice(), own.as_slice()) {
            ([one], _) => (*one).clone(),
            ([], [one]) => one.clone(),
            ([], []) if !self.entered => return self.start_app(place, look).await,
            ([], []) => return Ok(Err(format!("{} has no open window.", place.app))),
            (titled, _) => {
                match here.filter(|h| titled.is_empty() || titled.iter().any(|t| t.id == h.id)) {
                    Some(here) => here.clone(),
                    None => {
                        let n = own.len();
                        let app = &place.app;
                        return Ok(Err(format!("{app} has {n} windows, and it is not clear which one is meant. Bring it to the front and run the task again.")));
                    }
                }
            }
        };
        self.entered = true;
        let other = window.id != look.window.id;
        if other {
            self.desk.work_in(window, false);
        }
        Ok(Ok(other))
    }

    /// The task began in an app that is not open now. Opening it is a step
    /// like any other.
    async fn start_app(&mut self, place: &Place, look: &Look) -> Result<Result<bool, String>, End> {
        let landed = self.landed;
        self.entered = true;
        let what = place.app.clone();
        self.act(&Command::Open { what }, look).await?;
        Ok(if self.landed > landed {
            Ok(true)
        } else {
            Err(format!("{} has no open window.", place.app))
        })
    }

    /// A page can take the keys and show nothing of them, or only some. What
    /// comes next would then send what the field held before.
    async fn is_typed(&mut self, step: &SavedStep) -> Result<Result<(), String>, End> {
        let SavedStep::Type {
            window, on, text, ..
        } = step
        else {
            return Ok(Ok(()));
        };
        if !self.notes.iter().any(|n| n.contains(NOT_SHOWN)) {
            return Ok(Ok(()));
        }
        let look = alive(self.desk.look(false).await)?.unwrap_or_else(Look::nothing);
        // A field may set its text in its own way: "+1 (555) 01".
        let bare = |text: &str| -> String {
            let kept = text.chars().filter(|c| c.is_alphanumeric());
            kept.flat_map(char::to_lowercase).collect()
        };
        let text = text.as_deref().unwrap_or_default();
        let there = saved::find(&look, on, window).is_ok_and(|e| {
            let value = e.value.as_deref().unwrap_or_default();
            value.contains(text) || !bare(text).is_empty() && bare(value).contains(&bare(text))
        });
        if there {
            return Ok(Ok(()));
        }
        // It was reported as done when the keys went out, and whoever goes on
        // from here must not take it for that.
        let why = "The field does not show the text.";
        self.emit(ActEvent::Step {
            n: self.steps,
            action: "type".into(),
            label: step.label(),
            bounds: None,
            status: StepStatus::Failed,
            note: Some(why.into()),
        });
        Ok(Err(why.into()))
    }
}

/// The middle of a control in the picture, when a click there lands on it.
fn middle(look: &Look, mark: u32) -> Option<(i32, i32)> {
    look.shot.as_ref()?;
    let (x, y) = look.frame(look.find(mark)?)?.center();
    let (px, py) = look.to_picture(x, y)?;
    let hits = look.under(x, y).is_some_and(|e| e.mark == mark);
    hits.then_some((px as i32, py as i32))
}
