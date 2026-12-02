//! Splits a 16 kHz mono WAV into voices with the downloaded voice models and
//! prints the turns: `cargo run --example diarize -- call.wav [model-root]`.
//! Downloads the models (47 MB) into the model root first if they are missing.
//! `CLIPY_VOICE_THRESHOLD` overrides the clustering threshold.

use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let wav = PathBuf::from(args.next().expect("usage: diarize <file.wav> [model-root]"));
    let root = args.next().map(PathBuf::from);
    let cancel = clipy_local_stt::CancelToken::new();
    clipy_local_stt::download_voices(root.as_deref(), &mut |_| {}, &cancel)
        .expect("download the voice models");
    let pcm = clipy_local_stt::read_wav(&wav).expect("read the WAV");
    let started = std::time::Instant::now();
    let threshold = std::env::var("CLIPY_VOICE_THRESHOLD")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(clipy_local_stt::speakers::CLUSTER_THRESHOLD);
    let turns = clipy_local_stt::speakers::diarize_with_threshold(
        &pcm,
        root.as_deref(),
        threshold,
        &cancel,
    )
    .expect("diarize");
    for t in &turns {
        println!("{:>8} {:>8}  voice {}", t.start_ms, t.end_ms, t.speaker);
    }
    eprintln!(
        "{} turns, {} voices, {:.1}s of audio in {:.1}s",
        turns.len(),
        turns
            .iter()
            .map(|t| t.speaker)
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        pcm.len() as f64 / 16_000.0,
        started.elapsed().as_secs_f64()
    );
}
