//! The handle a caller keeps, and the run's side of it.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::{oneshot, watch};

use crate::pointed::Pointed;

/// Raised inside a run when the person stops it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stopped;

/// What the person said while the run was at work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Said {
    /// Another part, for when what is under way is done.
    Next(String),
    /// It matters now: it corrects something, adds to it or answers it.
    Now(String),
}

/// Nobody talks longer than this. An app that never says that the person is
/// done must not leave a run waiting for good.
const TALKS_FOR: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Default)]
struct Talk {
    /// The person is still speaking.
    open: bool,
    /// They started to while the run was at work, so it waits for them.
    holds: bool,
    /// The run takes nothing more.
    closed: bool,
    said: VecDeque<Said>,
    /// What they pointed at with each of these.
    places: VecDeque<Vec<Pointed>>,
    /// The same for the words that come next, and for those already heard.
    coming: Vec<Pointed>,
    heard: Vec<Pointed>,
    last_word: Option<Instant>,
}

impl Talk {
    fn corrected(&self) -> bool {
        self.said.iter().any(|s| matches!(s, Said::Now(_)))
    }
}

type Waiting = Arc<Mutex<HashMap<String, oneshot::Sender<bool>>>>;

/// Controls a run. Dropping it stops the run.
#[derive(Debug)]
pub struct ActHandle {
    stop: watch::Sender<bool>,
    pause: Arc<watch::Sender<bool>>,
    waiting: Waiting,
    talk: Arc<watch::Sender<Talk>>,
    back: Arc<AtomicBool>,
}

impl ActHandle {
    /// Answers a `Confirm` event. False when it is not waiting any more: it
    /// expired, was answered already, or never existed.
    pub fn answer(&self, confirm_id: &str, allow: bool) -> bool {
        let sender = lock(&self.waiting).remove(confirm_id);
        sender.is_some_and(|s| s.send(allow).is_ok())
    }

    /// Stops the run at once, also while the model is thinking or a question
    /// is open. Nothing more is sent to the computer.
    pub fn stop(&self) {
        self.stop.send_replace(true);
    }

    /// Holds the run before its next action.
    pub fn pause(&self) {
        self.pause.send_replace(true);
    }

    /// Goes on after a pause. In Guide mode it also means "I did it": the run
    /// looks at the window again without waiting for it to change.
    pub fn resume(&self) {
        self.pause.send_replace(false);
    }

    /// Guide, while it waits for the person: shows the step before again.
    pub fn back(&self) {
        self.back.store(true, Ordering::SeqCst);
        self.resume();
    }

    /// Another part of the task, to do after the ones before it. False: the
    /// run is over and nobody will do it. For words the person said or typed,
    /// and nothing else.
    pub fn goes_on(&self, task: &str) -> bool {
        self.say(Said::Next(task.trim().to_string()))
    }

    /// Words that matter for what is under way: "no, in Brave", "make it
    /// red", the answer to its question. The run stops where it is, takes them
    /// in and goes on. False as in `goes_on`.
    pub fn instead(&self, words: &str) -> bool {
        self.say(Said::Now(words.trim().to_string()))
    }

    /// What the person pointed at with the words that come next. False as in
    /// `goes_on`.
    pub fn points_at(&self, places: Vec<Pointed>) -> bool {
        self.talk(|talk| talk.coming.extend(places))
    }

    /// The person began to speak again. The run does nothing until `said_all`.
    /// False as in `goes_on`.
    pub fn listens(&self) -> bool {
        self.talk(|talk| {
            talk.open = true;
            talk.holds = true;
        })
    }

    /// The person is done speaking. See `ActConfig::talking`.
    pub fn said_all(&self) {
        self.talk(|talk| {
            talk.open = false;
            talk.holds = false;
        });
    }

    /// When the last word was said, for a run that began before it: in place
    /// of `ActConfig::said_at`.
    pub fn last_word_at(&self, at: Instant) {
        self.talk(|talk| talk.last_word = Some(at));
    }

    fn say(&self, said: Said) -> bool {
        self.talk(|talk| {
            talk.said.push_back(said);
            let places = std::mem::take(&mut talk.coming);
            talk.places.push_back(places);
        })
    }

    fn talk(&self, change: impl FnOnce(&mut Talk)) -> bool {
        let takes = |talk: &mut Talk| {
            if !talk.closed {
                change(talk);
            }
            !talk.closed
        };
        !self.is_stopped() && self.talk.send_if_modified(takes)
    }

    pub fn is_stopped(&self) -> bool {
        *self.stop.borrow()
    }
}

impl Drop for ActHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// The run's side of [`ActHandle`].
#[derive(Clone)]
pub(crate) struct Control {
    stop: watch::Receiver<bool>,
    pause: watch::Receiver<bool>,
    /// Weak-ish: the handle owns the lifetime, this only flips the switch.
    pause_tx: Arc<watch::Sender<bool>>,
    waiting: Waiting,
    talk: watch::Receiver<Talk>,
    talk_tx: Arc<watch::Sender<Talk>>,
    back: Arc<AtomicBool>,
}

/// `talking`: see `ActConfig::talking`.
pub(crate) fn pair(talking: bool) -> (ActHandle, Control) {
    let (stop, stop_rx) = watch::channel(false);
    let (pause, pause_rx) = watch::channel(false);
    let pause = Arc::new(pause);
    let waiting = Waiting::default();
    let (talk, talk_rx) = watch::channel(Talk {
        open: talking,
        ..Talk::default()
    });
    let talk = Arc::new(talk);
    let back = Arc::<AtomicBool>::default();
    (
        ActHandle {
            stop,
            pause: Arc::clone(&pause),
            waiting: Arc::clone(&waiting),
            talk: Arc::clone(&talk),
            back: Arc::clone(&back),
        },
        Control {
            stop: stop_rx,
            pause: pause_rx,
            pause_tx: pause,
            waiting,
            talk: talk_rx,
            talk_tx: talk,
            back,
        },
    )
}

impl Control {
    pub fn check(&self) -> Result<(), Stopped> {
        if *self.stop.borrow() {
            Err(Stopped)
        } else {
            Ok(())
        }
    }

    /// Resolves once the run is stopped, or its handle is gone.
    pub async fn stopped(&self) {
        let mut rx = self.stop.clone();
        // An error means the handle is gone, which also stops the run.
        let _ = rx.wait_for(|s| *s).await;
    }

    /// `work`, or `Stopped` the moment the person stops the run. `work` is
    /// dropped then, so child processes and requests it owns end with it.
    pub async fn or_stop<T>(&self, work: impl Future<Output = T>) -> Result<T, Stopped> {
        self.check()?;
        tokio::select! {
            biased;
            () = self.stopped() => Err(Stopped),
            out = work => Ok(out),
        }
    }

    #[cfg(feature = "fake")]
    pub async fn sleep(&self, d: std::time::Duration) -> Result<(), Stopped> {
        self.or_stop(tokio::time::sleep(d)).await
    }

    pub fn is_paused(&self) -> bool {
        *self.pause.borrow()
    }

    pub fn pause(&self) {
        self.pause_tx.send_replace(true);
    }

    pub async fn unpaused(&self) -> Result<(), Stopped> {
        let mut rx = self.pause.clone();
        self.or_stop(async move {
            let _ = rx.wait_for(|p| !*p).await;
        })
        .await
    }

    /// Resolves when `resume` is called from now on, paused or not.
    pub async fn nudged(&self) {
        let mut rx = self.pause.clone();
        rx.borrow_and_update();
        loop {
            if rx.changed().await.is_err() {
                return std::future::pending().await;
            }
            if !*rx.borrow_and_update() {
                return;
            }
        }
    }

    /// Did they ask for the step before, since the last time this was asked?
    pub fn goes_back(&self) -> bool {
        self.back.swap(false, Ordering::SeqCst)
    }

    /// Is the person still speaking?
    pub fn is_talking(&self) -> bool {
        self.talk.borrow().open
    }

    /// When their last word was, if the run began before it.
    pub fn last_word(&self) -> Option<Instant> {
        self.talk.borrow().last_word
    }

    /// Does the run wait for what they are about to say?
    pub fn is_held(&self) -> bool {
        self.talk.borrow().holds
    }

    /// Did they say something that matters now?
    pub fn is_corrected(&self) -> bool {
        self.talk.borrow().corrected()
    }

    /// Resolves once they did.
    pub async fn corrected(&self) {
        self.talk_is(Talk::corrected).await;
    }

    /// Until they are done speaking.
    pub async fn said_all(&self) -> Result<(), Stopped> {
        let done = self.talk_is(|talk| !talk.open);
        match tokio::time::timeout(TALKS_FOR, self.or_stop(done)).await {
            Ok(done) => done,
            Err(_) => Err(Stopped),
        }
    }

    /// What they said since, up to the last thing that matters now, or else
    /// only the next part. Empty: nothing.
    pub fn heard(&self) -> Vec<Said> {
        let mut said = Vec::new();
        self.talk_tx.send_if_modified(|talk| {
            let now = talk.said.iter().rposition(|s| matches!(s, Said::Now(_)));
            let n = now.map_or(1, |now| now + 1).min(talk.said.len());
            said = talk.said.drain(..n).collect();
            talk.heard.extend(talk.places.drain(..n).flatten());
            false
        });
        said
    }

    /// What they pointed at with the words that `heard` or `next` gave last.
    pub fn pointed(&self) -> Vec<Pointed> {
        let mut pointed = Vec::new();
        self.talk_tx.send_if_modified(|talk| {
            pointed = std::mem::take(&mut talk.heard);
            false
        });
        pointed
    }

    /// The same after a part that is done, and it waits for what they are
    /// about to say. Empty: that was all, and the run takes nothing more.
    pub async fn next(&self) -> Result<Vec<Said>, Stopped> {
        loop {
            let ready = self.talk_is(|talk| !talk.said.is_empty() || !talk.open);
            match tokio::time::timeout(TALKS_FOR, self.or_stop(ready)).await {
                Ok(ready) => ready?,
                Err(_) => return Err(Stopped),
            }
            let said = self.heard();
            // Closed in the same moment that it is found empty, so that no
            // word is taken and then not done.
            if !said.is_empty() || self.close(true) {
                return Ok(said);
            }
        }
    }

    /// Takes nothing more. `if_quiet`: only when nothing is left to hear.
    pub fn close(&self, if_quiet: bool) -> bool {
        let mut closed = false;
        self.talk_tx.send_if_modified(|talk| {
            closed = !if_quiet || (talk.said.is_empty() && !talk.open);
            talk.closed |= closed;
            false
        });
        closed
    }

    async fn talk_is(&self, wanted: impl FnMut(&Talk) -> bool) {
        let mut rx = self.talk.clone();
        // The run has a sender of its own, so this never fails.
        let _ = rx.wait_for(wanted).await;
    }

    /// Opens a question. The receiver fails when nobody can answer any more.
    pub fn question(&self, id: &str) -> oneshot::Receiver<bool> {
        let (tx, rx) = oneshot::channel();
        lock(&self.waiting).insert(id.to_string(), tx);
        rx
    }

    /// Closes a question, so a late answer changes nothing.
    pub fn close_question(&self, id: &str) {
        lock(&self.waiting).remove(id);
    }
}
