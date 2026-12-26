//! Google's LiteRT-LM library (`liblitert-lm.dylib`), opened when it is
//! needed: the app starts without it, and on a Mac that has no use for it
//! it is never opened.
//!
//! Derived from Skyfall's `LitertLib.swift` and `Engine.swift` (MIT, see
//! `mod.rs` and NOTICE): only what scoring a few letters needs.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::null_mut;
use std::rc::Rc;

use super::{Files, Scores};

type Handle = *mut c_void;

/// Declares the functions with their types and looks all of them up at once,
/// so a library that lacks one is refused before anything is called.
macro_rules! library {
    ($($name:ident = $symbol:literal: fn($($arg:ty),*) $(-> $out:ty)?;)*) => {
        struct Library {
            $($name: unsafe extern "C" fn($($arg),*) $(-> $out)?,)*
        }

        impl Library {
            /// # Safety
            /// `handle` is a LiteRT-LM library that is never closed.
            unsafe fn find(handle: Handle) -> Result<Self, String> {
                Ok(Self {
                    $($name: {
                        let at = libc::dlsym(handle, concat!($symbol, "\0").as_ptr().cast());
                        if at.is_null() {
                            return Err(concat!("the library has no ", $symbol).to_string());
                        }
                        std::mem::transmute::<Handle, unsafe extern "C" fn($($arg),*) $(-> $out)?>(at)
                    },)*
                })
            }
        }
    };
}

// The types as in `litert_lm/_ffi.py` of the pinned version. What the
// functions that free something return is not looked at.
library! {
    last_error = "litert_lm_get_last_error_message": fn() -> *const c_char;
    input_create = "litert_lm_input_data_create": fn(c_int, *const c_void, usize, *mut Handle) -> c_int;
    input_delete = "litert_lm_input_data_delete": fn(Handle);
    settings_create = "litert_lm_engine_settings_create": fn(*const c_char, *const c_char, *const c_char, *const c_char, *mut Handle) -> c_int;
    settings_delete = "litert_lm_engine_settings_delete": fn(Handle);
    settings_max_tokens = "litert_lm_engine_settings_set_max_num_tokens": fn(Handle, c_int) -> c_int;
    settings_dispatch = "litert_lm_engine_settings_set_litert_dispatch_lib_dir": fn(Handle, *const c_char) -> c_int;
    settings_cache = "litert_lm_engine_settings_set_cache_dir": fn(Handle, *const c_char) -> c_int;
    engine_create = "litert_lm_engine_create": fn(Handle, *mut Handle) -> c_int;
    engine_delete = "litert_lm_engine_delete": fn(Handle);
    engine_session = "litert_lm_engine_create_session": fn(Handle, Handle, *mut Handle) -> c_int;
    sampler_create = "litert_lm_sampler_params_create": fn(c_int, *mut Handle) -> c_int;
    sampler_delete = "litert_lm_sampler_params_delete": fn(Handle);
    sampler_top_k = "litert_lm_sampler_params_set_top_k": fn(Handle, c_int) -> c_int;
    sampler_temperature = "litert_lm_sampler_params_set_temperature": fn(Handle, f32) -> c_int;
    config_create = "litert_lm_session_config_create": fn(*mut Handle) -> c_int;
    config_delete = "litert_lm_session_config_delete": fn(Handle);
    config_template = "litert_lm_session_config_set_apply_prompt_template": fn(Handle, bool) -> c_int;
    config_sampler = "litert_lm_session_config_set_sampler_params": fn(Handle, Handle) -> c_int;
    config_max_output = "litert_lm_session_config_set_max_output_tokens": fn(Handle, c_int) -> c_int;
    session_delete = "litert_lm_session_delete": fn(Handle);
    session_clone = "litert_lm_session_clone": fn(Handle, *mut Handle) -> c_int;
    session_prefill = "litert_lm_session_run_prefill": fn(Handle, *mut Handle, usize) -> c_int;
    session_score = "litert_lm_session_run_text_scoring": fn(Handle, *const *const c_char, usize, bool, *mut Handle) -> c_int;
    responses_delete = "litert_lm_responses_delete": fn(Handle);
    responses_count = "litert_lm_responses_get_num_candidates": fn(Handle, *mut usize) -> c_int;
    responses_has = "litert_lm_responses_has_score_at": fn(Handle, usize, *mut bool) -> c_int;
    responses_score = "litert_lm_responses_get_score_at": fn(Handle, usize, *mut f32) -> c_int;
}

/// The model file was made for this many tokens. 51 controls are about half.
const MAX_TOKENS: c_int = 4096;
const TEXT: c_int = 0;
const SAMPLER_UNSPECIFIED: c_int = 0;

impl Library {
    fn open(path: &Path) -> Result<Self, String> {
        let name = c_path(path)?;
        // SAFETY: a path that ends in zero. The library is never closed: what
        // it started may still run.
        let handle = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if handle.is_null() {
            // SAFETY: a message of this thread, or null.
            let why = unsafe { text(libc::dlerror()) };
            return Err(format!("the library did not open: {why}"));
        }
        // SAFETY: opened just now and never closed.
        unsafe { Self::find(handle) }
    }

    /// Zero is good. Anything else has a message, until the next call.
    fn check(&self, what: &str, status: c_int) -> Result<(), String> {
        if status == 0 {
            return Ok(());
        }
        // SAFETY: a message of this thread, or null, read before another call.
        let why = unsafe { text((self.last_error)()) };
        Err(format!("{what}: {status} {why}"))
    }

    /// Calls something that makes a thing, and takes it.
    fn made(
        &self,
        what: &str,
        make: impl FnOnce(*mut Handle) -> c_int,
        free: unsafe extern "C" fn(Handle),
    ) -> Result<Made, String> {
        let mut handle: Handle = null_mut();
        self.check(what, make(&mut handle))?;
        if handle.is_null() {
            return Err(format!("{what}: nothing was made"));
        }
        Ok(Made { handle, free })
    }
}

/// Something of the library's, freed once.
struct Made {
    handle: Handle,
    free: unsafe extern "C" fn(Handle),
}

impl Drop for Made {
    fn drop(&mut self) {
        // SAFETY: made by the library, freed by its own function, once.
        unsafe { (self.free)(self.handle) }
    }
}

/// # Safety
/// `at` is null or text that ends in zero.
unsafe fn text(at: *const c_char) -> String {
    if at.is_null() {
        return String::new();
    }
    CStr::from_ptr(at).to_string_lossy().into_owned()
}

fn c_text(text: &str) -> Result<CString, String> {
    CString::new(text).map_err(|_| "a zero in the text".to_string())
}

fn c_path(path: &Path) -> Result<CString, String> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| "a zero in the path".to_string())
}

struct Engine {
    /// Before the library, and after every session, which hold this too.
    engine: Made,
    library: Library,
}

/// The loaded model. It stays on the thread that opened it.
pub struct Model(Rc<Engine>);

/// Something it has read.
pub struct Session {
    session: Made,
    /// After the session.
    engine: Rc<Engine>,
}

impl Model {
    /// Takes seconds, and about half a minute the first time.
    pub fn open(files: &Files) -> Result<Self, String> {
        let library = Library::open(&files.library)?;
        std::fs::create_dir_all(&files.cache).map_err(|e| format!("no folder for it: {e}"))?;
        let model = c_path(&files.model)?;
        let dispatch = c_path(&files.dispatch)?;
        let cache = c_path(&files.cache)?;
        // Text on the Neural Engine. The other two are for pictures and
        // sound, named as Skyfall does, which this file was tried with.
        let [npu, gpu, cpu] = [c"npu", c"gpu", c"cpu"].map(CStr::as_ptr);
        let l = &library;
        // SAFETY: the types are the library's own (above), every handle is
        // one that it just made, and every text outlives its call.
        let engine = unsafe {
            let settings = l.made(
                "settings",
                |out| (l.settings_create)(model.as_ptr(), npu, gpu, cpu, out),
                l.settings_delete,
            )?;
            let of = settings.handle;
            l.check("dispatch", (l.settings_dispatch)(of, dispatch.as_ptr()))?;
            l.check("cache", (l.settings_cache)(of, cache.as_ptr()))?;
            l.check("tokens", (l.settings_max_tokens)(of, MAX_TOKENS))?;
            l.made("engine", |out| (l.engine_create)(of, out), l.engine_delete)?
        };
        Ok(Self(Rc::new(Engine { engine, library })))
    }
}

impl Session {
    fn prefill(&self, text: &str) -> Result<(), String> {
        let l = &self.engine.library;
        // SAFETY: as in `Model::open`. The library copies the text.
        unsafe {
            let input = l.made(
                "input",
                |out| (l.input_create)(TEXT, text.as_ptr().cast(), text.len(), out),
                l.input_delete,
            )?;
            // How many texts, not how long.
            let mut inputs = [input.handle];
            let status = (l.session_prefill)(self.session.handle, inputs.as_mut_ptr(), 1);
            l.check("read", status)
        }
    }
}

impl Scores for Model {
    type Read = Session;

    fn read(&self, text: &str) -> Result<Session, String> {
        let l = &self.0.library;
        // SAFETY: as in `Model::open`.
        let session = unsafe {
            let sampler = l.made(
                "sampler",
                |out| (l.sampler_create)(SAMPLER_UNSPECIFIED, out),
                l.sampler_delete,
            )?;
            l.check("top k", (l.sampler_top_k)(sampler.handle, 1))?;
            l.check("temperature", (l.sampler_temperature)(sampler.handle, 0.0))?;
            let config = l.made("config", |out| (l.config_create)(out), l.config_delete)?;
            let of = config.handle;
            // The marks of a turn are in the text already.
            l.check("template", (l.config_template)(of, false))?;
            l.check("sampler", (l.config_sampler)(of, sampler.handle))?;
            l.check("output", (l.config_max_output)(of, 1))?;
            l.made(
                "session",
                |out| (l.engine_session)(self.0.engine.handle, of, out),
                l.session_delete,
            )?
        };
        let session = Session {
            session,
            engine: self.0.clone(),
        };
        session.prefill(text)?;
        Ok(session)
    }

    fn read_on(&self, from: &Session, text: &str) -> Result<Session, String> {
        let l = &self.0.library;
        let session = l.made(
            "copy",
            // SAFETY: as in `Model::open`.
            |out| unsafe { (l.session_clone)(from.session.handle, out) },
            l.session_delete,
        )?;
        let session = Session {
            session,
            engine: self.0.clone(),
        };
        session.prefill(text)?;
        Ok(session)
    }

    fn score(&self, after: &Session, answers: &[String]) -> Result<Vec<f64>, String> {
        let l = &self.0.library;
        let answers: Vec<CString> = answers
            .iter()
            .map(|a| c_text(a))
            .collect::<Result<_, _>>()?;
        let texts: Vec<*const c_char> = answers.iter().map(|a| a.as_ptr()).collect();
        // SAFETY: as in `Model::open`; `answers` holds the texts until the end.
        unsafe {
            let responses = l.made(
                "score",
                |out| {
                    let after = after.session.handle;
                    (l.session_score)(after, texts.as_ptr(), texts.len(), false, out)
                },
                l.responses_delete,
            )?;
            let of = responses.handle;
            let mut count = 0usize;
            l.check("count", (l.responses_count)(of, &mut count))?;
            let mut scores = Vec::with_capacity(count);
            for i in 0..count {
                let (mut has, mut score) = (false, 0f32);
                l.check("has score", (l.responses_has)(of, i, &mut has))?;
                if !has {
                    return Err(format!("no score for answer {i}"));
                }
                l.check("score", (l.responses_score)(of, i, &mut score))?;
                scores.push(f64::from(score));
            }
            Ok(scores)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(library: &Path, dir: &Path) -> Files {
        Files {
            library: library.into(),
            dispatch: dir.into(),
            model: dir.join("none.litertlm"),
            cache: dir.join("cache"),
        }
    }

    #[test]
    fn a_library_that_is_not_there_is_an_error_and_not_a_crash() {
        let dir = tempfile::tempdir().unwrap();
        let open = |library: &Path| Model::open(&files(library, dir.path())).err().unwrap();
        assert!(open(&dir.path().join("no.dylib")).contains("did not open"));
        // A library, but another one.
        let other = if cfg!(target_os = "macos") {
            "/usr/lib/libSystem.B.dylib"
        } else {
            "libc.so.6"
        };
        let why = open(Path::new(other));
        assert!(why.contains("litert_lm_get_last_error_message"), "{why}");
    }

    /// Against the real library: `CLIPY_LITERT_LIB=/path/to/liblitert-lm.so`
    /// (Google's wheel has one for Linux too). It has all functions, and says
    /// in words that the model file is not there.
    #[test]
    #[ignore = "needs the library"]
    fn the_real_library_has_every_function_and_says_what_is_wrong() {
        let library = std::env::var_os("CLIPY_LITERT_LIB").expect("CLIPY_LITERT_LIB");
        let dir = tempfile::tempdir().unwrap();
        let why = Model::open(&files(Path::new(&library), dir.path())).err();
        println!("{why:?}");
        let why = why.expect("no model file, so no model");
        assert!(!why.contains("did not open") && !why.contains("has no"));
        assert!(why.len() > "engine: 1 ".len(), "no message: {why}");
    }
}
