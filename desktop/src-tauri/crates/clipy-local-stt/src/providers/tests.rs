//! Each provider against a local fake server: request shape, answer parsing,
//! and errors that never carry a key or a body.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use super::http::{client, request_json_capped, retry_after};
use super::*;
use crate::error::SttError;
use crate::test_server::{Reply, TestServer};

const KEY: &str = "sk-test-SECRET";

/// Loud "speech" with silent stretches at the given seconds.
fn audio(total_sec: f64, quiet: &[(f64, f64)]) -> Vec<f32> {
    let n = (total_sec * SAMPLE_RATE as f64) as usize;
    (0..n)
        .map(|i| {
            let t = i as f64 / SAMPLE_RATE as f64;
            if quiet.iter().any(|(a, b)| t >= *a && t < *b) {
                0.0
            } else if i % 2 == 0 {
                0.4
            } else {
                -0.4
            }
        })
        .collect()
}

fn assert_no_secret(e: &SttError) {
    let s = e.to_string();
    assert!(!s.contains(KEY) && !s.contains("BODY"), "{s}");
}

#[test]
fn openai_compatible_sends_verbose_json_form_with_bearer_key() {
    let server = TestServer::start(|_| {
        Reply::json(
            200,
            json!({ "text": "hello there", "language": "english", "segments": [{ "id": 0, "start": 0.2, "end": 1.4, "text": " hello there" }] }),
        )
    });
    let pcm = audio(3.0, &[]);
    let cancel = CancelToken::new();
    let config = ProviderConfig::OpenAiCompatible {
        base_url: format!("{}/v1/", server.base()),
        api_key: KEY.into(),
        model: "whisper-1".into(),
    };
    let t = transcribe_with_provider(&pcm, &config, &cancel).unwrap();
    assert_eq!(t.engine, "openai-compatible:whisper-1");
    // Whisper's own name ("english"), normalized to its ISO 639-1 code so
    // cleanup's is_english() (which only knows "en"/"eng") recognizes it.
    assert_eq!(t.language.as_deref(), Some("en"));
    assert_eq!(
        t.segments,
        vec![Segment {
            start_ms: 200,
            end_ms: 1400,
            text: "hello there".into()
        }]
    );
    let reqs = server.requests();
    assert_eq!(reqs.len(), 1);
    let r = &reqs[0];
    assert_eq!(
        (r.method.as_str(), r.url.as_str()),
        ("POST", "/v1/audio/transcriptions")
    );
    assert_eq!(
        r.header("authorization"),
        Some(format!("Bearer {KEY}").as_str())
    );
    assert!(r
        .header("content-type")
        .unwrap()
        .starts_with("multipart/form-data"));
    let body = r.body_text();
    for needle in [
        "name=\"model\"",
        "whisper-1",
        "verbose_json",
        "timestamp_granularities[]",
        "filename=\"audio.wav\"",
        "RIFF",
    ] {
        assert!(body.contains(needle), "missing {needle}");
    }
}

#[test]
fn openai_compatible_splits_large_audio_and_merges_offsets() {
    let server = TestServer::start(|_| {
        Reply::json(
            200,
            json!({ "segments": [{ "start": 0.5, "end": 1.5, "text": "piece" }] }),
        )
    });
    let pcm = audio(25.0, &[(9.0, 10.5), (19.0, 20.5)]);
    let cancel = CancelToken::new();
    let input = AudioInput::new(&pcm, &cancel);
    let max = 44 + 32_000 * 12;
    let t = openai::transcribe(&input, &server.base(), "", "m", Some(max)).unwrap();
    let starts: Vec<u64> = t.segments.iter().map(|s| s.start_ms).collect();
    assert_eq!(starts, vec![500, 10_250, 20_250]);
    let reqs = server.requests();
    assert_eq!(reqs.len(), 3);
    assert!(
        reqs.iter().all(|r| r.header("authorization").is_none()),
        "no key, no header"
    );
    assert!(reqs.iter().all(|r| r.body.len() < max as usize + 2048));
}

#[test]
fn quiet_speech_is_sent_to_the_provider() {
    // The recording above at about -48 dBFS: every sample is under -30 dB.
    let mut pcm = audio(25.0, &[(9.0, 10.5), (19.0, 20.5)]);
    pcm.iter_mut().for_each(|s| *s *= 0.01);
    let cancel = CancelToken::new();
    let mut sent = 0;
    run_in_pieces(&AudioInput::new(&pcm, &cancel), 12.0, 12.0, |_, _| {
        sent += 1;
        Ok(PieceOutput {
            segments: Vec::new(),
            language: None,
        })
    })
    .unwrap();
    assert_eq!(sent, 3);
}

/// A 25 s recording with pauses near 10 s and 20 s, sent as three pieces of
/// at most 12 s. `status_for` gets the request number (from 1) and returns
/// the HTTP status to answer it with.
fn three_pieces(
    status_for: impl Fn(usize) -> u16 + Send + Sync + 'static,
    cancel: &CancelToken,
) -> (crate::error::Result<Transcript>, usize) {
    let sent = AtomicUsize::new(0);
    let server = TestServer::start(move |_| {
        let status = status_for(sent.fetch_add(1, Ordering::SeqCst) + 1);
        if status != 200 {
            return Reply::bytes(status, b"BODY".to_vec());
        }
        Reply::json(
            200,
            json!({ "segments": [{ "start": 0.5, "end": 1.5, "text": "piece" }] }),
        )
    });
    let pcm = audio(25.0, &[(9.0, 10.5), (19.0, 20.5)]);
    let input = AudioInput::new(&pcm, cancel);
    let max = 44 + 32_000 * 12;
    let result = openai::transcribe(&input, &server.base(), KEY, "m", Some(max));
    (result, server.requests().len())
}

/// The three pieces of `three_pieces`, each answered with the language
/// Whisper names in `languages` (`None` leaves the field out).
fn language_of_three_pieces(languages: [Option<&'static str>; 3]) -> Option<String> {
    let sent = AtomicUsize::new(0);
    let server = TestServer::start(move |_| {
        let mut answer = json!({ "segments": [{ "start": 0.5, "end": 1.5, "text": "piece" }] });
        if let Some(language) = languages[sent.fetch_add(1, Ordering::SeqCst)] {
            answer["language"] = json!(language);
        }
        Reply::json(200, answer)
    });
    let pcm = audio(25.0, &[(9.0, 10.5), (19.0, 20.5)]);
    let cancel = CancelToken::new();
    let input = AudioInput::new(&pcm, &cancel);
    let max = 44 + 32_000 * 12;
    let t = openai::transcribe(&input, &server.base(), KEY, "m", Some(max)).unwrap();
    assert_eq!(server.requests().len(), 3);
    t.language
}

#[test]
fn the_language_is_the_one_most_pieces_were_heard_in() {
    // Whisper mishears a short first piece; the other two are English.
    assert_eq!(
        language_of_three_pieces([Some("welsh"), Some("english"), Some("english")]).as_deref(),
        Some("en")
    );
    // A tie goes to the language heard first, and a piece with no language
    // does not count.
    assert_eq!(
        language_of_three_pieces([None, Some("english"), Some("welsh")]).as_deref(),
        Some("en")
    );
    assert_eq!(language_of_three_pieces([None, None, None]), None);
}

#[test]
fn a_failed_piece_becomes_a_gap_and_the_rest_are_kept() {
    let (result, requests) = three_pieces(|n| if n == 2 { 500 } else { 200 }, &CancelToken::new());
    let t = result.unwrap();
    assert_eq!(requests, 3);
    let starts: Vec<u64> = t.segments.iter().map(|s| s.start_ms).collect();
    assert_eq!(starts, vec![500, 20_250]);
    assert_eq!(
        t.gaps,
        vec![Gap {
            start_ms: 9_750,
            end_ms: 19_750,
            reason: "openai-compatible transcription failed (HTTP 500)".into()
        }]
    );
    assert!(!t.gaps[0].reason.contains(KEY) && !t.gaps[0].reason.contains("BODY"));
}

#[test]
fn a_wrong_setting_on_a_piece_ends_the_run() {
    for status in [401, 403, 404, 413] {
        let (result, requests) = three_pieces(
            move |n| if n == 2 { status } else { 200 },
            &CancelToken::new(),
        );
        match result.unwrap_err() {
            SttError::Provider(e) => assert_eq!(e.status, Some(status)),
            other => panic!("{other}"),
        }
        assert_eq!(requests, 2, "HTTP {status} stops before the third piece");
    }
}

#[test]
fn a_400_ends_the_run_only_before_any_piece_has_worked() {
    let (result, requests) = three_pieces(|_| 400, &CancelToken::new());
    let e = result.unwrap_err();
    assert_eq!(
        e.to_string(),
        "openai-compatible transcription failed (HTTP 400)"
    );
    assert_eq!(requests, 1);

    let (result, requests) = three_pieces(|n| if n == 2 { 400 } else { 200 }, &CancelToken::new());
    let t = result.unwrap();
    assert_eq!(requests, 3);
    assert_eq!(t.segments.len(), 2);
    assert_eq!((t.gaps[0].start_ms, t.gaps[0].end_ms), (9_750, 19_750));
}

#[test]
fn every_piece_failing_rejects_with_the_first_error() {
    // 502, not 503: a 503 is sent again once (see request_json_retrying).
    let (result, requests) = three_pieces(|n| if n == 1 { 502 } else { 500 }, &CancelToken::new());
    let e = result.unwrap_err();
    assert_eq!(
        e.to_string(),
        "openai-compatible transcription failed (HTTP 502)"
    );
    assert_no_secret(&e);
    assert_eq!(requests, 3);
}

fn openai_with(server: &TestServer, secs: f64) -> Result<Transcript, SttError> {
    transcribe_with_provider(
        &audio(secs, &[]),
        &ProviderConfig::OpenAiCompatible {
            base_url: server.base(),
            api_key: KEY.into(),
            model: "whisper-1".into(),
        },
        &CancelToken::new(),
    )
}

#[test]
fn a_rate_limited_request_is_sent_once_more_after_retry_after() {
    let n = Arc::new(AtomicUsize::new(0));
    let c = n.clone();
    let server = TestServer::start(move |_| {
        if c.fetch_add(1, Ordering::SeqCst) == 0 {
            Reply::json(429, json!({ "error": "BODY" })).with_header("retry-after", "0")
        } else {
            Reply::json(200, json!({ "text": "after the wait" }))
        }
    });
    let t = openai_with(&server, 2.0).unwrap();
    assert_eq!(t.segments[0].text, "after the wait");
    let reqs = server.requests();
    assert_eq!(reqs.len(), 2);
    // The second request carries the whole upload again, not an emptied stream.
    assert_eq!(reqs[0].body.len(), reqs[1].body.len());
    assert!(reqs[1].body.len() > 2 * 16_000);
}

#[test]
fn a_streamed_upload_is_sent_again_after_a_503() {
    let n = Arc::new(AtomicUsize::new(0));
    let c = n.clone();
    let server = TestServer::start(move |_| {
        if c.fetch_add(1, Ordering::SeqCst) == 0 {
            Reply::json(503, json!({})).with_header("retry-after", "0")
        } else {
            Reply::json(
                200,
                json!({ "results": { "utterances": [{ "start": 0.1, "end": 0.9, "transcript": "Back." }] } }),
            )
        }
    });
    let t = transcribe_with_provider(
        &audio(1.0, &[]),
        &ProviderConfig::Deepgram {
            api_key: KEY.into(),
            model: None,
            base_url: Some(server.base()),
        },
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(t.segments[0].text, "Back.");
    let reqs = server.requests();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0].body, reqs[1].body);
}

#[test]
fn retry_after_reads_seconds_and_http_dates_capped_at_30_s() {
    use std::time::UNIX_EPOCH;
    // Sun, 06 Nov 1994 08:49:37 GMT
    let now = UNIX_EPOCH + Duration::from_secs(784_111_777);
    let secs = |h: Option<&str>| retry_after(h, now).as_secs_f64();
    assert_eq!(secs(Some("2")), 2.0);
    assert_eq!(secs(Some(" 0 ")), 0.0);
    assert_eq!(secs(Some("120")), 30.0);
    assert_eq!(secs(Some("99999999999999999999999")), 30.0);
    assert_eq!(secs(Some("Sun, 06 Nov 1994 08:49:47 GMT")), 10.0);
    assert_eq!(secs(Some("Mon, 07 Nov 1994 08:49:37 GMT")), 30.0);
    assert_eq!(secs(Some("Sun, 06 Nov 1994 08:49:00 GMT")), 0.0);
    assert_eq!(secs(Some("Tue, 29 Feb 2028 00:00:00 GMT")), 30.0);
    assert_eq!(secs(Some("Fri, 31 Dec 9999 23:59:59 GMT")), 30.0);
    // Anything else waits 1 s.
    for h in [
        None,
        Some(""),
        Some("-1"),
        Some("1.5"),
        Some("soon"),
        Some("Sun, 06 Nov 1994 08:49:47"),
        Some("foo, 06 Nov 1994 08:49:47 GMT"),
        Some("Sat, 29 Feb 2025 00:00:00 GMT"),
        Some("Sun, 31 Apr 2026 00:00:00 GMT"),
        Some("Sun, 06 Nov 99999 08:49:47 GMT"),
        Some("Sun, 06 Nov 300000000000 08:49:47 GMT"),
        Some("Sun, 06 Nov 999999999999 08:49:47 GMT"),
    ] {
        assert_eq!(secs(h), 1.0, "{h:?}");
    }
}

#[test]
fn a_second_rate_limit_is_the_error_and_other_statuses_are_not_retried() {
    let server = TestServer::start(|_| Reply::json(429, json!({})).with_header("retry-after", "0"));
    let e = openai_with(&server, 2.0).unwrap_err();
    assert_eq!(
        e.to_string(),
        "openai-compatible transcription failed (HTTP 429): rate limited, try again later"
    );
    assert_eq!(server.requests().len(), 2);

    let server = TestServer::start(|_| Reply::json(500, json!({})).with_header("retry-after", "0"));
    openai_with(&server, 2.0).unwrap_err();
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn a_cancel_during_a_failing_piece_is_a_cancel_not_a_gap() {
    let cancel = CancelToken::new();
    let c = cancel.clone();
    // The last piece, so no later piece is there to notice the cancel.
    let (result, requests) = three_pieces(
        move |n| {
            if n == 3 {
                c.cancel();
                500
            } else {
                200
            }
        },
        &cancel,
    );
    assert!(matches!(result, Err(SttError::Cancelled)));
    assert_eq!(requests, 3);
}

#[test]
fn plain_text_answer_becomes_one_segment() {
    let server = TestServer::start(|_| Reply::json(200, json!({ "text": " just text " })));
    let pcm = audio(4.0, &[]);
    let t = transcribe_with_provider(
        &pcm,
        &ProviderConfig::OpenAiCompatible {
            base_url: server.base(),
            api_key: KEY.into(),
            model: "gpt-4o-transcribe".into(),
        },
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(
        t.segments,
        vec![Segment {
            start_ms: 0,
            end_ms: 4000,
            text: "just text".into()
        }]
    );
}

/// An HTTP 200 that carries no transcript at all: a gateway's error object, or
/// nothing. It must fail, not pass as a recording with no speech.
fn no_transcript_answers() -> Vec<serde_json::Value> {
    vec![
        json!({}),
        json!({ "error": { "message": "BODY upstream unavailable" } }),
        json!({ "language": "english", "segments": null }),
    ]
}

#[test]
fn openai_compatible_rejects_a_200_with_no_text_or_segments() {
    for answer in no_transcript_answers() {
        let server = TestServer::start(move |_| Reply::json(200, answer.clone()));
        let pcm = audio(4.0, &[]);
        let e = transcribe_with_provider(
            &pcm,
            &ProviderConfig::OpenAiCompatible {
                base_url: server.base(),
                api_key: KEY.into(),
                model: "whisper-1".into(),
            },
            &CancelToken::new(),
        )
        .unwrap_err();
        assert_eq!(
            e.to_string(),
            "openai-compatible transcription failed (HTTP 200): unexpected answer shape"
        );
        assert_no_secret(&e);
    }
}

#[test]
fn elevenlabs_rejects_a_200_with_no_text_or_words() {
    for answer in no_transcript_answers() {
        let server = TestServer::start(move |_| Reply::json(200, answer.clone()));
        let pcm = audio(4.0, &[]);
        let e = transcribe_with_provider(
            &pcm,
            &ProviderConfig::ElevenLabs {
                api_key: KEY.into(),
                model: None,
                base_url: Some(server.base()),
            },
            &CancelToken::new(),
        )
        .unwrap_err();
        assert_eq!(
            e.to_string(),
            "elevenlabs transcription failed (HTTP 200): unexpected answer shape"
        );
        assert_no_secret(&e);
    }
}

#[test]
fn an_empty_transcript_is_still_an_answer() {
    // Silence really is answered with empty text: that is not an error.
    let server = TestServer::start(|_| Reply::json(200, json!({ "text": "" })));
    let pcm = audio(4.0, &[]);
    let t = transcribe_with_provider(
        &pcm,
        &ProviderConfig::OpenAiCompatible {
            base_url: server.base(),
            api_key: KEY.into(),
            model: "whisper-1".into(),
        },
        &CancelToken::new(),
    )
    .unwrap();
    assert!(t.segments.is_empty());
}

#[test]
fn http_errors_name_provider_and_status_only() {
    let server = TestServer::start(|r| {
        if r.url.contains("listen") {
            Reply::bytes(401, b"BODY with transcript".to_vec())
        } else {
            Reply::bytes(500, b"BODY".to_vec())
        }
    });
    let pcm = audio(1.0, &[]);
    let cancel = CancelToken::new();
    let e = transcribe_with_provider(
        &pcm,
        &ProviderConfig::Deepgram {
            api_key: KEY.into(),
            model: None,
            base_url: Some(server.base()),
        },
        &cancel,
    )
    .unwrap_err();
    assert_eq!(
        e.to_string(),
        "deepgram transcription failed (HTTP 401): check the API key"
    );
    assert_no_secret(&e);
    match ProviderConfig::groq(KEY) {
        ProviderConfig::OpenAiCompatible {
            base_url, model, ..
        } => {
            assert_eq!(base_url, "https://api.groq.com/openai/v1");
            assert_eq!(model, "whisper-large-v3-turbo");
        }
        _ => unreachable!(),
    }
    let e = transcribe_with_provider(
        &pcm,
        &ProviderConfig::Gemini {
            api_key: KEY.into(),
            model: None,
            base_url: Some(server.base()),
        },
        &cancel,
    )
    .unwrap_err();
    assert_eq!(e.to_string(), "gemini transcription failed (HTTP 500)");
    assert!(!format!("{:?}", ProviderConfig::groq(KEY)).contains(KEY));
}

#[test]
fn redirects_are_refused_and_big_answers_cut_off() {
    let server = TestServer::start(|r| {
        if r.url == "/redirect" {
            Reply::bytes(302, Vec::new()).with_header("Location", "http://127.0.0.1:1/steal")
        } else {
            Reply::chunked(200, vec![b' '; 300_000])
        }
    });
    let cancel = CancelToken::new();
    let http = client().unwrap();
    let e = request_json_capped(
        "x",
        http.get(server.url("/redirect")).header("xi-api-key", KEY),
        &cancel,
        1000,
    )
    .unwrap_err();
    assert_eq!(e.to_string(), "x transcription failed (HTTP 302)");
    assert_eq!(server.requests().len(), 1);
    let e = request_json_capped("x", http.get(server.url("/big")), &cancel, 100_000).unwrap_err();
    assert!(e.to_string().contains("larger than"), "{e}");
    let e = request_json_capped("x", http.get("http://127.0.0.1:1/"), &cancel, 100).unwrap_err();
    assert_eq!(
        e.to_string(),
        "x transcription failed: the provider could not be reached"
    );
}

#[test]
fn deepgram_posts_wav_and_reads_utterances_or_words() {
    let use_words = Arc::new(AtomicUsize::new(0));
    let flag = use_words.clone();
    let server = TestServer::start(move |_| {
        if flag.load(Ordering::SeqCst) == 0 {
            Reply::json(
                200,
                json!({ "results": {
                    "utterances": [{ "start": 0.1, "end": 0.9, "transcript": "first one" }, { "start": 1.0, "end": 1.8, "transcript": "second" }],
                    "channels": [{ "detected_language": "en", "alternatives": [{ "transcript": "x" }] }]
                }}),
            )
        } else {
            Reply::json(
                200,
                json!({ "results": { "channels": [{ "alternatives": [{ "words": [
                    { "start": 0.0, "end": 0.4, "word": "hello", "punctuated_word": "Hello" },
                    { "start": 2.0, "end": 2.4, "word": "again" }
                ]}]}]}}),
            )
        }
    });
    // Long enough for every word below: segments are clamped to the audio.
    let pcm = audio(3.0, &[]);
    let config = ProviderConfig::Deepgram {
        api_key: KEY.into(),
        model: None,
        base_url: Some(server.base()),
    };
    let t = transcribe_with_provider(&pcm, &config, &CancelToken::new()).unwrap();
    assert_eq!(t.engine, "deepgram:nova-3");
    assert_eq!(t.language.as_deref(), Some("en"));
    assert_eq!(t.segments.len(), 2);
    let r = &server.requests()[0];
    assert!(r.url.starts_with("/v1/listen?model=nova-3&smart_format=true&punctuate=true&utterances=true&detect_language=true"), "{}", r.url);
    assert_eq!(
        r.header("authorization"),
        Some(format!("Token {KEY}").as_str())
    );
    assert_eq!(r.header("content-type"), Some("audio/wav"));
    assert_eq!(r.body.len(), 44 + 3 * 32_000);
    assert_eq!(&r.body[..4], b"RIFF");

    use_words.store(1, Ordering::SeqCst);
    let t = transcribe_with_provider(&pcm, &config, &CancelToken::new()).unwrap();
    let texts: Vec<&str> = t.segments.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(texts, vec!["Hello", "again"]);
}

#[test]
fn whole_file_providers_keep_segments_inside_the_recording() {
    // A 4 s recording; each provider answers with times before 0 and past the end.
    let server = TestServer::start(|r| {
        if r.url.starts_with("/v1/listen") {
            Reply::json(
                200,
                json!({ "results": {
                    "utterances": [
                        { "start": -0.2, "end": 1.0, "transcript": "early" },
                        { "start": 1.0, "end": 99.0, "transcript": "long tail" },
                        { "start": 30.0, "end": 30.0, "transcript": "Thank you." }
                    ],
                    "channels": [{ "alternatives": [{ "transcript": "x" }] }]
                }}),
            )
        } else {
            Reply::json(
                200,
                json!({ "language_code": "en", "words": [
                    { "type": "word", "text": "hi", "start": 0.1, "end": 0.5 },
                    { "type": "word", "text": "there.", "start": 0.6, "end": 50.0 }
                ]}),
            )
        }
    });
    let pcm = audio(4.0, &[]);
    let configs = [
        ProviderConfig::Deepgram {
            api_key: KEY.into(),
            model: None,
            base_url: Some(server.base()),
        },
        ProviderConfig::ElevenLabs {
            api_key: KEY.into(),
            model: None,
            base_url: Some(server.base()),
        },
    ];
    for config in &configs {
        let t = transcribe_with_provider(&pcm, config, &CancelToken::new()).unwrap();
        assert!(!t.segments.is_empty(), "{}", t.engine);
        for s in &t.segments {
            assert!(
                s.end_ms <= 4000 && s.start_ms <= s.end_ms,
                "{}: {:?}",
                t.engine,
                s
            );
        }
        assert!(
            t.segments.iter().all(|s| s.text != "Thank you."),
            "{}",
            t.engine
        );
    }
}

#[test]
fn assemblyai_uploads_submits_and_polls() {
    let polls = Arc::new(AtomicUsize::new(0));
    let p = polls.clone();
    let server = TestServer::start(move |r| match (r.method.as_str(), r.url.as_str()) {
        ("POST", "/v2/upload") => {
            Reply::json(200, json!({ "upload_url": "https://cdn.example/u1" }))
        }
        ("POST", "/v2/transcript") => {
            Reply::json(200, json!({ "id": "job 1", "status": "queued" }))
        }
        ("GET", "/v2/transcript/job%201") => {
            if p.fetch_add(1, Ordering::SeqCst) == 0 {
                Reply::json(200, json!({ "id": "job 1", "status": "processing" }))
            } else {
                Reply::json(
                    200,
                    json!({ "id": "job 1", "status": "completed", "language_code": "de",
                    "utterances": [{ "text": "Guten Tag", "start": 100, "end": 900 }], "words": null }),
                )
            }
        }
        _ => Reply::bytes(404, Vec::new()),
    });
    let pcm = audio(1.0, &[]);
    let cancel = CancelToken::new();
    let input = AudioInput::new(&pcm, &cancel);
    let limits = assemblyai::Limits {
        poll_interval: Duration::from_millis(10),
        timeout: Duration::from_secs(10),
    };
    let t = assemblyai::transcribe(
        &input,
        KEY,
        Some("universal"),
        Some(&server.base()),
        &limits,
    )
    .unwrap();
    assert_eq!(
        t.segments,
        vec![Segment {
            start_ms: 100,
            end_ms: 900,
            text: "Guten Tag".into()
        }]
    );
    assert_eq!(t.language.as_deref(), Some("de"));
    assert_eq!(t.engine, "assemblyai:universal");
    let reqs = server.requests();
    assert_eq!(reqs.len(), 4);
    assert!(reqs.iter().all(|r| r.header("authorization") == Some(KEY)));
    assert_eq!(
        reqs[0].header("content-type"),
        Some("application/octet-stream")
    );
    let submit: serde_json::Value = serde_json::from_slice(&reqs[1].body).unwrap();
    assert_eq!(
        submit,
        json!({ "audio_url": "https://cdn.example/u1", "language_detection": true, "speech_models": ["universal"] })
    );
}

#[test]
fn assemblyai_reports_a_failed_job() {
    let server = TestServer::start(|r| match r.url.as_str() {
        "/v2/upload" => Reply::json(200, json!({ "upload_url": "u" })),
        _ => Reply::json(
            200,
            json!({ "id": "j", "status": "error", "error": "BODY detail" }),
        ),
    });
    let pcm = audio(1.0, &[]);
    let cancel = CancelToken::new();
    let input = AudioInput::new(&pcm, &cancel);
    let e = assemblyai::transcribe(
        &input,
        KEY,
        None,
        Some(&server.base()),
        &assemblyai::Limits::default(),
    )
    .unwrap_err();
    assert_eq!(
        e.to_string(),
        "assemblyai transcription failed: the provider reported an error for this audio"
    );
    assert_no_secret(&e);
}

/// A server whose status polls answer `replies` in turn (a number is that HTTP
/// status, "completed" the finished job), counting the polls.
fn assemblyai_poll_server(replies: Vec<serde_json::Value>) -> (TestServer, Arc<AtomicUsize>) {
    let polls = Arc::new(AtomicUsize::new(0));
    let p = polls.clone();
    let server = TestServer::start(move |r| match (r.method.as_str(), r.url.as_str()) {
        ("POST", "/v2/upload") => Reply::json(200, json!({ "upload_url": "u" })),
        ("POST", "/v2/transcript") => Reply::json(200, json!({ "id": "j", "status": "queued" })),
        _ => {
            let n = p.fetch_add(1, Ordering::SeqCst);
            let reply = replies.get(n).or(replies.last()).cloned().unwrap();
            match reply {
                serde_json::Value::Number(status) => {
                    Reply::json(status.as_u64().unwrap() as u16, json!({ "error": "BODY" }))
                }
                serde_json::Value::String(s) if s == "completed" => Reply::json(
                    200,
                    json!({ "id": "j", "status": "completed",
                    "utterances": [{ "text": "Recovered.", "start": 0, "end": 800 }] }),
                ),
                _ => Reply::json(200, json!({ "id": "j", "status": "processing" })),
            }
        }
    });
    (server, polls)
}

fn assemblyai_poll(server: &TestServer) -> Result<Transcript, SttError> {
    let pcm = audio(1.0, &[]);
    let cancel = CancelToken::new();
    let input = AudioInput::new(&pcm, &cancel);
    let limits = assemblyai::Limits {
        poll_interval: Duration::from_millis(5),
        timeout: Duration::from_secs(10),
    };
    assemblyai::transcribe(&input, KEY, None, Some(&server.base()), &limits)
}

#[test]
fn assemblyai_survives_transient_poll_errors_and_resets_the_streak_after_a_good_poll() {
    // An hour-long job is polled hundreds of times; one 502 must not lose it.
    let replies = vec![
        json!(503),
        json!(429),
        json!("processing"),
        json!(502),
        json!(502),
        json!(502),
        json!(502),
        json!("completed"),
    ];
    let count = replies.len();
    let (server, polls) = assemblyai_poll_server(replies);
    let t = assemblyai_poll(&server).unwrap();
    assert_eq!(
        t.segments,
        vec![Segment {
            start_ms: 0,
            end_ms: 800,
            text: "Recovered.".into()
        }]
    );
    assert_eq!(polls.load(Ordering::SeqCst), count);
}

#[test]
fn assemblyai_fails_at_once_on_a_non_transient_poll_error() {
    let (server, polls) = assemblyai_poll_server(vec![json!(401)]);
    let e = assemblyai_poll(&server).unwrap_err();
    assert_eq!(
        e.to_string(),
        "assemblyai transcription failed (HTTP 401): check the API key"
    );
    assert_no_secret(&e);
    assert_eq!(polls.load(Ordering::SeqCst), 1);
}

#[test]
fn assemblyai_fails_once_transient_poll_errors_in_a_row_reach_the_limit() {
    let (server, polls) = assemblyai_poll_server(vec![json!(500)]);
    let e = assemblyai_poll(&server).unwrap_err();
    assert_eq!(e.to_string(), "assemblyai transcription failed (HTTP 500)");
    assert_no_secret(&e);
    assert_eq!(polls.load(Ordering::SeqCst), 5);
}

#[test]
fn assemblyai_keeps_the_text_of_a_job_with_no_word_timestamps() {
    // A completed job can carry its transcript with no usable words: the text
    // must not be dropped (packages/transcribe keeps it, #934).
    for words in [json!(null), json!([])] {
        let label = words.to_string();
        let server = TestServer::start(move |r| match (r.method.as_str(), r.url.as_str()) {
            ("POST", "/v2/upload") => Reply::json(200, json!({ "upload_url": "u" })),
            _ => Reply::json(
                200,
                json!({ "id": "j", "status": "completed", "language_code": "en",
                "text": "  Words without timestamps.  ", "words": words.clone(), "utterances": null }),
            ),
        });
        let t = assemblyai_poll(&server).unwrap();
        assert_eq!(
            t.segments,
            vec![Segment {
                start_ms: 0,
                end_ms: 1000,
                text: "Words without timestamps.".into()
            }],
            "words: {label}"
        );
    }
}

#[test]
fn assemblyai_gives_up_at_the_deadline_while_polling_or_waiting() {
    // A short poll interval leaves a pending poll at the deadline; a long one
    // puts the deadline before the next poll, which is then never sent.
    for (poll_ms, polls) in [(10, 1), (5_000, 0)] {
        // Every status poll takes 10 s to answer: a slow or stalled server.
        // Nothing waits for the answer, so the long stall costs the suite no
        // time and lets the limit below leave room for a busy CI runner.
        let server = TestServer::start(|r| match (r.method.as_str(), r.url.as_str()) {
            ("POST", "/v2/upload") => Reply::json(200, json!({ "upload_url": "u" })),
            ("POST", "/v2/transcript") => {
                Reply::json(200, json!({ "id": "j", "status": "queued" }))
            }
            _ => {
                std::thread::sleep(Duration::from_secs(10));
                Reply::json(200, json!({ "id": "j", "status": "processing" }))
            }
        });
        let pcm = audio(1.0, &[]);
        let cancel = CancelToken::new();
        let input = AudioInput::new(&pcm, &cancel);
        let limits = assemblyai::Limits {
            poll_interval: Duration::from_millis(poll_ms),
            timeout: Duration::from_millis(300),
        };
        let started = std::time::Instant::now();
        let e =
            assemblyai::transcribe(&input, KEY, None, Some(&server.base()), &limits).unwrap_err();
        let took = started.elapsed();
        // The clock also covers the upload and the submission before the
        // deadline starts; 3 s still proves the stalled poll was cut off.
        assert!(
            took < Duration::from_secs(3),
            "a 300 ms deadline took {took:?}"
        );
        assert_eq!(
            e.to_string(),
            "assemblyai transcription failed: timed out waiting for the transcript"
        );
        assert_eq!(
            server.requests().len(),
            2 + polls,
            "poll interval {poll_ms} ms"
        );
    }
}

#[test]
fn elevenlabs_sends_scribe_form_and_keeps_words_only() {
    let server = TestServer::start(|_| {
        Reply::json(
            200,
            json!({ "language_code": "fr", "text": "Bonjour à tous", "words": [
                { "text": "Bonjour", "start": 0.0, "end": 0.5, "type": "word" },
                { "text": " ", "start": 0.5, "end": 0.6, "type": "spacing" },
                { "text": "à", "start": 0.6, "end": 0.7 },
                { "text": "tous.", "start": 0.7, "end": 1.0, "type": "word" },
                { "text": "(rires)", "start": null, "end": null, "type": "word" }
            ]}),
        )
    });
    let pcm = audio(1.0, &[]);
    let config = ProviderConfig::ElevenLabs {
        api_key: KEY.into(),
        model: None,
        base_url: Some(server.base()),
    };
    let t = transcribe_with_provider(&pcm, &config, &CancelToken::new()).unwrap();
    assert_eq!(t.engine, "elevenlabs:scribe_v2");
    assert_eq!(
        t.segments,
        vec![Segment {
            start_ms: 0,
            end_ms: 1000,
            text: "Bonjour à tous.".into()
        }]
    );
    let r = &server.requests()[0];
    assert_eq!(r.url, "/v1/speech-to-text");
    assert_eq!(r.header("xi-api-key"), Some(KEY));
    let body = r.body_text();
    for needle in [
        "name=\"model_id\"",
        "scribe_v2",
        "timestamps_granularity",
        "tag_audio_events",
        "filename=\"audio.wav\"",
    ] {
        assert!(body.contains(needle), "missing {needle}");
    }
}

#[test]
fn gemini_sends_inline_audio_and_validates_the_answer() {
    let bad = Arc::new(AtomicUsize::new(0));
    let flag = bad.clone();
    let server = TestServer::start(move |_| {
        let text = if flag.load(Ordering::SeqCst) == 0 {
            "```json\n{\"language\":\"es\",\"segments\":[{\"start\":\"0:01\",\"end\":2.5,\"text\":\"Hola\"},{\"start\":99,\"end\":100,\"text\":\"ghost\"}]}\n```"
        } else {
            "{\"segments\":[{\"start\":1}]}"
        };
        Reply::json(
            200,
            json!({ "candidates": [{ "content": { "parts": [{ "text": text }] } }] }),
        )
    });
    let pcm = audio(3.0, &[]);
    let config = ProviderConfig::Gemini {
        api_key: KEY.into(),
        model: None,
        base_url: Some(server.base()),
    };
    let t = transcribe_with_provider(&pcm, &config, &CancelToken::new()).unwrap();
    assert_eq!(t.engine, "gemini:gemini-3.5-flash-lite");
    assert_eq!(t.language.as_deref(), Some("es"));
    assert_eq!(
        t.segments,
        vec![Segment {
            start_ms: 1000,
            end_ms: 2500,
            text: "Hola".into()
        }]
    );
    let r = &server.requests()[0];
    assert_eq!(r.url, "/models/gemini-3.5-flash-lite:generateContent");
    assert_eq!(r.header("x-goog-api-key"), Some(KEY));
    let body: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
    assert_eq!(
        body["contents"][0]["parts"][0]["inline_data"]["mime_type"],
        "audio/wav"
    );
    assert_eq!(
        body["generationConfig"]["responseMimeType"],
        "application/json"
    );

    bad.store(1, Ordering::SeqCst);
    let e = transcribe_with_provider(&pcm, &config, &CancelToken::new()).unwrap_err();
    assert_eq!(
        e.to_string(),
        "gemini transcription failed (HTTP 200): the answer did not match the transcript format"
    );
}

const GEMINI_ANSWER: &str =
    r#"{"language":"en","segments":[{"start":0.2,"end":1.5,"text":"Hello world."}]}"#;

fn gemini_with_parts(parts: serde_json::Value) -> Result<Transcript, SttError> {
    let server = TestServer::start(move |_| {
        Reply::json(
            200,
            json!({ "candidates": [{ "content": { "parts": parts.clone() } }] }),
        )
    });
    let pcm = audio(3.0, &[]);
    let cancel = CancelToken::new();
    let input = AudioInput::new(&pcm, &cancel);
    gemini::transcribe(&input, KEY, None, Some(&server.base()), None)
}

#[test]
fn gemini_ignores_thought_parts_around_the_answer() {
    for parts in [
        json!([{ "text": "Listening carefully before transcribing...", "thought": true }, { "text": GEMINI_ANSWER }]),
        json!([{ "text": GEMINI_ANSWER }, { "text": "That should do it.", "thought": true }]),
        json!([{ "text": "Checking the timing.", "thought": true }, { "text": GEMINI_ANSWER, "thought": false }]),
    ] {
        let t = gemini_with_parts(parts).unwrap();
        assert_eq!(t.segments.len(), 1);
        assert_eq!(t.segments[0].text, "Hello world.");
        assert_eq!(t.language.as_deref(), Some("en"));
    }
}

#[test]
fn gemini_never_reads_a_thought_part_as_the_transcript() {
    let decoy = r#"{"segments":[{"start":0,"end":1,"text":"from the reasoning"}]}"#;
    let t = gemini_with_parts(json!([
        { "text": decoy, "thought": true },
        { "text": GEMINI_ANSWER }
    ]))
    .unwrap();
    assert_eq!(t.segments[0].text, "Hello world.");

    let e = gemini_with_parts(json!([{ "text": decoy, "thought": true }])).unwrap_err();
    assert_eq!(
        e.to_string(),
        "gemini transcription failed (HTTP 200): the answer had no transcript"
    );
}

#[test]
fn gemini_keeps_the_other_pieces_when_one_answer_is_unusable() {
    let sent = AtomicUsize::new(0);
    let server = TestServer::start(move |_| {
        let text = if sent.fetch_add(1, Ordering::SeqCst) == 1 {
            "{\"segments\":[{\"start\":1}]}"
        } else {
            "{\"language\":\"es\",\"segments\":[{\"start\":0.5,\"end\":1.5,\"text\":\"Hola\"}]}"
        };
        Reply::json(
            200,
            json!({ "candidates": [{ "content": { "parts": [{ "text": text }] } }] }),
        )
    });
    let pcm = audio(25.0, &[(9.0, 10.5), (19.0, 20.5)]);
    let cancel = CancelToken::new();
    let input = AudioInput::new(&pcm, &cancel);
    let t =
        gemini::transcribe(&input, KEY, None, Some(&server.base()), Some((12.0, 10.0))).unwrap();
    assert_eq!(server.requests().len(), 3);
    let starts: Vec<u64> = t.segments.iter().map(|s| s.start_ms).collect();
    assert_eq!(starts, vec![500, 20_250]);
    assert_eq!(t.language.as_deref(), Some("es"));
    assert_eq!(
        t.gaps,
        vec![Gap {
            start_ms: 9_750,
            end_ms: 19_750,
            reason: "gemini transcription failed (HTTP 200): the answer did not match the transcript format".into()
        }]
    );
}

#[test]
fn none_is_one_gap_and_cancel_stops_before_sending() {
    let pcm = audio(2.5, &[]);
    let t = transcribe_with_provider(&pcm, &ProviderConfig::None, &CancelToken::new()).unwrap();
    assert_eq!(t.engine, "none");
    assert_eq!(
        t.gaps,
        vec![Gap {
            start_ms: 0,
            end_ms: 2500,
            reason: "transcription off".into()
        }]
    );

    let server = TestServer::start(|_| Reply::json(200, json!({})));
    let cancel = CancelToken::new();
    cancel.cancel();
    let e = transcribe_with_provider(
        &pcm,
        &ProviderConfig::Deepgram {
            api_key: KEY.into(),
            model: None,
            base_url: Some(server.base()),
        },
        &cancel,
    )
    .unwrap_err();
    assert!(matches!(e, SttError::Cancelled));
    assert!(server.requests().is_empty());
}

#[test]
fn cancel_while_waiting_for_a_slow_provider_returns_at_once() {
    let server = TestServer::start(|_| {
        std::thread::sleep(Duration::from_secs(3));
        Reply::json(200, json!({ "results": {} }))
    });
    let pcm = audio(1.0, &[]);
    let cancel = CancelToken::new();
    let c = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        c.cancel();
    });
    let started = std::time::Instant::now();
    let e = transcribe_with_provider(
        &pcm,
        &ProviderConfig::Deepgram {
            api_key: KEY.into(),
            model: None,
            base_url: Some(server.base()),
        },
        &cancel,
    )
    .unwrap_err();
    assert!(matches!(e, SttError::Cancelled));
    assert!(started.elapsed() < Duration::from_millis(1500));
}

#[test]
fn clipy_posts_wav_with_the_clipy_token_and_reads_the_deepgram_answer() {
    let server = TestServer::start(|_| {
        Reply::json(
            200,
            json!({ "results": {
                "channels": [{ "detected_language": "en" }],
                "utterances": [{ "start": 0.2, "end": 1.4, "transcript": "Hello from Clipy." }]
            }}),
        )
    });
    let config = ProviderConfig::Clipy {
        token: KEY.into(),
        base_url: format!("{}/", server.base()),
        keyterms: vec![],
        ogg: None,
    };
    let t = transcribe_with_provider(&audio(2.0, &[]), &config, &CancelToken::new()).unwrap();
    assert_eq!(t.segments[0].text, "Hello from Clipy.");
    assert_eq!(t.engine, "Clipy:deepgram");
    assert_eq!(t.language.as_deref(), Some("en"));
    let r = &server.requests()[0];
    // Clipy chooses the model, so none is sent.
    assert!(
        r.url.starts_with(
            "/api/stt/v1/listen?smart_format=true&punctuate=true&utterances=true&language=multi"
        ),
        "{}",
        r.url
    );
    assert_eq!(
        r.header("authorization"),
        Some(format!("Bearer {KEY}").as_str())
    );
    assert_eq!(r.header("content-type"), Some("audio/wav"));
    assert_eq!(&r.body[..4], b"RIFF");
    assert!(!format!("{config:?}").contains(KEY));
}

/// A server that takes compressed audio with `status`, and any WAV.
fn clipy_answering_ogg_with(status: u16) -> TestServer {
    TestServer::start(move |r| match r.header("content-type") {
        Some("audio/ogg") if status != 200 => {
            Reply::json(status, json!({ "err_msg": "No." })).with_header("retry-after", "0")
        }
        _ => Reply::json(
            200,
            json!({ "results": { "utterances": [{ "start": 0.2, "end": 1.4, "transcript": "Hello." }] } }),
        ),
    })
}

fn clipy_with_ogg(server: &TestServer) -> ProviderConfig {
    ProviderConfig::Clipy {
        token: KEY.into(),
        base_url: server.base(),
        keyterms: vec![],
        ogg: Some(Arc::new(b"OggS the same audio".to_vec())),
    }
}

#[test]
fn clipy_gets_the_compressed_audio_when_there_is_one() {
    let server = clipy_answering_ogg_with(200);
    let t = transcribe_with_provider(&audio(2.0, &[]), &clipy_with_ogg(&server), &CancelToken::new()).unwrap();
    assert_eq!(t.segments[0].text, "Hello.");
    let sent = server.requests();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].header("content-type"), Some("audio/ogg"));
    assert_eq!(sent[0].body, b"OggS the same audio");
}

#[test]
fn clipy_gets_the_wav_when_it_refuses_the_compressed_audio() {
    for status in [400, 402, 413, 415] {
        let server = clipy_answering_ogg_with(status);
        let t = transcribe_with_provider(&audio(2.0, &[]), &clipy_with_ogg(&server), &CancelToken::new()).unwrap();
        assert_eq!(t.segments[0].text, "Hello.", "{status}");
        let sent = server.requests();
        assert_eq!(sent.len(), 2, "{status}");
        assert_eq!(&sent[1].body[..4], b"RIFF", "{status}");
    }
    // Signed out, or a server that is down, is no reason to send more.
    for status in [401, 500] {
        let server = clipy_answering_ogg_with(status);
        transcribe_with_provider(&audio(2.0, &[]), &clipy_with_ogg(&server), &CancelToken::new()).unwrap_err();
        assert_eq!(server.requests().len(), 1, "{status}");
    }
}

#[test]
fn clipy_sends_dictionary_words_as_keyterms() {
    let server = TestServer::start(|_| {
        Reply::json(
            200,
            json!({ "results": {
                "channels": [{ "detected_language": "en" }],
                "utterances": [{ "start": 0.2, "end": 1.4, "transcript": "Ask Sawyer." }]
            }}),
        )
    });
    let mut words: Vec<String> = vec![
        " Sawyer ".into(),
        "sawyer".into(),
        "".into(),
        "x".repeat(101),
    ];
    words.extend((0..60).map(|i| format!("term{i}")));
    let config = ProviderConfig::Clipy {
        token: KEY.into(),
        base_url: server.base(),
        keyterms: words,
        ogg: None,
    };
    transcribe_with_provider(&audio(2.0, &[]), &config, &CancelToken::new()).unwrap();
    let url = &server.requests()[0].url;
    let terms: Vec<&str> = url
        .split('&')
        .filter_map(|pair| pair.strip_prefix("keyterm="))
        .collect();
    assert_eq!(terms.len(), 50, "{url}");
    assert_eq!(terms[0], "Sawyer");
    assert_eq!(terms[1], "term0");
    assert!(url.contains("language=multi"));
    assert!(!url.contains("detect_language"));
}

#[test]
fn clipy_multi_answer_takes_the_language_heard_most() {
    let server = TestServer::start(|_| {
        Reply::json(
            200,
            json!({ "results": {
                "channels": [{ "alternatives": [{ "languages": ["hi", "en"], "words": [] }] }],
                "utterances": [{ "start": 0.2, "end": 1.4, "transcript": "तो sir, यह product." }]
            }}),
        )
    });
    let config = ProviderConfig::Clipy {
        token: KEY.into(),
        base_url: server.base(),
        keyterms: vec![],
        ogg: None,
    };
    let t = transcribe_with_provider(&audio(2.0, &[]), &config, &CancelToken::new()).unwrap();
    assert_eq!(t.language.as_deref(), Some("hi"));
}

#[test]
fn clipy_errors_show_clipys_message() {
    let reply = Arc::new(std::sync::Mutex::new((200u16, json!({}))));
    let current = reply.clone();
    let server = TestServer::start(move |_| {
        let (status, body) = current.lock().unwrap().clone();
        Reply::json(status, body).with_header("retry-after", "0")
    });
    let run = |status: u16, body: serde_json::Value| {
        *reply.lock().unwrap() = (status, body);
        transcribe_with_provider(
            &audio(1.0, &[]),
            &ProviderConfig::Clipy {
                token: KEY.into(),
                base_url: server.base(),
                keyterms: vec![],
                ogg: None,
            },
            &CancelToken::new(),
        )
        .unwrap_err()
        .to_string()
    };
    assert_eq!(
        run(
            402,
            json!({ "err_code": "CLIPY_QUOTA_EXCEEDED", "err_msg": "You have used this month's minutes." })
        ),
        "Clipy transcription failed: You have used this month's minutes"
    );
    assert_eq!(
        run(
            401,
            json!({ "err_code": "INVALID_AUTH", "err_msg": "Sign in to Clipy and send your Clipy token." })
        ),
        "Clipy transcription failed: your Clipy sign-in has expired. Sign in to Clipy again"
    );
    assert_eq!(
        run(500, json!({ "secret": "BODY" })),
        "Clipy transcription failed: Clipy answered HTTP 500"
    );
    // A rate limit is sent again once, then its message is shown.
    let before = server.requests().len();
    assert_eq!(
        run(
            429,
            json!({ "err_msg": "Too many transcription requests. Try again shortly." })
        ),
        "Clipy transcription failed: Too many transcription requests. Try again shortly"
    );
    assert_eq!(server.requests().len(), before + 2);
}
