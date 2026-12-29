//! One look at a window: its controls, its words and its picture.
//!
//! Everything read here is data from another program. It ends up in the
//! safety gate's target and, marked as untrusted, in the planner's prompt.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Instant;

use serde_json::Value;

use crate::command::quote;
use crate::event::Bounds;
use crate::folder::one_line;
use crate::picture::Pixels;
use crate::safety::{self, Target};

/// Rows and words of one look that reach the planner.
const MAX_ROWS: usize = 400;
const MAX_TEXTS: usize = 80;
const MAX_NAME: usize = 160;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Window {
    pub pid: i64,
    pub id: u64,
    pub app: String,
    /// The app's file name, which a Mac does not translate.
    pub program: Option<String>,
    pub title: String,
    pub bounds: Bounds,
    pub z: i64,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Element {
    /// The number the planner uses. The same control keeps it.
    pub mark: u32,
    /// What the driver calls it, only until the next look.
    pub token: String,
    pub role: String,
    pub name: String,
    pub value: Option<String>,
    /// Words that also describe it: a tooltip, labels inside or beside it.
    pub alt: Vec<String>,
    pub frame: Option<Bounds>,
    pub enabled: bool,
    pub selected: bool,
    pub focused: bool,
    /// The driver itself says that it holds a password.
    pub password: bool,
    /// Roles and names of what it sits in, outermost first.
    path: String,
}

/// The window's picture, as the driver sent it.
#[derive(Clone, Debug)]
pub(crate) struct Shot {
    pub png: Vec<u8>,
    pub pixels: Pixels,
}

#[derive(Clone, Debug)]
pub(crate) struct Look {
    pub window: Window,
    pub url: Option<String>,
    pub elements: Vec<Element>,
    /// Words in the window that belong to no control.
    pub texts: Vec<String>,
    /// The words of the dialog this window is or shows.
    pub dialog: Option<String>,
    /// Do the controls' places make sense? Some toolkits report all of them
    /// in one corner.
    pub placed: bool,
    /// The driver does not vouch for the whole list. It never does for a web
    /// page.
    pub truncated: bool,
    /// The driver stopped before the end of the list.
    pub cut: bool,
    pub shot: Option<Shot>,
    pub at: Instant,
}

/// Keeps a control's number from one look to the next.
#[derive(Debug, Default)]
pub(crate) struct Marks {
    next: u32,
    known: HashMap<Key, Vec<u32>>,
}

type Key = (String, String, String);

fn key(e: &Element) -> Key {
    (e.path.clone(), e.role.clone(), e.name.clone())
}

impl Marks {
    fn assign(&mut self, elements: &mut [Element]) {
        let mut seen: HashMap<Key, usize> = HashMap::new();
        for e in elements {
            let k = key(e);
            let nth = seen.entry(k.clone()).or_default();
            let marks = self.known.entry(k).or_default();
            if *nth == marks.len() {
                self.next += 1;
                marks.push(self.next);
            }
            e.mark = marks[*nth];
            *nth += 1;
        }
    }
}

fn text(v: &Value) -> Option<String> {
    let t = one_line(v.as_str()?, MAX_NAME);
    (!t.is_empty()).then_some(t)
}

/// Does the driver say that this holds a password? Some apps give such a
/// field an ordinary role and no telling name.
fn says_password(row: &Value) -> bool {
    let says = |key: &str| {
        let words = row[key].as_str().unwrap_or("").to_lowercase();
        let words: String = words.chars().filter(|c| c.is_alphanumeric()).collect();
        words.contains("password") || words.contains("securetextfield")
    };
    row["is_password"].as_bool() == Some(true) || says("role") || says("subrole")
}

/// A control's description in the app's own words. What the driver adds for
/// its callers must not pass for a name: a button nobody named is asked about.
fn tooltip(row: &Value) -> Option<String> {
    let unnamed = row["unlabelled"].as_bool() == Some(true);
    let own = |part: &&str| {
        let part = part.trim();
        let place = part.starts_with(|c: char| c.is_ascii_digit())
            && part.contains(" of ")
            && part.contains(" in this ");
        !(part.starts_with("closed menu with")
            || part.starts_with("not expanded:")
            || part == "off-screen: scroll it into view before a pixel action"
            || part == "element actions still reach it"
            || unnamed && (part.starts_with("unlabelled ") || place))
    };
    let parts: Vec<&str> = row["description"]
        .as_str()?
        .split(';')
        .filter(own)
        .collect();
    let words = one_line(&parts.join(";"), MAX_NAME);
    (!words.is_empty()).then_some(words)
}

pub(crate) fn bounds(v: &Value) -> Option<Bounds> {
    let n = |a: &str, b: &str| v[a].as_f64().or_else(|| v[b].as_f64());
    Some(Bounds {
        x: v["x"].as_f64()?,
        y: v["y"].as_f64()?,
        w: n("w", "width")?,
        h: n("h", "height")?,
    })
}

fn is_dialog(role: &str) -> bool {
    let role = role.trim_start_matches("AX").to_lowercase();
    matches!(role.as_str(), "alert" | "dialog" | "sheet" | "file chooser")
}

fn is_window(role: &str) -> bool {
    matches!(role, "application" | "frame" | "window" | "AXWindow")
}

pub(crate) fn can_be_pressed(role: &str) -> bool {
    let role = role.trim_start_matches("AX").to_lowercase();
    let kinds = [
        "button", "link", "tab", "menu", "radio", "check", "toggle", "switch", "item", "row",
        "cell",
    ];
    role != "table" && kinds.iter().any(|k| role.contains(k))
}

pub(crate) fn takes_text(role: &str) -> bool {
    let role = role.trim_start_matches("AX").to_lowercase();
    ["text", "entry", "edit", "search", "combo", "document"]
        .iter()
        .any(|r| role.contains(r))
        && role != "static text"
        && role != "statictext"
}

/// It shows which way it is set, and pressing it turns it the other way.
pub(crate) fn is_switch(role: &str) -> bool {
    let role = role.to_lowercase();
    ["check", "switch", "toggle"]
        .iter()
        .any(|k| role.contains(k))
}

impl Look {
    /// There is no window to look at.
    pub fn nothing() -> Look {
        Look {
            window: Window::default(),
            url: None,
            elements: Vec::new(),
            texts: Vec::new(),
            dialog: None,
            placed: true,
            truncated: false,
            cut: false,
            shot: None,
            at: Instant::now(),
        }
    }

    /// `data` is the driver's `get_window_state` in the "elements" format.
    /// `over` says that this window opened over another one of its app.
    pub fn read(
        mut window: Window,
        over: bool,
        data: &Value,
        png: Option<Vec<u8>>,
        marks: &mut Marks,
    ) -> Look {
        if let Some(title) = data["window_title"].as_str() {
            window.title = one_line(title, MAX_NAME);
        }
        if let Some(app) = text(&data["app_name"]) {
            window.app = app;
        }
        if let Some(b) = bounds(&data["window_bounds"]) {
            window.bounds = b;
        }
        let empty = Vec::new();
        let rows = data["elements"].as_array().unwrap_or(&empty);
        let labels = data["observations"].as_array().unwrap_or(&empty);

        // On a Mac the address is the page's own, not the window's. The first
        // page is the outermost: what it embeds comes after it.
        let page = rows
            .iter()
            .filter(|r| r["role"].as_str() == Some("AXWebArea"))
            .find_map(|r| text(&r["url"]));

        let by_index: HashMap<u64, &Value> = rows
            .iter()
            .filter_map(|r| Some((r["element_index"].as_u64()?, r)))
            .collect();
        let path = |row: &Value| {
            let mut parts = Vec::new();
            let mut at = row["parent_index"].as_u64();
            while let Some(parent) = at.and_then(|i| by_index.get(&i)) {
                if parts.len() >= 32 {
                    break;
                }
                let role = parent["role"].as_str().unwrap_or("");
                // A window's title changes with what is in it ("Edited"), and
                // its controls are still the same ones.
                let name = text(&parent["label"]).filter(|_| !is_window(role));
                parts.push(format!("{role}:{}", name.unwrap_or_default()));
                at = parent["parent_index"].as_u64();
            }
            parts.reverse();
            parts.join("/")
        };
        let mut texts = Vec::new();
        let mut dialog_words = Vec::new();
        let mut has_dialog = over;
        for label in labels {
            let role = label["role"].as_str().unwrap_or("");
            has_dialog |= is_dialog(role);
            if let Some(words) = text(&label["label"]) {
                let inside = label["parent_index"]
                    .as_u64()
                    .and_then(|i| by_index.get(&i))
                    .is_some_and(|p| !is_dialog(p["role"].as_str().unwrap_or("")));
                if !inside || label["parent_index"].as_u64() == Some(0) {
                    dialog_words.push(words.clone());
                    if role != "frame" && role != "window" && !texts.contains(&words) {
                        texts.push(words);
                    }
                }
            }
        }
        let mut elements: Vec<Element> = rows
            .iter()
            .map(|row| {
                let index = row["element_index"].as_u64();
                // A Mac says what kind of field it is in the subrole only.
                let role = match row["subrole"].as_str() {
                    Some(kind @ "AXSearchField") => kind,
                    _ => row["role"].as_str().unwrap_or(""),
                };
                let role = one_line(role, 60);
                has_dialog |= is_dialog(&role);
                let label = text(&row["label"]);
                let value = text(&row["value"]);
                let password = says_password(row);
                // A text field without a name is labelled with its content.
                let content = takes_text(&role) && label.is_some() && label == value;
                let named = !content && label.is_some();
                let mut alt: Vec<String> = tooltip(row).into_iter().collect();
                // Words inside a control describe it. A field without a name
                // is described by the words beside it.
                let beside = !named && takes_text(&role);
                alt.extend(labels.iter().filter_map(|l| {
                    let parent = l["parent_index"].as_u64();
                    let near =
                        parent == index || (beside && parent == row["parent_index"].as_u64());
                    text(&l["label"]).filter(|_| near && index.is_some())
                }));
                alt.truncate(12);
                Element {
                    mark: 0,
                    token: row["element_token"].as_str().unwrap_or("").to_string(),
                    name: label.filter(|_| named).unwrap_or_default(),
                    // What a password field holds stays here and goes nowhere.
                    value: value.filter(|_| !password),
                    alt,
                    frame: bounds(&row["frame"]),
                    enabled: row["enabled"].as_bool() != Some(false),
                    selected: row["selected"].as_bool() == Some(true),
                    focused: row["focused"].as_bool() == Some(true),
                    password,
                    path: path(row),
                    role,
                }
            })
            .collect();
        marks.assign(&mut elements);

        // Three controls with the same corner and different names were not
        // really measured.
        let mut corners: HashMap<(i64, i64), HashSet<&str>> = HashMap::new();
        for e in &elements {
            if let Some(f) = e.frame.filter(|_| !e.name.is_empty()) {
                let names = corners.entry((f.x as i64, f.y as i64)).or_default();
                names.insert(&e.name);
            }
        }
        let placed = corners.values().all(|names| names.len() < 4);
        let dialog = has_dialog.then(|| {
            let mut words = vec![window.title.clone()];
            words.extend(dialog_words);
            words.dedup();
            one_line(&words.join(". "), 600)
        });
        let shot = png.and_then(|png| {
            let pixels = Pixels::decode(&png)?;
            Some(Shot { png, pixels })
        });
        Look {
            url: text(&data["url"]).or(page),
            elements,
            texts,
            dialog,
            placed,
            cut: data["truncated"].as_bool() == Some(true),
            truncated: data["truncated"].as_bool() == Some(true)
                || data["elements_complete"].as_bool() == Some(false),
            shot,
            at: Instant::now(),
            window,
        }
    }

    /// The one control with this name that can be pressed. None when there
    /// are several, or when the list may not have all of them. "C++" is not
    /// "C#", and "1.5" is not "15": only case, spaces and the dots of
    /// "Save as..." make no difference.
    pub fn named(&self, name: &str) -> Option<u32> {
        let plain = |s: &str| -> String {
            let s = s.trim().trim_end_matches('…');
            let s = s.strip_suffix("...").unwrap_or(s).to_lowercase();
            s.split_whitespace().collect::<Vec<_>>().join(" ")
        };
        let want = plain(name);
        if want.is_empty() || self.cut {
            return None;
        }
        let mut hits = self
            .elements
            .iter()
            .filter(|e| e.enabled && can_be_pressed(&e.role) && plain(&e.name) == want);
        let first = hits.next()?;
        hits.next().is_none().then_some(first.mark)
    }

    pub fn find(&self, mark: u32) -> Option<&Element> {
        self.elements.iter().find(|e| e.mark == mark)
    }

    /// Where a control is on the screen. None when that is not known.
    pub fn frame(&self, e: &Element) -> Option<Bounds> {
        e.frame.filter(|f| self.placed && f.w > 0.0 && f.h > 0.0)
    }

    /// The smallest control under a point of the screen.
    pub fn under(&self, x: f64, y: f64) -> Option<&Element> {
        self.elements
            .iter()
            .filter_map(|e| Some((e, self.frame(e)?)))
            .filter(|(_, f)| x >= f.x && y >= f.y && x < f.x + f.w && y < f.y + f.h)
            .min_by(|(_, a), (_, b)| (a.w * a.h).total_cmp(&(b.w * b.h)))
            .map(|(e, _)| e)
            // The window itself says nothing about what is at the point.
            .filter(|e| !e.path.is_empty() || !is_window(&e.role))
    }

    /// What the safety gate gets to see.
    pub fn target(&self, e: Option<&Element>) -> Target {
        let some = |s: &str| (!s.is_empty()).then(|| s.to_string());
        let mut target = Target {
            app: some(&self.window.app),
            program: self.window.program.clone(),
            title: some(&self.window.title),
            url: self.url.clone(),
            dialog: self.dialog.clone(),
            ..Target::default()
        };
        if let Some(e) = e {
            target.role = some(&e.role);
            target.name = some(&e.name);
            target.alt_names = (!e.alt.is_empty()).then(|| e.alt.clone());
            target.password = (e.password || safety::is_password(&target)).then_some(true);
        }
        target
    }

    /// Where keys go: what the app says has the focus, or else the control
    /// used last in this window.
    pub fn focus(&self, touched: Option<(u64, u32)>) -> Option<&Element> {
        let mut focused = self.elements.iter().filter(|e| e.focused);
        // Containers can report it along with what is inside: the last one is
        // the innermost.
        focused.next_back().or_else(|| {
            let (window, mark) = touched?;
            self.find(mark).filter(|_| window == self.window.id)
        })
    }

    pub fn is_password(&self, e: &Element) -> bool {
        self.target(Some(e)).password == Some(true)
    }

    /// Is control `mark` still the same one in `fresh`? Same place in the
    /// tree, role and name, and among several alike the same neighbours: a
    /// list that lost its first row must not pass its number on. A switch that
    /// was turned since is not the same: pressing it would undo that.
    pub fn same_control<'a>(&self, fresh: &'a Look, mark: u32) -> Option<&'a Element> {
        let was = self.find(mark)?;
        let now = fresh.find(mark)?;
        let turned =
            is_switch(&was.role) && (&was.value, was.selected) != (&now.value, now.selected);
        let same = key(was) == key(now)
            && !turned
            && was.enabled == now.enabled
            && self.window.id == fresh.window.id
            && self.dialog.is_some() == fresh.dialog.is_some()
            && self.siblings(mark) == fresh.siblings(mark);
        same.then_some(now)
    }

    /// For one of several controls that look alike: how many there are and
    /// what stands before and after this one.
    fn siblings(&self, mark: u32) -> Option<(usize, [String; 2])> {
        let i = self.elements.iter().position(|e| e.mark == mark)?;
        let k = key(&self.elements[i]);
        let alike = self.elements.iter().filter(|e| key(e) == k).count();
        let describe = |i: Option<usize>| {
            i.and_then(|i| self.elements.get(i))
                .map_or(String::new(), |e| {
                    format!("{}|{}|{}", e.role, e.name, e.alt.join("|"))
                })
        };
        (alike > 1).then(|| (alike, [describe(i.checked_sub(1)), describe(Some(i + 1))]))
    }

    /// Size of the picture the planner's coordinates are in.
    pub fn size(&self) -> (f64, f64) {
        match &self.shot {
            Some(shot) => (shot.pixels.w as f64, shot.pixels.h as f64),
            None => (self.window.bounds.w.max(1.0), self.window.bounds.h.max(1.0)),
        }
    }

    /// A point of the picture, on the screen. None outside the picture.
    pub fn to_screen(&self, x: i32, y: i32) -> Option<(f64, f64)> {
        let ((w, h), b) = (self.size(), self.window.bounds);
        let (x, y) = (f64::from(x), f64::from(y));
        let inside = x >= 0.0 && y >= 0.0 && x < w && y < h;
        inside.then(|| (b.x + x * b.w / w, b.y + y * b.h / h))
    }

    /// A point of the screen, in the picture. None outside the window.
    pub fn to_picture(&self, x: f64, y: f64) -> Option<(f64, f64)> {
        let ((w, h), b) = (self.size(), self.window.bounds);
        let inside = x >= b.x && y >= b.y && x < b.x + b.w && y < b.y + b.h;
        inside.then(|| ((x - b.x) * w / b.w, (y - b.y) * h / b.h))
    }

    /// Screen units per picture pixel.
    pub fn scale(&self) -> f64 {
        self.window.bounds.w / self.size().0
    }

    fn row(&self, e: &Element) -> String {
        let mut row = format!("#{} {}", e.mark, e.role.trim_start_matches("AX"));
        if !e.name.is_empty() {
            row += &format!(" {}", quote(&e.name));
        } else if let Some(alt) = e.alt.first().filter(|_| !self.is_password(e)) {
            row += &format!(" ({})", quote(alt));
        }
        if self.is_password(e) {
            row += " password, leave it to the person";
        } else if let Some(value) = &e.value {
            row += &format!(" = {}", quote(value));
        }
        if let Some(f) = self.frame(e) {
            let (b, scale) = (self.window.bounds, self.scale());
            let (x, y) = f.center();
            row += &format!(
                " at {:.0},{:.0}",
                (x - b.x) / scale.max(0.01),
                (y - b.y) / scale.max(0.01)
            );
        }
        if e.selected {
            row += " selected";
        }
        if e.focused {
            row += " focused";
        }
        if !e.enabled {
            row += " disabled";
        }
        row
    }

    /// None when its place is not known.
    pub fn in_view(&self, e: &Element) -> Option<bool> {
        let b = self.window.bounds;
        self.frame(e)
            .map(|f| f.x < b.x + b.w && f.y < b.y + b.h && f.x + f.w > b.x && f.y + f.h > b.y)
    }

    /// The controls that fit into one look, in tree order. When there are too
    /// many, those in view go first: a dialog is often the last in the tree.
    fn listed(&self) -> Vec<&Element> {
        let mut picked: Vec<usize> = (0..self.elements.len()).collect();
        if picked.len() > MAX_ROWS {
            picked.sort_by_key(|&i| self.in_view(&self.elements[i]) == Some(false));
            picked.truncate(MAX_ROWS);
            picked.sort_unstable();
        }
        picked.into_iter().map(|i| &self.elements[i]).collect()
    }

    /// The controls by number, as the planner reads them.
    pub fn rows(&self) -> BTreeMap<u32, String> {
        self.listed()
            .into_iter()
            .map(|e| (e.mark, self.row(e)))
            .collect()
    }

    /// Everything, in tree order.
    pub fn full_text(&self) -> String {
        let mut out: Vec<String> = self.listed().into_iter().map(|e| self.row(e)).collect();
        if self.truncated || self.elements.len() > MAX_ROWS {
            out.push("(not the whole list: the window has more controls, scroll for them)".into());
        }
        let texts = self.texts.iter().take(MAX_TEXTS);
        out.extend(texts.map(|t| format!("text {}", quote(t))));
        out.join("\n")
    }

    /// Only what is different from `old`. None when most of it is, or when a
    /// full look says it better. What a cut list does not have is not gone.
    pub fn changes_since(&self, old: &Look) -> Option<String> {
        let whole = |l: &Look| !l.truncated && l.elements.len() <= MAX_ROWS;
        if self.window.id != old.window.id || !whole(self) || !whole(old) {
            return None;
        }
        let (was, now) = (old.rows(), self.rows());
        let mut out = Vec::new();
        for (mark, row) in &now {
            match was.get(mark) {
                None => out.push(format!("new: {row}")),
                Some(old) if old != row => out.push(format!("now: {row}")),
                _ => {}
            }
        }
        let gone: Vec<String> = was
            .keys()
            .filter(|m| !now.contains_key(m))
            .map(|m| format!("#{m}"))
            .collect();
        if out.len() + gone.len() > 12 + now.len() / 2 {
            return None;
        }
        if !gone.is_empty() {
            out.push(format!("gone: {}", gone.join(" ")));
        }
        let texts = |a: &Look, b: &Look| -> Vec<String> {
            let new = a.texts.iter().filter(|t| !b.texts.contains(t));
            new.take(MAX_TEXTS).cloned().collect()
        };
        out.extend(
            texts(self, old)
                .iter()
                .map(|t| format!("new text {}", quote(t))),
        );
        out.extend(
            texts(old, self)
                .iter()
                .map(|t| format!("gone text {}", quote(t))),
        );
        Some(out.join("\n"))
    }

    /// Does anything the person could notice differ?
    pub fn differs(&self, old: &Look) -> bool {
        self.window.id != old.window.id
            || self.window.title != old.window.title
            || self.rows() != old.rows()
            || self.texts != old.texts
            || match (&self.shot, &old.shot) {
                (Some(a), Some(b)) => a.pixels.changed(&b.pixels),
                _ => false,
            }
    }

    /// Every word in the window, for checks against the screen.
    pub fn words(&self) -> impl Iterator<Item = &str> {
        let own = self
            .elements
            .iter()
            .flat_map(|e| std::iter::once(&e.name).chain(&e.value).chain(&e.alt));
        std::iter::once(&self.window.title)
            .chain(own)
            .chain(&self.texts)
            .map(String::as_str)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    pub(crate) fn look(marks: &mut Marks, rows: Value, texts: Value) -> Look {
        let window = Window {
            pid: 1,
            id: 2,
            app: "Files".into(),
            program: None,
            title: "Home".into(),
            bounds: Bounds {
                x: 100.0,
                y: 50.0,
                w: 400.0,
                h: 300.0,
            },
            z: 0,
        };
        let data = json!({"elements": rows, "observations": texts});
        Look::read(window, false, &data, None, marks)
    }

    pub(crate) fn row(i: u32, role: &str, label: &str) -> Value {
        json!({"element_index": i, "element_token": format!("s1:{i}"), "role": role,
               "label": label, "enabled": true,
               "frame": {"x": 100 + 10 * i, "y": 60, "w": 10, "h": 10}})
    }

    #[test]
    fn a_control_keeps_its_number() {
        let mut marks = Marks::default();
        let a = look(
            &mut marks,
            json!([row(0, "button", "Save"), row(1, "button", "Close")]),
            json!([]),
        );
        let b = look(
            &mut marks,
            json!([row(0, "menu", "File"), row(1, "button", "Save")]),
            json!([]),
        );
        let save = a.elements[0].mark;
        assert_eq!(b.elements[1].mark, save);
        assert_eq!(a.same_control(&b, save).unwrap().token, "s1:1");
        assert!(a.same_control(&b, a.elements[1].mark).is_none());
        assert_eq!(
            b.changes_since(&a).unwrap(),
            "now: #1 button \"Save\" at 15,15\nnew: #3 menu \"File\" at 5,15\ngone: #2"
        );
    }

    #[test]
    fn the_address_of_a_page_is_read_from_the_page_itself() {
        let mut page = row(0, "AXWebArea", "Shop");
        page["url"] = json!("https://shop.example/pay");
        let mut inside = row(1, "AXWebArea", "Ad");
        inside["url"] = json!("https://ads.example/");
        let l = look(&mut Marks::default(), json!([page, inside]), json!([]));
        assert_eq!(l.url.as_deref(), Some("https://shop.example/pay"));
        assert_eq!(l.target(None).url, l.url);
    }

    #[test]
    fn on_a_long_page_what_is_in_view_is_listed_first() {
        let rows: Vec<Value> = (0..600)
            .map(|i| {
                let mut row = row(i, "link", &format!("Link {i}"));
                let y = if i == 599 { 60 } else { 60 + 20 * i };
                row["frame"] = json!({"x": 110, "y": y, "w": 10, "h": 10});
                row
            })
            .collect();
        let l = look(&mut Marks::default(), json!(rows), json!([]));
        let listed = l.rows();
        assert_eq!(listed.len(), MAX_ROWS);
        // The last one is a dialog's, in view.
        assert!(listed[&600].contains("Link 599") && listed.contains_key(&1));
        assert!(!listed.contains_key(&450));
        assert!(l.full_text().contains("not the whole list"));
    }

    #[test]
    fn return_in_a_macs_search_field_needs_no_yes() {
        let risk = |subrole: Option<&str>| {
            let mut field = row(1, "AXTextField", "ephemeral");
            field["value"] = json!("ephemeral");
            field["subrole"] = json!(subrole);
            let l = look(&mut Marks::default(), json!([field]), json!([]));
            let key = safety::Action::Key {
                keys: "enter".into(),
            };
            safety::classify(&key, Some(&l.target(l.elements.first()))).risk
        };
        assert_eq!(risk(Some("AXSearchField")), safety::Risk::None);
        assert_eq!(risk(None), safety::Risk::Confirm);
    }

    #[test]
    fn a_control_keeps_its_number_when_the_window_is_renamed() {
        let mut marks = Marks::default();
        let mut titled = |title: &str| {
            let mut field = row(1, "AXTextField", "Search");
            field["parent_index"] = json!(0);
            look(
                &mut marks,
                json!([row(0, "AXWindow", title), field]),
                json!([]),
            )
        };
        let (before, after) = (titled("Dictionary"), titled("serendipity"));
        let mark = before.elements[1].mark;
        assert!(before.same_control(&after, mark).is_some());
    }

    #[test]
    fn a_shorter_list_does_not_pass_a_number_on() {
        let mut marks = Marks::default();
        let list = |names: &[&str]| -> Value {
            let mut rows = Vec::new();
            for name in names {
                let i = rows.len() as u32;
                rows.push(row(i, "row", name));
                rows.push(row(i + 1, "button", "Delete"));
            }
            Value::Array(rows)
        };
        let a = look(&mut marks, list(&["one", "two", "three"]), json!([]));
        let first = a.elements[1].mark;
        let shorter = look(&mut marks, list(&["two", "three"]), json!([]));
        assert!(a.same_control(&shorter, first).is_none());
        let swapped = look(&mut marks, list(&["two", "one", "three"]), json!([]));
        assert!(a.same_control(&swapped, first).is_none());
        let same = look(&mut marks, list(&["one", "two", "three"]), json!([]));
        assert!(a.same_control(&same, first).is_some());
    }

    #[test]
    fn a_switch_that_was_turned_since_is_not_pressed() {
        let again = |role: &str, key: &str, was: Value, now: Value| {
            let mut marks = Marks::default();
            let mut read = |state: Value| {
                let mut row = row(0, role, "Wi-Fi");
                row[key] = state;
                look(&mut marks, json!([row]), json!([]))
            };
            let (a, b) = (read(was), read(now));
            let same = a.same_control(&b, a.elements[0].mark).is_some();
            same
        };
        // A Mac has the state in the value, Linux in `selected`.
        for role in ["AXCheckBox", "AXSwitch", "check box", "toggle button"] {
            assert!(!again(role, "value", json!("0"), json!("1")), "{role}");
            assert!(!again(role, "selected", json!(true), json!(false)));
            assert!(again(role, "value", json!("1"), json!("1")), "{role}");
        }
        for role in ["AXTextField", "AXSlider", "AXRadioButton", "push button"] {
            assert!(again(role, "value", json!("0"), json!("1")), "{role}");
        }
    }

    #[test]
    fn the_gate_gets_the_apps_file_name() {
        let mut l = look(&mut Marks::default(), json!([]), json!([]));
        assert_eq!(l.target(None).program, None);
        l.window.program = Some("Terminal".into());
        assert_eq!(l.target(None).program.as_deref(), Some("Terminal"));
    }

    #[test]
    fn a_field_beside_the_word_password_is_a_password_field() {
        let mut marks = Marks::default();
        let mut field = row(1, "text box", "");
        field["parent_index"] = json!(0);
        field["value"] = json!("hunter2");
        let label = json!([{"label": "Password", "role": "label", "parent_index": 0}]);
        let a = look(
            &mut marks,
            json!([row(0, "dialog", "Sign in"), field]),
            label,
        );
        assert!(a.is_password(&a.elements[1]));
        assert!(!a.full_text().contains("hunter2"));
        assert!(a.dialog.as_deref().unwrap().contains("Password"));
    }

    #[test]
    fn a_field_the_driver_calls_a_password_is_one() {
        for (key, says) in [
            ("is_password", json!(true)),
            ("subrole", json!("AXSecureTextField")),
        ] {
            let mut field = row(0, "AXTextField", "Entry");
            field["value"] = json!("hunter2");
            field[key] = says;
            let a = look(&mut Marks::default(), json!([field]), json!([]));
            let target = a.target(Some(&a.elements[0]));
            assert_eq!(target.password, Some(true), "{key}");
            assert!(a.elements[0].value.is_none());

            // Without a name, the words inside it can be what was typed.
            field["label"] = json!("");
            field["element_index"] = json!(1);
            let inside = json!([{"label": "hunter2", "role": "text", "parent_index": 1}]);
            let a = look(
                &mut Marks::default(),
                json!([row(0, "window", "Sign in"), field]),
                inside,
            );
            assert!(!a.full_text().contains("hunter2"), "{}", a.full_text());
            let typed = crate::safety::Action::Type { text: "x".into() };
            let class = crate::safety::classify(&typed, Some(&target));
            assert_eq!(class.risk, crate::safety::Risk::Refuse);
        }
    }

    #[test]
    fn controls_piled_in_one_corner_have_no_place() {
        let mut marks = Marks::default();
        let rows: Vec<Value> = (0..5)
            .map(|i| {
                let mut r = row(i, "button", &format!("b{i}"));
                r["frame"] = json!({"x": 0, "y": 0, "w": 50, "h": 40});
                r
            })
            .collect();
        let a = look(&mut marks, Value::Array(rows), json!([]));
        assert!(!a.placed && a.under(10.0, 10.0).is_none());
        assert!(a.frame(&a.elements[0]).is_none());
        let b = look(&mut marks, json!([row(0, "button", "Save")]), json!([]));
        assert_eq!(b.under(105.0, 65.0).unwrap().name, "Save");
        assert_eq!(b.to_screen(5, 15), Some((105.0, 65.0)));
        assert_eq!(b.to_screen(400, 15), None);
    }
}
