//! Noticing a call, without joining it.
//!
//! The app asks the system every few seconds which processes are using the
//! microphone (Core Audio on macOS, the capture device's audio sessions on
//! Windows) and hands their bundle ids or executable names to
//! [`Detector::observe`]. A call app holding the microphone for a few
//! seconds is a call starting; letting go of it for a little longer is the
//! call ending. A browser holding the microphone is probably a web call
//! (Meet, Zoom in the browser, Teams on the web), and is offered the same
//! way, named as the browser.
//!
//! Nothing here reads audio, window titles or URLs.

/// What kind of app holds the microphone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A call app: Zoom, Teams, Slack huddles, FaceTime...
    Call,
    /// A browser: a web call, most likely.
    Browser,
}

#[derive(Debug, PartialEq, Eq)]
pub struct App {
    /// Stable key, for snoozing and settings.
    pub key: &'static str,
    /// The name shown to the user.
    pub name: &'static str,
    pub kind: Kind,
    /// macOS bundle ids. A helper process's id that starts with one of these
    /// followed by `.` counts as the app (`com.google.Chrome.helper`).
    pub mac: &'static [&'static str],
    /// Windows executable names, lowercase.
    pub windows: &'static [&'static str],
}

pub static APPS: &[App] = &[
    App {
        key: "zoom",
        name: "Zoom",
        kind: Kind::Call,
        mac: &["us.zoom.xos"],
        windows: &["zoom.exe"],
    },
    App {
        key: "teams",
        name: "Microsoft Teams",
        kind: Kind::Call,
        mac: &["com.microsoft.teams2", "com.microsoft.teams"],
        windows: &["ms-teams.exe", "teams.exe"],
    },
    App {
        key: "webex",
        name: "Webex",
        kind: Kind::Call,
        mac: &["Cisco-Systems.Spark", "com.webex.meetingmanager"],
        windows: &["webexmta.exe", "ciscocollabhost.exe", "webex.exe"],
    },
    App {
        key: "slack",
        name: "Slack",
        kind: Kind::Call,
        mac: &["com.tinyspeck.slackmacgap"],
        windows: &["slack.exe"],
    },
    App {
        key: "discord",
        name: "Discord",
        kind: Kind::Call,
        mac: &["com.hnc.Discord"],
        windows: &["discord.exe"],
    },
    App {
        key: "facetime",
        name: "FaceTime",
        kind: Kind::Call,
        mac: &["com.apple.FaceTime", "com.apple.avconferenced"],
        windows: &[],
    },
    App {
        key: "skype",
        name: "Skype",
        kind: Kind::Call,
        mac: &["com.skype.skype"],
        windows: &["skype.exe"],
    },
    App {
        key: "whatsapp",
        name: "WhatsApp",
        kind: Kind::Call,
        mac: &["net.whatsapp.WhatsApp", "desktop.WhatsApp"],
        windows: &["whatsapp.exe", "whatsapp.root.exe"],
    },
    App {
        key: "signal",
        name: "Signal",
        kind: Kind::Call,
        mac: &["org.whispersystems.signal-desktop"],
        windows: &["signal.exe"],
    },
    App {
        key: "telegram",
        name: "Telegram",
        kind: Kind::Call,
        mac: &["ru.keepcoder.Telegram", "org.telegram.desktop"],
        windows: &["telegram.exe"],
    },
    App {
        key: "gotomeeting",
        name: "GoTo Meeting",
        kind: Kind::Call,
        mac: &["com.logmein.GoToMeeting", "com.logmein.goto"],
        windows: &["g2mcomm.exe", "goto.exe"],
    },
    App {
        key: "ringcentral",
        name: "RingCentral",
        kind: Kind::Call,
        mac: &["com.ringcentral.glip", "com.ringcentral.RingCentralVideo"],
        windows: &["ringcentral.exe"],
    },
    App {
        key: "chime",
        name: "Amazon Chime",
        kind: Kind::Call,
        mac: &["com.amazon.Amazon-Chime"],
        windows: &["chime.exe"],
    },
    App {
        key: "tuple",
        name: "Tuple",
        kind: Kind::Call,
        mac: &["app.tuple.app"],
        windows: &["tuple.exe"],
    },
    App {
        key: "jitsi",
        name: "Jitsi Meet",
        kind: Kind::Call,
        mac: &["org.jitsi.jitsi-meet"],
        windows: &["jitsi meet.exe"],
    },
    App {
        key: "chrome",
        name: "Chrome",
        kind: Kind::Browser,
        mac: &["com.google.Chrome"],
        windows: &["chrome.exe"],
    },
    App {
        key: "edge",
        name: "Microsoft Edge",
        kind: Kind::Browser,
        mac: &["com.microsoft.edgemac"],
        windows: &["msedge.exe"],
    },
    App {
        key: "firefox",
        name: "Firefox",
        kind: Kind::Browser,
        mac: &["org.mozilla.firefox"],
        windows: &["firefox.exe"],
    },
    App {
        key: "safari",
        name: "Safari",
        kind: Kind::Browser,
        mac: &["com.apple.Safari", "com.apple.WebKit.GPU"],
        windows: &[],
    },
    App {
        key: "arc",
        name: "Arc",
        kind: Kind::Browser,
        mac: &["company.thebrowser.Browser"],
        windows: &["arc.exe"],
    },
    App {
        key: "brave",
        name: "Brave",
        kind: Kind::Browser,
        mac: &["com.brave.Browser"],
        windows: &["brave.exe"],
    },
    App {
        key: "opera",
        name: "Opera",
        kind: Kind::Browser,
        mac: &["com.operasoftware.Opera"],
        windows: &["opera.exe"],
    },
    App {
        key: "vivaldi",
        name: "Vivaldi",
        kind: Kind::Browser,
        mac: &["com.vivaldi.Vivaldi"],
        windows: &["vivaldi.exe"],
    },
];

/// The app a microphone client belongs to: a macOS bundle id (case-sensitive,
/// as the system reports it, helpers included) or a Windows executable name
/// (any case, with or without its folder).
pub fn identify(client: &str) -> Option<&'static App> {
    let client = client.trim();
    if client.is_empty() {
        return None;
    }
    let exe = client
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(client)
        .to_lowercase();
    APPS.iter().find(|app| {
        app.windows.iter().any(|w| *w == exe)
            || app.mac.iter().any(|id| {
                client == *id
                    || client
                        .strip_prefix(id)
                        .is_some_and(|rest| rest.starts_with('.'))
            })
    })
}

/// A call app must hold the microphone this long before it counts.
pub const START_HOLD_MS: u64 = 3_000;
/// The microphone must be free this long before the call counts as over.
/// Long, because some apps let go of the microphone while you are muted
/// (and take it again to unmute or switch devices), and a call that ends
/// stops a recording the user agreed to.
pub const END_GRACE_MS: u64 = 45_000;
/// How long a dismissed offer stays quiet for that app.
pub const SNOOZE_MS: u64 = 30 * 60 * 1000;

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    /// Offer to record. Only when Clipy is not recording and the app is not
    /// snoozed.
    Started(&'static App),
    /// The call that was offered has ended.
    Ended(&'static App),
}

#[derive(Debug)]
enum Phase {
    Idle,
    Holding {
        app: &'static App,
        since: u64,
    },
    InCall {
        app: &'static App,
        /// When the app was first seen without the microphone, since it last
        /// had it.
        gone_since: Option<u64>,
        offered: bool,
    },
}

#[derive(Debug)]
pub struct Detector {
    phase: Phase,
    snoozed: Vec<(&'static str, u64)>,
}

impl Default for Detector {
    fn default() -> Self {
        Self::new()
    }
}

impl Detector {
    pub fn new() -> Self {
        Self {
            phase: Phase::Idle,
            snoozed: Vec::new(),
        }
    }

    /// No offers for `app_key` until `until_ms`.
    pub fn snooze(&mut self, app_key: &str, until_ms: u64) {
        self.snoozed.retain(|(key, _)| *key != app_key);
        if let Some(app) = APPS.iter().find(|a| a.key == app_key) {
            self.snoozed.push((app.key, until_ms));
        }
    }

    fn is_snoozed(&self, app: &App, now: u64) -> bool {
        self.snoozed
            .iter()
            .any(|(key, until)| *key == app.key && now < *until)
    }

    /// The app in a call, if one is.
    pub fn current(&self) -> Option<&'static App> {
        match self.phase {
            Phase::InCall { app, .. } => Some(app),
            _ => None,
        }
    }

    /// One look at the microphone's clients at `now_ms`. `recording` is true
    /// while Clipy itself records (no offer then: it is already recording).
    pub fn observe(&mut self, now_ms: u64, clients: &[&str], recording: bool) -> Option<Event> {
        let apps: Vec<&'static App> = clients.iter().filter_map(|c| identify(c)).collect();
        let seen = |app: &App| apps.iter().any(|a| a.key == app.key);
        // A call app wins over a browser when both hold the microphone.
        let candidate = apps
            .iter()
            .find(|a| a.kind == Kind::Call)
            .or_else(|| apps.first())
            .copied();
        match self.phase {
            Phase::Idle => {
                if let Some(app) = candidate {
                    self.phase = Phase::Holding { app, since: now_ms };
                }
                None
            }
            Phase::Holding { app, since } => {
                if !seen(app) {
                    self.phase = match candidate {
                        Some(next) => Phase::Holding {
                            app: next,
                            since: now_ms,
                        },
                        None => Phase::Idle,
                    };
                    return None;
                }
                if now_ms.saturating_sub(since) < START_HOLD_MS {
                    return None;
                }
                let offered = !recording && !self.is_snoozed(app, now_ms);
                self.phase = Phase::InCall {
                    app,
                    gone_since: None,
                    offered,
                };
                offered.then_some(Event::Started(app))
            }
            Phase::InCall {
                app,
                gone_since,
                offered,
            } => {
                if seen(app) {
                    self.phase = Phase::InCall {
                        app,
                        gone_since: None,
                        offered,
                    };
                    return None;
                }
                let since = gone_since.unwrap_or(now_ms);
                if now_ms.saturating_sub(since) < END_GRACE_MS {
                    self.phase = Phase::InCall {
                        app,
                        gone_since: Some(since),
                        offered,
                    };
                    return None;
                }
                self.phase = Phase::Idle;
                offered.then_some(Event::Ended(app))
            }
        }
    }
}

/// Record, chosen on a call's offer. The first recording to start after it
/// is that call's, and only that recording is stopped when the call ends.
#[derive(Debug, Default)]
pub struct Accepted {
    app: Option<&'static str>,
    recording: Option<String>,
}

impl Accepted {
    /// Record was chosen for `app_key`'s call.
    pub fn accept(&mut self, app_key: &'static str) {
        *self = Self {
            app: Some(app_key),
            recording: None,
        };
    }

    /// Forget the answer, as when call detection is turned off.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// One look at the id of the recording in flight (`None` while nothing
    /// records). Once the call's recording is over the answer is used up, so
    /// a later recording is never stopped for the call.
    pub fn observe(&mut self, recording: Option<&str>) {
        match (self.recording.as_deref(), recording) {
            (None, Some(id)) if self.app.is_some() => self.recording = Some(id.to_string()),
            (Some(call), now) if now != Some(call) => self.clear(),
            _ => {}
        }
    }

    /// `app_key`'s call ended: whether to stop `recording`, the one in
    /// flight. The answer is used up either way.
    pub fn call_ended(&mut self, app_key: &str, recording: Option<&str>) -> bool {
        let stop = self.app == Some(app_key)
            && recording.is_some()
            && self.recording.as_deref() == recording;
        self.clear();
        stop
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_call_s_recording_is_stopped_when_the_call_ends() {
        let mut a = Accepted::default();
        a.accept("zoom");
        a.observe(None);
        a.observe(Some("take-1"));
        assert!(a.call_ended("zoom", Some("take-1")));
        // Used up: the next call's end stops nothing.
        a.observe(Some("take-2"));
        assert!(!a.call_ended("zoom", Some("take-2")));
    }

    #[test]
    fn a_recording_started_after_the_call_s_recording_is_never_stopped() {
        let mut a = Accepted::default();
        a.accept("zoom");
        a.observe(Some("meeting"));
        a.observe(None); // the meeting recording was stopped early
        a.observe(Some("bug-repro"));
        assert!(!a.call_ended("zoom", Some("bug-repro")));
    }

    #[test]
    fn nothing_is_stopped_without_a_recording_for_that_call() {
        let mut a = Accepted::default();
        a.accept("zoom");
        assert!(!a.call_ended("zoom", None));

        a.accept("zoom");
        a.observe(Some("take"));
        assert!(!a.call_ended("teams", Some("take")));

        // Detection turned off and on again, then a later call: the old
        // answer does not carry over to a recording made in it.
        a.accept("zoom");
        a.clear();
        a.observe(Some("later"));
        assert!(!a.call_ended("zoom", Some("later")));
    }

    #[test]
    fn identifies_bundle_ids_helpers_and_executables() {
        assert_eq!(identify("us.zoom.xos").unwrap().name, "Zoom");
        assert_eq!(identify("com.google.Chrome.helper").unwrap().key, "chrome");
        assert_eq!(
            identify(r"C:\Program Files\Zoom\bin\Zoom.exe").unwrap().key,
            "zoom"
        );
        assert_eq!(identify("MS-Teams.exe").unwrap().key, "teams");
        assert!(identify("com.google.Chromeish").is_none());
        assert!(identify("online.clipy.desktop").is_none());
        assert!(identify("").is_none());
    }

    #[test]
    fn every_app_key_is_unique() {
        let mut keys: Vec<_> = APPS.iter().map(|a| a.key).collect();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), APPS.len());
    }

    fn run(d: &mut Detector, steps: &[(u64, &[&str], bool)]) -> Vec<(u64, String)> {
        steps
            .iter()
            .filter_map(|(t, clients, rec)| {
                d.observe(*t, clients, *rec).map(|e| {
                    (
                        *t,
                        match e {
                            Event::Started(a) => format!("start {}", a.key),
                            Event::Ended(a) => format!("end {}", a.key),
                        },
                    )
                })
            })
            .collect()
    }

    #[test]
    fn a_call_is_offered_after_the_hold_and_ends_after_the_grace() {
        let mut d = Detector::new();
        let zoom: &[&str] = &["us.zoom.xos"];
        let none: &[&str] = &[];
        let events = run(
            &mut d,
            &[
                (0, zoom, false),
                (2_000, zoom, false),
                (4_000, zoom, false),
                (6_000, none, false), // a blip while switching devices
                (8_000, zoom, false),
                (20_000, none, false), // muted for a while: still the call
                (64_000, zoom, false),
                (70_000, none, false),
                (114_000, none, false),
                (115_000, none, false),
            ],
        );
        assert_eq!(
            events,
            [(4_000, "start zoom".into()), (115_000, "end zoom".into())]
        );
    }

    #[test]
    fn a_short_grab_of_the_mic_is_not_a_call() {
        let mut d = Detector::new();
        let events = run(
            &mut d,
            &[
                (0, &["com.hnc.Discord"], false),
                (1_000, &[], false),
                (5_000, &[], false),
            ],
        );
        assert!(events.is_empty());
    }

    #[test]
    fn no_offer_while_clipy_records_and_no_end_for_an_unoffered_call() {
        let mut d = Detector::new();
        let slack: &[&str] = &["com.tinyspeck.slackmacgap"];
        let events = run(
            &mut d,
            &[
                (0, slack, true),
                (4_000, slack, true),
                (10_000, &[], false),
                (20_000, &[], false),
            ],
        );
        assert!(events.is_empty());
    }

    #[test]
    fn a_snoozed_app_is_not_offered_until_the_snooze_ends() {
        let mut d = Detector::new();
        d.snooze("zoom", 100_000);
        let zoom: &[&str] = &["us.zoom.xos"];
        let first = run(
            &mut d,
            &[
                (0, zoom, false),
                (4_000, zoom, false),
                (20_000, &[], false),
                (70_000, &[], false),
            ],
        );
        assert!(first.is_empty());
        let later = run(&mut d, &[(200_000, zoom, false), (204_000, zoom, false)]);
        assert_eq!(later, [(204_000, "start zoom".into())]);
    }

    #[test]
    fn a_call_app_wins_over_a_browser() {
        let mut d = Detector::new();
        let both: &[&str] = &["com.google.Chrome.helper", "us.zoom.xos"];
        let events = run(&mut d, &[(0, both, false), (3_000, both, false)]);
        assert_eq!(events, [(3_000, "start zoom".into())]);
        assert_eq!(d.current().unwrap().key, "zoom");
    }
}
