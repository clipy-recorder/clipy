//! Labels for clicks inside web pages, and which text a label may use.
//!
//! Chromium browsers and Electron apps publish their page to macOS
//! Accessibility only once an assistive app asks for it. Until then a click
//! on a page button resolves to a bare `AXGroup` with no name. While a
//! recording runs, [`macos::PageLabels`] asks the app under the pointer for
//! its page, and turns that off again when the recording ends.
//!
//! - Chromium browsers listen to `AXEnhancedUserInterface`, Electron apps to
//!   `AXManualAccessibility`. No other app is ever touched.
//! - A flag that is already on (VoiceOver, another tool) is left alone, then
//!   and at the end.
//! - The page takes about two seconds to appear, so this runs ahead of the
//!   clicks, on its own thread, never on the cursor tracker's.
//!
//! The approach follows Skyfall's `WebAccessibility.swift` (MIT, Copyright
//! (c) 2026 Kamil Pyc); the code is ours.
//!
//! [`label_for`] is the rule for turning a clicked element into a role and a
//! label. With the page published, an app reports far more than before,
//! including what the person typed, so nothing under an editable field is
//! ever used as a label.

use std::time::{Duration, Instant};

/// How far up the tree a label is looked for.
const LABEL_LEVELS: usize = 4;
/// How far up an editable field is looked for. Editors nest their text in
/// several layers (paragraph, span, text run). Running out of levels before
/// reaching the page or the window counts as editable.
const EDITABLE_LEVELS: usize = 24;
/// Limits for reading the text inside a control that has no name itself.
const DESCEND_LEVELS: usize = 3;
const DESCEND_NODES: usize = 16;
const LABEL_MAX_CHARS: usize = 200;

/// One accessibility element. `value` may only be asked of static text.
pub(crate) trait AxNode: Sized {
    fn role(&self) -> Option<String>;
    fn title(&self) -> Option<String>;
    fn description(&self) -> Option<String>;
    fn static_text(&self) -> Option<String>;
    fn parent(&self) -> Option<Self>;
    fn children(&self, limit: usize) -> Vec<Self>;
}

fn is_editable(role: Option<&str>) -> bool {
    matches!(
        role,
        Some("AXTextField" | "AXTextArea" | "AXComboBox" | "AXSearchField" | "AXSecureTextField")
    )
}

/// Where an editable field cannot be any further up.
fn is_boundary(role: Option<&str>) -> bool {
    matches!(
        role,
        Some("AXWebArea" | "AXWindow" | "AXSheet" | "AXMenu" | "AXMenuBar" | "AXApplication")
    )
}

/// Controls whose visible text is their name, so it can be read from inside.
fn is_named_by_content(role: Option<&str>) -> bool {
    matches!(
        role,
        Some(
            "AXButton"
                | "AXLink"
                | "AXMenuItem"
                | "AXMenuButton"
                | "AXPopUpButton"
                | "AXCheckBox"
                | "AXRadioButton"
        )
    )
}

fn clean(text: Option<String>) -> Option<String> {
    let text: String = text?
        .replace(['\r', '\n', '\t'], " ")
        .trim()
        .chars()
        .take(LABEL_MAX_CHARS)
        .collect();
    (!text.is_empty()).then_some(text)
}

/// Whether the element is, or is inside, something the person types into.
fn inside_editable<N: AxNode>(node: &N) -> bool {
    let role = node.role();
    if is_editable(role.as_deref()) {
        return true;
    }
    if is_boundary(role.as_deref()) {
        return false;
    }
    let mut current = node.parent();
    for _ in 0..EDITABLE_LEVELS {
        let Some(node) = current else { return false };
        let role = node.role();
        if is_editable(role.as_deref()) {
            return true;
        }
        if is_boundary(role.as_deref()) {
            return false;
        }
        current = node.parent();
    }
    true
}

fn text_inside<N: AxNode>(node: &N, levels: usize, budget: &mut usize, out: &mut Vec<String>) {
    if levels == 0 {
        return;
    }
    for child in node.children(DESCEND_NODES) {
        if *budget == 0 {
            return;
        }
        *budget -= 1;
        let role = child.role();
        if is_editable(role.as_deref()) {
            continue;
        }
        let text = if role.as_deref() == Some("AXStaticText") {
            clean(child.static_text())
        } else {
            clean(child.title()).or_else(|| clean(child.description()))
        };
        match text {
            Some(text) => out.push(text),
            None => text_inside(&child, levels - 1, budget, out),
        }
    }
}

/// The role and label of a clicked element: its own name, the text inside a
/// control, or the name of a close ancestor. A field someone types into
/// gives its name, never its contents.
pub(crate) fn label_for<N: AxNode>(leaf: N) -> Option<(Option<String>, Option<String>)> {
    let leaf_role = leaf.role();
    // Only the text itself needs this: names (AXTitle, AXDescription) are
    // the app's words. Asked once, since it walks the ancestors.
    let typed = inside_editable(&leaf);
    let mut current = leaf;
    for _ in 0..LABEL_LEVELS {
        let role = current.role();
        let mut label = None;
        // Chrome names a text run after its own text, so inside a field only
        // the field itself may give a name.
        if !typed || is_editable(role.as_deref()) {
            label = clean(current.title()).or_else(|| clean(current.description()));
        }
        if label.is_none() && !typed {
            if role.as_deref() == Some("AXStaticText") {
                label = clean(current.static_text());
            } else if is_named_by_content(role.as_deref()) {
                let mut parts = Vec::new();
                text_inside(&current, DESCEND_LEVELS, &mut { DESCEND_NODES }, &mut parts);
                label = clean(Some(parts.join(" ")));
            }
        }
        if label.is_some() {
            return Some((role, label));
        }
        if typed && is_editable(role.as_deref()) {
            break;
        }
        match current.parent() {
            Some(parent) => current = parent,
            None => break,
        }
    }
    leaf_role.map(|role| (Some(role), None))
}

/// The switch that makes an app publish its pages, or `None` for an app that
/// has none. A browser's other channels and installed web apps start with
/// the same bundle id.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn page_flag(bundle_id: Option<&str>, has_electron: bool) -> Option<&'static str> {
    const CHROMIUM: [&str; 8] = [
        "com.google.chrome",
        "org.chromium.chromium",
        "com.microsoft.edgemac",
        "com.brave.browser",
        "company.thebrowser.browser",
        "company.thebrowser.dia",
        "com.vivaldi.vivaldi",
        "com.operasoftware.opera",
    ];
    if let Some(id) = bundle_id.map(str::to_ascii_lowercase) {
        let chromium = CHROMIUM.iter().any(|known| {
            id.strip_prefix(known)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
        });
        if chromium {
            return Some("AXEnhancedUserInterface");
        }
    }
    has_electron.then_some("AXManualAccessibility")
}

/// How long the pointer stays over an app before it is asked, so crossing a
/// window on the way somewhere else changes nothing in it.
const DWELL: Duration = Duration::from_millis(250);

#[derive(Default)]
pub(crate) struct Dwell {
    over: Option<(i64, Instant)>,
    asked: Option<i64>,
}

impl Dwell {
    /// The app to ask now: once each time the pointer settles on a new one.
    pub(crate) fn settled(&mut self, pid: Option<i64>, now: Instant) -> Option<i64> {
        let Some(pid) = pid else {
            self.over = None;
            return None;
        };
        match self.over {
            Some((over, since)) if over == pid => {
                if self.asked == Some(pid) || now.duration_since(since) < DWELL {
                    return None;
                }
                self.asked = Some(pid);
                Some(pid)
            }
            _ => {
                self.over = Some((pid, now));
                None
            }
        }
    }
}

#[cfg(target_os = "macos")]
pub(crate) mod macos {
    use std::ffi::{c_void, CStr, CString};
    use std::os::raw::c_char;
    use std::path::Path;
    use std::sync::mpsc;
    use std::time::Instant;

    use objc2::msg_send;
    use objc2::rc::{autoreleasepool, Retained};
    use objc2::runtime::{AnyClass, AnyObject};

    use super::{page_flag, AxNode, Dwell};

    const UTF8: u32 = 0x0800_0100;
    const SUCCESS: i32 = 0;
    /// Each question to another app gives up after this.
    const TIMEOUT_SECONDS: f32 = 0.25;

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrusted() -> u8;
        fn AXUIElementCreateApplication(pid: i32) -> *mut c_void;
        fn AXUIElementSetMessagingTimeout(element: *mut c_void, seconds: f32) -> i32;
        fn AXUIElementCopyAttributeValue(
            element: *mut c_void,
            attribute: *const c_void,
            value: *mut *mut c_void,
        ) -> i32;
        fn AXUIElementCopyAttributeValues(
            element: *mut c_void,
            attribute: *const c_void,
            index: isize,
            max: isize,
            values: *mut *mut c_void,
        ) -> i32;
        fn AXUIElementSetAttributeValue(
            element: *mut c_void,
            attribute: *const c_void,
            value: *const c_void,
        ) -> i32;
        fn AXUIElementGetTypeID() -> usize;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFBooleanTrue: *const c_void;
        static kCFBooleanFalse: *const c_void;
        fn CFStringCreateWithCString(a: *const c_void, s: *const c_char, e: u32) -> *const c_void;
        fn CFStringGetCString(s: *const c_void, b: *mut c_char, n: isize, e: u32) -> u8;
        fn CFStringGetTypeID() -> usize;
        fn CFBooleanGetTypeID() -> usize;
        fn CFBooleanGetValue(b: *const c_void) -> u8;
        fn CFGetTypeID(cf: *const c_void) -> usize;
        fn CFArrayGetTypeID() -> usize;
        fn CFArrayGetCount(a: *const c_void) -> isize;
        fn CFArrayGetValueAtIndex(a: *const c_void, i: isize) -> *const c_void;
        fn CFRetain(cf: *const c_void) -> *const c_void;
        fn CFRelease(cf: *const c_void);
    }

    /// A +1 Core Foundation reference, released on drop. Never null.
    pub(crate) struct Owned(*mut c_void);

    impl Owned {
        /// SAFETY: `ptr` is null or a +1 reference the caller gives up.
        pub(crate) unsafe fn new(ptr: *mut c_void) -> Option<Self> {
            // Not `then_some`: it builds and drops `Self` even when null.
            (!ptr.is_null()).then(|| Self(ptr))
        }
    }

    impl Drop for Owned {
        fn drop(&mut self) {
            // SAFETY: a +1 reference, released once.
            unsafe { CFRelease(self.0) }
        }
    }

    fn cf_string(text: &str) -> Option<Owned> {
        let text = CString::new(text).ok()?;
        // SAFETY: a NUL-terminated string and the default allocator.
        unsafe {
            Owned::new(CFStringCreateWithCString(std::ptr::null(), text.as_ptr(), UTF8).cast_mut())
        }
    }

    fn attribute(element: &Owned, name: &str) -> Option<Owned> {
        let name = cf_string(name)?;
        let mut value = std::ptr::null_mut();
        // SAFETY: both references are live; `value` is +1 on success.
        unsafe {
            let err = AXUIElementCopyAttributeValue(element.0, name.0, &mut value);
            Owned::new(value).filter(|_| err == SUCCESS)
        }
    }

    impl AxNode for Owned {
        fn role(&self) -> Option<String> {
            text(self, "AXRole")
        }
        fn title(&self) -> Option<String> {
            text(self, "AXTitle")
        }
        fn description(&self) -> Option<String> {
            text(self, "AXDescription")
        }
        fn static_text(&self) -> Option<String> {
            text(self, "AXValue")
        }
        fn parent(&self) -> Option<Self> {
            let parent = attribute(self, "AXParent")?;
            // SAFETY: a live reference.
            unsafe { CFGetTypeID(parent.0) == AXUIElementGetTypeID() }.then_some(parent)
        }
        fn children(&self, limit: usize) -> Vec<Self> {
            let Some(name) = cf_string("AXChildren") else {
                return Vec::new();
            };
            let mut values = std::ptr::null_mut();
            // SAFETY: `values` is a +1 array on success. Items belong to the
            // array, so each kept one is retained.
            unsafe {
                let err =
                    AXUIElementCopyAttributeValues(self.0, name.0, 0, limit as isize, &mut values);
                let Some(array) = Owned::new(values).filter(|_| err == SUCCESS) else {
                    return Vec::new();
                };
                if CFGetTypeID(array.0) != CFArrayGetTypeID() {
                    return Vec::new();
                }
                (0..CFArrayGetCount(array.0))
                    .filter_map(|i| {
                        let item = CFArrayGetValueAtIndex(array.0, i);
                        (!item.is_null() && CFGetTypeID(item) == AXUIElementGetTypeID())
                            .then(|| Owned::new(CFRetain(item).cast_mut()))
                            .flatten()
                    })
                    .collect()
            }
        }
    }

    /// A string attribute, or `None` when it is anything but a string.
    fn text(element: &Owned, name: &str) -> Option<String> {
        let value = attribute(element, name)?;
        let mut buf = [0 as c_char; 1024];
        // SAFETY: `value` is live, checked to be a string, and the buffer's
        // length is passed.
        unsafe {
            if CFGetTypeID(value.0) != CFStringGetTypeID()
                || CFStringGetCString(value.0, buf.as_mut_ptr(), buf.len() as isize, UTF8) == 0
            {
                return None;
            }
            Some(CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned())
        }
    }

    /// An app this recording switched on, to be switched off at the end.
    struct Woken {
        app: Retained<AnyObject>,
        pid: i32,
        flag: &'static str,
    }

    /// Asks the apps under the pointer for their pages until it is dropped.
    pub(crate) struct PageLabels {
        apps: Option<mpsc::Sender<i32>>,
        dwell: Dwell,
    }

    impl PageLabels {
        pub(crate) fn start() -> Self {
            // SAFETY: no arguments; reads this process's own permission.
            if unsafe { AXIsProcessTrusted() } == 0 {
                return Self {
                    apps: None,
                    dwell: Dwell::default(),
                };
            }
            let (apps, asked) = mpsc::channel::<i32>();
            let worker = std::thread::Builder::new()
                .name("clipy-page-labels".into())
                .spawn(move || run(asked));
            Self {
                apps: worker.is_ok().then_some(apps),
                dwell: Dwell::default(),
            }
        }

        /// The app whose window is under the pointer. Returns at once.
        pub(crate) fn over(&mut self, pid: Option<i64>) {
            let settled = self.dwell.settled(pid, Instant::now());
            if let (Some(pid), Some(apps)) = (settled, &self.apps) {
                if let Ok(pid) = i32::try_from(pid) {
                    let _ = apps.send(pid);
                }
            }
        }
    }

    fn run(asked: mpsc::Receiver<i32>) {
        let mut seen: Vec<(i32, Option<Woken>)> = Vec::new();
        // Ends when the recording drops its side.
        for pid in asked {
            // A pid seen before may since belong to another app.
            if let Some(i) = seen.iter().position(|(known, _)| *known == pid) {
                if seen[i]
                    .1
                    .as_ref()
                    .is_none_or(|woken| !terminated(&woken.app))
                {
                    continue;
                }
                seen.remove(i);
            }
            let woken = objc2::exception::catch(|| autoreleasepool(|_| wake(pid)))
                .ok()
                .flatten();
            seen.push((pid, woken));
        }
        for woken in seen.into_iter().filter_map(|(_, woken)| woken) {
            if !terminated(&woken.app) {
                let _ = set_flag(woken.pid, woken.flag, false);
            }
        }
    }

    fn terminated(app: &AnyObject) -> bool {
        // SAFETY: an NSRunningApplication; `isTerminated` returns BOOL.
        unsafe { msg_send![app, isTerminated] }
    }

    fn wake(pid: i32) -> Option<Woken> {
        if pid <= 0 || pid == std::process::id() as i32 {
            return None;
        }
        let class = AnyClass::get(c"NSRunningApplication")?;
        // SAFETY: documented NSRunningApplication and NSURL selectors, usable
        // off the main thread, with matching return types.
        let (app, bundle_id, path) = unsafe {
            let app: Option<Retained<AnyObject>> =
                msg_send![class, runningApplicationWithProcessIdentifier: pid];
            let app = app?;
            let id: Option<Retained<AnyObject>> = msg_send![&*app, bundleIdentifier];
            let url: Option<Retained<AnyObject>> = msg_send![&*app, bundleURL];
            let path: Option<Retained<AnyObject>> = match &url {
                Some(url) => msg_send![&**url, path],
                None => None,
            };
            (app, ns_string(id.as_deref()), ns_string(path.as_deref()))
        };
        let has_electron = path.is_some_and(|path| {
            Path::new(&path)
                .join("Contents/Frameworks/Electron Framework.framework")
                .exists()
        });
        let flag = page_flag(bundle_id.as_deref(), has_electron)?;
        if is_on(pid, flag) {
            return None;
        }
        // Chrome may answer with an error and switch on all the same, so an
        // error is only believed when the flag still reads as off.
        (set_flag(pid, flag, true) || is_on(pid, flag)).then_some(Woken { app, pid, flag })
    }

    fn ns_string(string: Option<&AnyObject>) -> Option<String> {
        let string = string?;
        // SAFETY: an NSString; the returned buffer outlives this copy.
        unsafe {
            let utf8: *const c_char = msg_send![string, UTF8String];
            (!utf8.is_null()).then(|| CStr::from_ptr(utf8).to_string_lossy().into_owned())
        }
    }

    fn application(pid: i32) -> Option<Owned> {
        // SAFETY: a +1 element for a pid; the timeout applies to it alone.
        unsafe {
            let app = Owned::new(AXUIElementCreateApplication(pid))?;
            AXUIElementSetMessagingTimeout(app.0, TIMEOUT_SECONDS);
            Some(app)
        }
    }

    fn is_on(pid: i32, flag: &str) -> bool {
        application(pid)
            .and_then(|app| attribute(&app, flag))
            // SAFETY: a live reference, checked to be a boolean.
            .is_some_and(|value| unsafe {
                CFGetTypeID(value.0) == CFBooleanGetTypeID() && CFBooleanGetValue(value.0) != 0
            })
    }

    fn set_flag(pid: i32, flag: &str, on: bool) -> bool {
        let (Some(app), Some(name)) = (application(pid), cf_string(flag)) else {
            return false;
        };
        // SAFETY: live references and constant booleans.
        unsafe {
            let value = if on { kCFBooleanTrue } else { kCFBooleanFalse };
            AXUIElementSetAttributeValue(app.0, name.0, value) == SUCCESS
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Releasing a null reference ends the process, so these fail by
        /// taking the whole test run down.
        #[test]
        fn a_null_reference_is_none() {
            // SAFETY: null is allowed.
            assert!(unsafe { Owned::new(std::ptr::null_mut()) }.is_none());
        }

        #[test]
        fn an_attribute_the_element_does_not_have_is_none() {
            // No app has this pid, so every question comes back empty.
            let app = application(i32::MAX).unwrap();
            assert!(attribute(&app, "AXTitle").is_none());
            assert_eq!(app.title(), None);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::rc::{Rc, Weak};

    use super::*;

    /// A page: role, name, text, children.
    struct El(&'static str, &'static str, &'static str, Vec<El>);

    struct Node {
        role: String,
        name: String,
        text: String,
        parent: Weak<Node>,
        children: Vec<Rc<Node>>,
    }

    #[derive(Clone)]
    struct Fake(Rc<Node>);

    fn build(el: &El, parent: Weak<Node>) -> Rc<Node> {
        Rc::new_cyclic(|me| Node {
            role: el.0.into(),
            name: el.1.into(),
            text: el.2.into(),
            parent,
            children: el.3.iter().map(|child| build(child, me.clone())).collect(),
        })
    }

    fn some(text: &str) -> Option<String> {
        (!text.is_empty()).then(|| text.to_string())
    }

    impl AxNode for Fake {
        fn role(&self) -> Option<String> {
            some(&self.0.role)
        }
        fn title(&self) -> Option<String> {
            some(&self.0.name)
        }
        fn description(&self) -> Option<String> {
            None
        }
        fn static_text(&self) -> Option<String> {
            assert_eq!(self.0.role, "AXStaticText", "only static text may be read");
            some(&self.0.text)
        }
        fn parent(&self) -> Option<Self> {
            self.0.parent.upgrade().map(Fake)
        }
        fn children(&self, limit: usize) -> Vec<Self> {
            self.0
                .children
                .iter()
                .take(limit)
                .cloned()
                .map(Fake)
                .collect()
        }
    }

    /// The label of the element reached by `path` (child indexes) in a page.
    fn label(page: Vec<El>, path: &[usize]) -> (Option<String>, Option<String>) {
        let root = build(&El("AXWebArea", "", "", page), Weak::new());
        let mut node = root.clone();
        for i in path {
            node = node.children[*i].clone();
        }
        label_for(Fake(node)).unwrap()
    }

    fn found(role: &str, text: &str) -> (Option<String>, Option<String>) {
        (Some(role.into()), Some(text.into()))
    }

    fn text(text: &'static str) -> El {
        El("AXStaticText", "", text, vec![])
    }

    fn group(children: Vec<El>) -> El {
        El("AXGroup", "", "", children)
    }

    #[test]
    fn a_web_button_is_named_by_the_text_inside_it() {
        let button = || {
            El(
                "AXButton",
                "",
                "",
                vec![group(vec![]), group(vec![text("Close"), text("tab")])],
            )
        };
        assert_eq!(label(vec![button()], &[0]), found("AXButton", "Close tab"));
        // The icon in it was hit.
        assert_eq!(
            label(vec![button()], &[0, 0]),
            found("AXButton", "Close tab")
        );
        // Its text was hit.
        assert_eq!(
            label(vec![button()], &[0, 1, 0]),
            found("AXStaticText", "Close")
        );
    }

    #[test]
    fn a_name_wins_over_content_and_a_named_ancestor_is_used() {
        let page = || vec![El("AXLink", "Pricing", "", vec![group(vec![])])];
        assert_eq!(label(page(), &[0]), found("AXLink", "Pricing"));
        assert_eq!(label(page(), &[0, 0]), found("AXLink", "Pricing"));
    }

    #[test]
    fn a_plain_group_does_not_take_text_from_the_page() {
        let page = vec![group(vec![text("Dear diary"), text("Secret")])];
        assert_eq!(label(page, &[0]), (Some("AXGroup".into()), None));
    }

    #[test]
    fn typed_text_is_never_a_label() {
        for role in [
            "AXTextField",
            "AXTextArea",
            "AXComboBox",
            "AXSecureTextField",
        ] {
            // Chrome also names the text run after its text.
            let page = |name| {
                vec![El(
                    role,
                    name,
                    "",
                    vec![group(vec![El(
                        "AXStaticText",
                        "hunter2",
                        "hunter2",
                        vec![],
                    )])],
                )]
            };
            for path in [&[0][..], &[0, 0], &[0, 0, 0]] {
                let (_, unnamed) = label(page(""), path);
                assert_eq!(unnamed, None, "{role} {path:?}");
                assert_eq!(
                    label(page("Search"), path),
                    found(role, "Search"),
                    "{role} {path:?}"
                );
            }
        }
    }

    #[test]
    fn text_deep_in_an_editor_is_still_typed_text() {
        let mut inner = text("my private note");
        for _ in 0..12 {
            inner = group(vec![inner]);
        }
        let path = [0; 14];
        let (_, found) = label(vec![El("AXTextArea", "", "", vec![inner])], &path[..14]);
        assert_eq!(found, None);
    }

    #[test]
    fn too_deep_to_tell_counts_as_typed() {
        let mut inner = text("unknown");
        for _ in 0..EDITABLE_LEVELS + 2 {
            inner = group(vec![inner]);
        }
        let path = vec![0; EDITABLE_LEVELS + 3];
        assert_eq!(label(vec![inner], &path).1, None);
    }

    #[test]
    fn a_field_inside_a_control_is_skipped() {
        let page = vec![El(
            "AXLink",
            "",
            "",
            vec![
                text("Rename"),
                El("AXTextField", "typed", "", vec![text("typed")]),
            ],
        )];
        assert_eq!(label(page, &[0]), found("AXLink", "Rename"));
    }

    #[test]
    fn passing_over_an_app_does_not_ask_it() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut dwell = Dwell::default();
        assert_eq!(dwell.settled(Some(1), at(0)), None);
        assert_eq!(dwell.settled(Some(2), at(100)), None);
        assert_eq!(dwell.settled(Some(1), at(200)), None);
        assert_eq!(dwell.settled(Some(1), at(300)), None);
        assert_eq!(dwell.settled(Some(1), at(460)), Some(1));
        assert_eq!(dwell.settled(Some(1), at(900)), None);
        assert_eq!(dwell.settled(None, at(950)), None);
        assert_eq!(dwell.settled(Some(2), at(1000)), None);
        assert_eq!(dwell.settled(Some(2), at(1300)), Some(2));
    }

    #[test]
    fn only_browsers_and_electron_apps_are_asked() {
        let chromium = Some("AXEnhancedUserInterface");
        assert_eq!(page_flag(Some("com.google.Chrome"), false), chromium);
        assert_eq!(page_flag(Some("com.google.Chrome.beta"), false), chromium);
        assert_eq!(
            page_flag(Some("com.google.Chrome.app.abc"), false),
            chromium
        );
        assert_eq!(page_flag(Some("com.microsoft.edgemac"), false), chromium);
        assert_eq!(
            page_flag(Some("com.google.ChromeRemoteDesktop"), false),
            None
        );
        assert_eq!(page_flag(Some("com.apple.Safari"), false), None);
        assert_eq!(
            page_flag(Some("com.tinyspeck.slackmacgap"), true),
            Some("AXManualAccessibility")
        );
        assert_eq!(page_flag(None, false), None);
    }
}
