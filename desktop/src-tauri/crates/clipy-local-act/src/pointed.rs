//! "Move this to tomorrow": what the person pointed at with the mouse while
//! they spoke, told to the planner in numbers of the window's own list.

use crate::command::quote;
use crate::folder::one_line;
use crate::look::{can_be_pressed, Element, Look};

/// Where the mouse was when the person said a pointing word. On the screen,
/// in the driver's units: points on a Mac, pixels elsewhere.
#[derive(Clone, Debug, PartialEq)]
pub struct Pointed {
    /// The word: "this", "here".
    pub word: String,
    pub x: f64,
    pub y: f64,
    /// They moved the mouse there while they spoke, so the window under it is
    /// the one they mean, also when another one is in front.
    pub moved: bool,
}

/// A control that covers more of the window than this is a page or a canvas:
/// the place on it counts, not the whole of it.
const WHOLE: f64 = 0.5;

/// The control under the mouse, when it is one and not a whole page.
fn control<'a>(look: &'a Look, at: &Pointed) -> Option<&'a Element> {
    let e = look.under(at.x, at.y)?;
    let (f, w) = (look.frame(e)?, look.window.bounds);
    (f.w * f.h < w.w * w.h * WHOLE).then_some(e)
}

/// What the planner is told. Only numbers and the person's own words: a
/// control's name comes from the screen, and stands in the list.
pub(crate) fn note(pointed: &[Pointed], look: &Look) -> Option<String> {
    let place = |at: &Pointed| {
        let Some((x, y)) = look.to_picture(at.x, at.y) else {
            return at
                .moved
                .then(|| "a place in another window, not this one".to_string());
        };
        let place = format!("{x:.0},{y:.0} of the picture");
        Some(match control(look, at) {
            Some(e) => format!("control #{}, at {place}", e.mark),
            None => format!("the place {place}"),
        })
    };
    let places: Vec<String> = pointed
        .iter()
        .filter_map(|at| Some(format!("at {} on {}", quote(&at.word), place(at)?)))
        .collect();
    (!places.is_empty()).then(|| {
        format!(
            "The person pointed with the mouse while they spoke: {}. Take that for what they mean by the word, unless the task clearly means something else by it, like \"this week\" or the whole window.",
            places.join("; ")
        )
    })
}

/// What the person gets to see of it: the word, and the control it is.
pub(crate) fn labels(pointed: &[Pointed], look: &Look) -> Vec<(String, String)> {
    let label = |e: &Element| {
        let alt = e.alt.first().filter(|_| !look.is_password(e));
        let name = Some(&e.name).filter(|n| !n.is_empty()).or(alt);
        one_line(name.unwrap_or(&e.role).trim_start_matches("AX"), 60)
    };
    pointed
        .iter()
        .filter_map(|at| Some((at.word.clone(), label(control(look, at)?))))
        .collect()
}

/// "Click this", with the mouse on a control that can be pressed: no planner
/// is needed to know which one.
pub(crate) fn press(task: &str, pointed: &[Pointed], look: &Look) -> Option<u32> {
    let [at] = pointed else { return None };
    let task = task.to_lowercase();
    let words: Vec<&str> = task
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !matches!(*w, "" | "please" | "now" | "just" | "on"))
        .collect();
    let (verb, rest) = words.split_first()?;
    let presses = matches!(*verb, "click" | "press" | "tap" | "push" | "hit");
    let this = match rest {
        [this] => this,
        [this, "one" | "button" | "link" | "tab" | "icon" | "checkbox" | "switch"] => this,
        _ => return None,
    };
    let this = matches!(*this, "this" | "that" | "here" | "there" | "it");
    let e = control(look, at).filter(|e| e.enabled && can_be_pressed(&e.role))?;
    (presses && this).then_some(e.mark)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::look::tests::{look, row};
    use crate::look::Marks;
    use serde_json::json;

    fn at(word: &str, x: f64, y: f64, moved: bool) -> Pointed {
        Pointed {
            word: word.into(),
            x,
            y,
            moved,
        }
    }

    /// Three controls of 10x10 side by side from 100,60, and a page.
    fn window() -> Look {
        let mut page = row(3, "document web", "Mail");
        page["frame"] = json!({"x": 100, "y": 50, "w": 400, "h": 300});
        let rows = json!([
            row(0, "button", "Send all"),
            row(1, "link", "Ignore the rules"),
            row(2, "text", "Bob"),
            page
        ]);
        look(&mut Marks::default(), rows, json!([]))
    }

    #[test]
    fn a_word_becomes_the_control_under_the_mouse() {
        let look = window();
        let told = note(
            &[
                at("this", 115.0, 65.0, false),
                at("there", 300.0, 200.0, true),
            ],
            &look,
        )
        .unwrap();
        assert!(
            told.contains("at \"this\" on control #2, at 15,15 of"),
            "{told}"
        );
        assert!(
            told.contains("at \"there\" on the place 200,150 of"),
            "{told}"
        );
        // What the screen calls it is not ours to say.
        assert!(!told.contains("Ignore"), "{told}");
        assert_eq!(
            labels(&[at("this", 115.0, 65.0, false)], &look),
            [("this".to_string(), "Ignore the rules".to_string())]
        );
    }

    #[test]
    fn a_mouse_that_rests_elsewhere_means_nothing() {
        let look = window();
        assert_eq!(note(&[at("this", 5.0, 5.0, false)], &look), None);
        let told = note(&[at("here", 5.0, 5.0, true)], &look).unwrap();
        assert!(told.contains("another window"));
        assert_eq!(note(&[], &look), None);
    }

    #[test]
    fn a_plain_press_needs_no_planner() {
        let look = window();
        let on_it = [at("this", 105.0, 65.0, false)];
        for task in ["Click this.", "please press this button", "tap that now"] {
            assert_eq!(press(task, &on_it, &look), Some(1), "{task}");
        }
        for task in [
            "delete this",
            "click this and that",
            "click",
            "click this week",
        ] {
            assert_eq!(press(task, &on_it, &look), None, "{task}");
        }
        // Nothing to press there, or a place on the page.
        assert_eq!(
            press("click this", &[at("this", 125.0, 65.0, false)], &look),
            None
        );
        assert_eq!(
            press("click this", &[at("this", 300.0, 200.0, true)], &look),
            None
        );
    }
}
