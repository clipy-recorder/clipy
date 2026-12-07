# Exploration: X (Twitter) and TikTok in `/watch`

Status: exploration and design only. No code was changed.
Date: 2026-12-07. Tested from a cloud container (datacenter IP) with yt-dlp
2026.12.06, `@clipy/cli` 0.21.0 and the treg API.

## TL;DR

- **The local pipeline already works on X and TikTok video.** I downloaded one
  X video and one TikTok video without logging in and ran each through
  `clipy context import <file> --local` with no changes. Each one produced a
  full AREC with a transcript, key moments and frames. The missing piece is a
  small **URL resolver**: it turns an X or TikTok link into a bounded temporary
  MP4 plus metadata, then hands the file to the existing local take.
- **No login is needed for either platform today.**
  - X: the public embed endpoint `cdn.syndication.twimg.com/tweet-result`
    returns the post text, author and direct `video.twimg.com` MP4 variants
    over plain HTTPS, with no binary and no key. yt-dlp also works.
  - TikTok: yt-dlp, which Clipy already manages and self-updates, returns the
    metadata, the MP4 and **TikTok's own captions** without login.
- **Prefer TikTok's own captions over transcribing when they exist.** For the
  same video they are cleaner and far more finely timed (cues about 1.5 s long)
  than the on-device `english-fast` model (segments about 18 s long, with small
  word errors). X has no public captions, so X always needs speech-to-text.
- **Cheap APIs cover both platforms out of the box.** They make a sensible
  opt-in fallback, never the default. Measured through treg:
  - TikTok captions: **$0.001–$0.0019** per call (anyapi, ScrapeCreators)
  - TikTok metadata: **$0.0005**
  - X post plus video URLs: **$0.001** (TikHub)
  - X AI transcript: ScrapeCreators charges about **$0.0019** for videos up to
    2 minutes. Longer videos cost 10 credits per started minute, so this
    8.5-minute video would be about **$0.17**.
  - Supadata covers X and TikTok directly: 1 credit for native captions, 2
    credits per minute for AI.
- **Recommendation:**
  - Phase 1: free, local, no login. Use syndication for X and yt-dlp for
    TikTok, take native captions first, and fall back to local speech-to-text.
  - Phase 2: an opt-in third-party resolver or transcriber. Default to treg,
    because one key reaches several providers and it is already in use. It
    runs only when the user has set a key and the local path fails.

## 1. How `/watch` works today

The plugin itself is only instructions. All the work happens in the Clipy CLI
(`@clipy/cli`), which lives in `clipy-recorder/clipy-cli` and **is not in this
repository**. Citations into the CLI refer to the published
`@clipy/cli@0.21.0` package (`dist/…`), the version the skill pins.

### The plugin (this repo)

- `plugins/watch/skills/watch/SKILL.md:1-7`: the frontmatter description
  limits triggering to "a YouTube URL, a Loom share link or a path to a video
  file". X and TikTok links do not trigger the skill today.
- `SKILL.md:27-32`: the CLI is found with `command -v clipy`, or the skill
  falls back to `npx -y @clipy/cli@0.21.0`. The pinned version is checked by
  `scripts/plugin-pins.test.mjs`.
- `SKILL.md:40-56`: YouTube and Loom links run
  `clipy context import '<url>' --json`.
- `SKILL.md:58-100`: local files go through `clipy local status`, a one-time
  model download (asked first), then `clipy context import '<path>' --local --json`.
- `SKILL.md:102-128`: the agent reads `contextPath` (URL import) or `arec`
  (local import), plus `frames/` for a local import.
- `SKILL.md:130-141`: answers cite `[mm:ss]` timestamps.
  `SKILL.md:143-160`: the error-code table.
- The skill is copied into `plugins/gemini-watch/commands/watch.toml` by
  `scripts/gen-gemini-watch.mjs`. `--check` runs in CI, so any SKILL.md edit
  must be regenerated.
- `README.md:63-75` (the quick start; the no-login line is at :72), `plugins/watch/README.md`,
  `plugins/watch/.claude-plugin/plugin.json` and `.claude-plugin/marketplace.json`
  each name only YouTube, Loom and files.

### The CLI (`@clipy/cli@0.21.0`)

**Routing.** `dist/index.js:7814-7873` handles `context import`:
- with `--local` and an existing file, it calls `cmdContextImportLocal`
  (`index.js:4174-4197`)
- otherwise it calls `cmdContextImport` (`dist/context/importCmd.js:685`)

**URL detection.** `classifyInput`, at `importCmd.js:31-65`, parses the input
with `new URL()` and checks the host:
- `isYoutubeHost` leads to `parseYoutubeId`, then the canonical URL
  (`importCmd.js:44-51`, `context/youtubeUrl.js:29-66`)
- `isLoomHost` leads to `parseLoomId` (`importCmd.js:52-58`)
- any other http(s) URL becomes `kind: "url"`, which is then refused with
  `invalid_url: "direct media URLs are not supported yet"`
  (`importCmd.js:59`, `687-689`)
- a path that exists becomes `local`; anything else is `source_unreadable`

**An X or TikTok link today** therefore fails with `invalid_url`.

**YouTube** (`compileYoutube`, `importCmd.js:154-236`):
- It resolves the managed yt-dlp (`context/ytdlp.js:169`). That binary is a
  nightly build in `~/.clipy/bin`, refreshed weekly (`ytdlp.js:20-26`).
- It reads metadata with `yt-dlp -J` (`ytdlp.js:191-213`), then fetches the
  caption tracks (`fetchCaptions`, `ytdlp.js:382`).
- **No media is downloaded.**

**Loom** (`compileLoom`, `importCmd.js:255-332`): Loom's published transcript
is fetched over plain HTTPS with no binary. It is labelled `auto_captions`
because it is machine-generated. This is the model to follow for X
syndication.

**Bundle.** `finish()` (`importCmd.js:372-392`) runs the
deterministic sufficiency classifier and `buildManifest`. Then
`renderArecMarkdown` (`context-core/arec.js:145`) writes the
`imported-context` profile. `writeBundle` (`importCmd.js:429-466`) writes
`clipy-context-<fnv(fingerprint)>/` with:
- `recording.arec` and `recording.md`
- `manifest.json`
- `transcript.json`

**Frames for URL imports.** These come only with `--sync`. The server picks
the timestamps, then `collectFrames` (`importCmd.js:642-684`) borrows a video
of 720p or less to a temporary folder (`context/videoFetch.js:220-251`, with
caps on size, duration and time). It cuts frames with ffmpeg
(`context/frames.js`) and deletes the video. Without `--sync`, a URL import is
transcript-only.

**Local files** (`--local`) go through `finishLocalTake` (`index.js:95-108`),
then `runLocalTake`, then `processRecording` (`local/pipeline.js:246`). That
pipeline:
- transcribes on the device (sherpa-onnx; `english-fast` by default)
- picks moments by rules, or with the user's own model key
- extracts a JPEG for each moment (`local/media.js:75`)
- writes the `recording` AREC profile (`local/arec.js:52-150`)

The AREC metadata line is either `Source: screen capture` or
`Source: imported file …` (`local/arec.js:64-69`). There is no field for an
origin URL.

**Timestamps.**
- URL bundles use `mm:ss` (`context-core/arec.js:28`).
- Local AREC uses `HH:MM:SS.mmm` and a `## Key moments` JSON block with
  `t_ms`, `frame_at_ms`, `caption` and `frame_url` (`local/arec.js:15-19`,
  `119-150`).

**Contract note.** `manifest.source.kind` and the transcript `source` labels
(`creator_captions`, `auto_captions`, `local_stt`, …;
`context-core/arec.js:137-144`) live in `lib/context-core`. The CLI, the
Chrome extension and the server all share that "frozen contract"
(`context-core/types.js`). Adding `x` and `tiktok` source kinds is a change to
the contract, not only to the CLI.

## 2. Resolving X and TikTok links: options, tested live

| Option | X | TikTok | Auth | Cost | Maintenance | Live result |
|---|---|---|---|---|---|---|
| **X syndication** `cdn.syndication.twimg.com/tweet-result?id=<id>&token=<t>` | ✅ text, author, `mediaDetails[]` with MP4 and m3u8 variants, `note_tweet`, `quoted_tweet` | n/a | none | free | low to medium (undocumented, but used by every embed and by `react-tweet`) | **200**. All 4 variants returned (270p–720p MP4 and HLS); duration 506,781 ms |
| `video.twimg.com` MP4 | ✅ media | n/a | none | free | low | **200**, 6.7 MB (270p) downloaded with plain curl |
| **yt-dlp** (managed nightly) | ✅ | ✅ metadata, MP4, **captions** | none | free | medium (yt-dlp tracks site changes; Clipy already self-updates it weekly) | X **ok** (9 formats, no subtitles). TikTok **ok** (metadata, 3.8 MB h264 720p, `eng-US` VTT). One TikTok connection reset; it succeeded on retry |
| TikTok oEmbed `tiktok.com/oembed?url=` | n/a | metadata only (title, author, thumbnail); **no media, no captions** | none | free | low | **200**. Useful only to validate a link and get a title |
| X oEmbed `publish.x.com/oembed` | HTML blockquote only | n/a | none | free | low | **200** (after a 301 from publish.twitter.com). No media |
| fxtwitter API `api.fxtwitter.com/status/<id>` | ✅ JSON and video URL | n/a | none | free | third-party, community-run | **200**. Possible free fallback, but adds a dependency on someone else's server |
| **treg → TikHub** `tikhub.x.twitter-web-fetch-tweet-detail` | ✅ text and variants | | treg key | $0.001 | vendor | ✅ (parent session) |
| **treg → ScrapeCreators** `v1-twitter-tweet-transcript` | ✅ AI transcript | | treg key | $0.00188 up to 120 s; then 10 credits per started minute | vendor | **400 with $0 charged** for 507 s: "Pass allow_long_transcription=true". About $0.17 at full length |
| **treg → ScrapeCreators** `v1-tiktok-video-transcript` | | ✅ VTT | treg key | $0.00188 | vendor | **200**, 4.5 s, same VTT as yt-dlp |
| **treg → anyapi** `tiktok.video.captions` | | ✅ VTT and language | treg key | $0.00105 measured (listed $0.002) | vendor | **200**, 5.0 s |
| **treg** `tiktok.video.detail` (routed) | | ✅ metadata and subtitle URLs, **no video URL** | treg key | $0.0005 | vendor | **200**, 2.8 s, served by crawl4ai |
| treg → anyapi `tiktok.video_transcript_full` | | AI transcript with speakers | treg key | listed $0.0176, up to $0.0995 | vendor | not run |
| Supadata (direct) | ✅ | ✅ | API key | 1 credit native, 2 credits per minute AI. Free tier 100 credits a month; Pro $17 for 3,000 credits | vendor | not run (no key) |
| ScrapeCreators (direct) | ✅ | ✅ | API key | $47 for 25k credits ($0.00188 each), 100 free credits | vendor | via treg only |
| Apify actors | some | ✅ | Apify token | $0.002–$0.025 per transcript | many small vendors, uneven quality | not run |
| treg `x.x.*` (official X API) | ✅ | | **OAuth X account** | $0.005 | | breaks no-login. Not recommended |

### Notes per option

**X syndication.**
- It accepted `token=a`. The token embed clients compute is
  `((Number(id) / 1e15) * Math.PI).toString(36).replace(/(0+|\.)/g, "")`.
  Send the computed token, so that stricter validation later does not break
  the resolver.
- Media types in `mediaDetails[]` are `photo`, `video` and `animated_gif`.
  The JSON also carries `quoted_tweet`, a `parent` reply, and `note_tweet`
  (long posts).
- Expected failures:
  - protected or deleted posts come back as an empty body or 404
  - age-restricted posts come back as `TweetTombstone`
- No rate limits are published. Responses are CDN-cached, and single lookups
  were fine.

**yt-dlp on X.** yt-dlp uses guest-token GraphQL and can fall back to
syndication (`--extractor-args twitter:api=syndication`). Guest tokens are
rate-limited per IP.

**yt-dlp on TikTok.**
- It warned "no impersonate target is available" and still worked. TikTok
  fingerprints TLS and sometimes blocks datacenter IPs, so make sure
  impersonation (curl_cffi) is available.
- Clipy downloads the asset named `yt-dlp` on Linux (`ytdlp.js:31-37`). That
  is the Python zipapp, which does not bundle curl_cffi. The standalone
  `yt-dlp_linux` and `yt-dlp_macos` builds are expected to bundle it. Verify
  this before relying on TikTok.
- `-J` listed **no** `subtitles` for the TikTok video, but `--write-subs`
  downloaded `eng-US` anyway. A captions probe must try the download, not trust
  `-J` alone. Treat this as a quirk to re-check.

**TikTok short links.**
- `vm.tiktok.com`, `vt.tiktok.com` and `tiktok.com/t/` resolve with a 301 or
  302 redirect.
- **An invalid code redirects to the home page** (`https://www.tiktok.com/?_r=1`
  was observed). The resolver must check that the final URL is a video or photo
  URL, and otherwise return `invalid_url`.

**Legal and ToS.**
- X's terms have prohibited "crawling or scraping … without prior written
  consent" since September 2023.
- TikTok's terms prohibit automated extraction without written approval.
- Neither is criminal in itself for public data in the US. The clauses are
  contractual, and exposure grows with volume, with logging in, and with
  redistribution.

Clipy's posture should stay as it is for YouTube:
- the user's own machine fetches one item the user named
- the media is used to make the user's own notes, and nothing is
  redistributed
- the video is bounded and deleted, or kept only inside the user's local AREC
  folder, which is what `--local` already does with files

The same honesty applies to API vendors: they scrape for you. Disclose in the
README and the CLI output that the link goes to a third party. This is a
product and legal call, not an engineering one (see open questions).

## 2b. Getting direct download links (tested 2026-12-07)

The goal is a URL that any process (ffmpeg, curl, a browser, another agent)
can download with **no cookies and no login**, so "watch it and act on it"
works the same everywhere.

| Flow | Link it gives | Plain `curl`, no cookies | Lifetime | Cost |
|---|---|---|---|---|
| **X: syndication** `tweet-result` → `mediaDetails[].video_info.variants` | `https://video.twimg.com/amplify_video/<id>/vid/avc1/<WxH>/<name>.mp4?tag=16` (270p, 360p, 720p and HLS) | ✅ **200**, full file | **Unsigned**: no expiry in the URL. It stays valid while the post is up | free |
| X: yt-dlp `-g` | the same `video.twimg.com` URLs | ✅ | same | free |
| X: treg → TikHub tweet detail | the same `video.twimg.com` URLs | ✅ (parent session) | same | $0.001 |
| **TikTok: yt-dlp `-g`** (web API) | `v19-webapp-prime.us.tiktok.com/video/tos/...` | ❌ **403**, even with User-Agent and Referer | session-bound | free |
| TikTok: yt-dlp `-g --cookies jar.txt`, then `curl -b jar.txt` | same | ✅ **206**, but only with the `tt_chain_token` cookie jar from the same yt-dlp session | session-bound, hours | free |
| TikTok: yt-dlp download (`-o file.mp4`) | n/a: yt-dlp downloads the file itself | ✅ 3.8 MB h264 720p | n/a | free |
| TikTok: treg → TikHub `tiktok.video.detail` (web) | a mix: `*-webapp-prime.us.tiktok.com` links return 403; `v16m-webapp.tiktokcdn-us.com` and `v16m.tiktokcdn-us.com` links return 206 | ⚠️ some | expiry hex in the path (+1 to 2 days) | $0.001 |
| **TikTok: treg → ScrapeCreators `/v2/tiktok/video`** (app API) | `aweme_detail.video.{play_addr, play_addr_h264, download_addr, download_no_watermark_addr}.url_list[]` on `v16m.tiktokcdn-us.com` and `api16-normal-*.tiktokv.us/aweme/v1/play/` | ✅ **200**: full 5.2 MB **no-watermark** h264 720×1280 with AAC audio, downloaded with plain curl | signed. The path segment `6b179061` is a hex Unix expiry, about **6 h** later. Also includes caption URLs | $0.00188 |

**What this means.**

- **X is solved for free.** The syndication MP4 links are stable, public and
  unsigned, so Clipy can store the link itself in the AREC metadata, and any
  tool can download it later.
- **TikTok has two working routes.**
  1. Free and local: let yt-dlp **download the file**, rather than trying to
     hand out a link. Its link only works inside its own cookie session.
  2. A cheap API: ScrapeCreators' app-API response gives **portable,
     no-watermark** links for about $0.002. They expire within hours, so
     download straight away and never store the link as a permanent reference.
     TikHub's web response is cheaper but only some of its links are portable.
     Pick the `tiktokcdn` hosts and try them in order.
- **Design consequence:** the resolver's output should be
  `{ mediaUrl, headers?, expiresAt? }` or `{ localFile }`. The X and
  ScrapeCreators paths fill `mediaUrl` (with `expiresAt` for TikTok). The
  yt-dlp path fills `localFile`. Downstream code (frames, speech-to-text,
  "act on it") always works from a local, bounded temporary file, so link
  expiry never leaks into the AREC.
- **"Maybe all of that" (Instagram, Facebook, YouTube Shorts and others).**
  - yt-dlp covers more than 1,800 sites. Instagram often demands login from
    datacenter IPs.
  - The same cheap vendors (ScrapeCreators, TikHub, Supadata, through treg)
    already expose Instagram and Facebook post detail and transcripts with media
    links.
  - A pluggable `resolve(url)` with a local-first chain (dedicated public
    endpoint → yt-dlp → opt-in API) scales to those without new architecture.
  - Not tested live here.

## 3. URLs to detect

### X

- **Hosts:** `x.com`, `twitter.com`, `www.` / `mobile.` / `m.` variants of
  both. Optionally the embed fixers `fxtwitter.com`, `vxtwitter.com`,
  `fixupx.com` and `fixvx.com`, mapped to the ID.
- **Paths:**
  - `/<user>/status/<id>`, with an optional `/video/<n>` or `/photo/<n>`
  - `/i/status/<id>`, `/i/web/status/<id>`, `/statuses/<id>`
- **IDs:** 1–19 digits. Ignore the query (`?s=20&t=…`).
- **`t.co/<code>`:** follow the redirect with HEAD, at most 3 hops. Accept it
  only if it lands on an X status URL; refuse anything else (it can point
  anywhere).
- **Unsupported, with a clear `unsupported_kind` code:**
  - `/i/spaces/<id>` (Spaces: live audio; a recording, if one exists, is
    HLS-only and needs auth)
  - `/i/broadcasts/<id>` (live)
  - `/<user>/article/<id>` (Articles)
  - profile, list, search and community URLs

### TikTok

- **Hosts:** `www.tiktok.com`, `tiktok.com`, `m.tiktok.com`, `vm.tiktok.com`,
  `vt.tiktok.com`.
- **Paths:**
  - `/@<user>/video/<id>` (main form)
  - `/@<user>/photo/<id>` (slideshow)
  - `/embed/v2/<id>`, `/embed/<id>`
  - `/v/<id>.html` (old mobile)
  - `/share/video/<id>`
  - `/t/<code>` and `vm.` / `vt.` short links, which need a redirect resolve
- **IDs:** 18–19 digits.
- **Unsupported:** `/@<user>/live`, profiles, `/tag/`, `/music/` and
  `/search`.

### Edge cases

| Case | Behaviour |
|---|---|
| X post with several videos | `mediaDetails[]` has more than one video. Default to the `/video/<n>` the link names, else the first, and list the others in a warning. A later `--all-media` could concatenate them, or produce one AREC each. |
| Quoted post | If the post has no media of its own but `quoted_tweet` does, watch the quoted media and say so in the AREC metadata. Always include the quoted text as context. |
| Reply or thread | Watch only the linked post. Include the `parent` text when present. Unrolling a thread needs authenticated APIs. Out of scope. |
| GIF (`animated_gif`) | Silent MP4. Skip speech-to-text and take frames only. The local pipeline already handles "no audio" (`hasAudioStream`, `local/media.js:58`). |
| Photo-only post | Nothing to watch. Return `no_video` and include the text. Images could become "frames" later. |
| Amplify, promoted or long video (Premium uploads up to about 3 h) | Apply the existing 4 h and 1.5 GB caps (`videoFetch.js:16-20`). |
| Age-restricted or protected post | Syndication returns a tombstone or 404. Return `source_private`, with no login workaround. |
| TikTok slideshow (`/photo/`) | Images plus a music track. yt-dlp support is partial. Use the image URLs as frames and transcribe the audio only if there is speech (it is usually music). Treat as phase 3. |
| TikTok "original sound" vs licensed music | Speech-to-text on music produces junk. The classifier's "no recognized speech" gap already guards against it. |
| TikTok with burned-in on-screen text | Captions miss it. Frames carry it. |
| Region-blocked or removed TikTok | yt-dlp error, mapped to `invalid_url` or `source_unavailable`. |

## 4. Transcription

- **Reuse the local pipeline as it is.** Both test files went through
  `clipy context import <mp4> --local` (`english-fast`, rules planner):
  - TikTok: 40.8 s, 3 segments, 3 frames
  - X: 506.8 s, 28 segments, 3 frames
  - no changes, no account

  Small errors appeared ("Cstitution", "pluffhing"), and segments are about
  18 s long. That is fine for summaries and coarse for citations.
- **TikTok's own captions are better when present.**
  - TikTok exposes its ASR captions (`eng-US` WebVTT, cues of about 1.5 s,
    correct punctuation and casing) through yt-dlp, and through the cheap APIs
    as the same VTT.
  - Label them `auto_captions`, as with Loom.
  - Many TikToks have none (the 2019 test video had none), so speech-to-text
    remains the fallback.
  - `--transcript`, `--language` and the json3/VTT parsers already exist
    (`importCmd.js:69-106`).
- **X:** no captions are available from syndication or yt-dlp. Always use
  local speech-to-text, or the user's own provider key through the existing
  `clipy local setup --transcribe openai|deepgram|…`.

## 5. Recommended design

### Shape

Add a `resolveSocial(url) → { kind: "x" | "tiktok", id, canonicalUrl, title,
author, postedAt, text, quoted?, mediaUrl | ytDlpTarget, captions?: {format,
text, language} }` step in front of the existing pipelines. Then:

1. If captions came back (TikTok), use them as the transcript.
2. Borrow the media in all cases (it is short and bounded) and run the
   **local take** with that transcript or with on-device speech-to-text. This
   gives frames and moments with no `--sync` and no server. X and TikTok are
   visual formats, so frames matter more here than for YouTube talks.
3. Write the local AREC. Extend `renderLocalArec` with an `origin` of
   `{ kind: "url", platform, canonicalUrl, author, postedAt }`, and add a
   `## Post text` section (inline-escaped, treated as untrusted).

Why the local take and not the URL bundle:
- the media has to be downloaded for speech-to-text anyway
- the local take already does speech-to-text, moments and frames, with no
  server

The cost is the one-time speech-model download, which is only needed when
there are no captions.

### Phases

**Phase 1: free, local, no login (CLI and skill).**

- **CLI** (in `clipy-recorder/clipy-cli`):
  - `context/xUrl.ts` and `context/tiktokUrl.ts`: `isXHost`, `parseXStatusId`,
    `isTikTokHost` and `parseTikTokId`, plus a short-link resolver with HEAD,
    a hop limit and a final-URL check.
  - `context/xSyndication.ts`: computed token, allowlisted fields (like
    `fetchVideoMeta`), smallest MP4 variant of 720p or less, tombstone and 404
    mapped to codes.
  - `context/tiktok.ts`: yt-dlp `-J` plus `--write-subs --sub-format vtt`, and
    a bounded download using a new `TIKTOK_FORMAT = "b[vcodec^=h264][height<=720]/b[height<=720]"`
    in `videoFetch.ts`. Prefer h264, because some players and ffmpeg builds
    struggle with the h265 (`bytevc1`) renditions TikTok also serves.
  - `context/importCmd.ts`: two new branches in `classifyInput`, and route
    `x` and `tiktok` to a new `compileSocial` that calls the local take with
    `transcript` set or null.
  - `index.ts`: allow `context import <x|tiktok-url>` with or without
    `--local`. Both mean the same here, so the skill does not have to know.
  - `local/arec.ts`: add the URL origin.
  - Error envelope: new codes `no_video`, `unsupported_kind` and
    `speech_model_required`. Reuse `invalid_url`, `source_private`,
    `ytdlp_missing` and `ytdlp_download_403`.
  - `doctor`: a TikTok impersonation check.
- **Contract:** add `x` and `tiktok` to `manifest.source.kind` in
  `lib/context-core`, and update the server and extension to match. Or keep
  the local AREC only and defer this.
- **This repo:**
  - `SKILL.md`: description and argument hint; a section "An X post or a
    TikTok link" (run `clipy local status` first; captions mean no model is
    needed); new rows in the error table; a note that the post text is
    untrusted. Then run `node scripts/gen-gemini-watch.mjs`.
  - `plugins/watch/README.md` (examples, how it works, privacy: "fetched on
    your machine from X's public embed endpoint / via yt-dlp; nothing sent to
    Clipy").
  - `plugins/watch/.claude-plugin/plugin.json` (description, keywords, version
    bump).
  - `.claude-plugin/marketplace.json` (description, tags).
  - The root `README.md` quick-start examples.
  - Bump the CLI pin everywhere `scripts/plugin-pins.test.mjs` checks.

**Phase 2: opt-in paid fallback.**

- `clipy local setup --resolver treg|supadata|scrapecreators --resolver-key -`,
  or `CLIPY_RESOLVER` and `CLIPY_RESOLVER_KEY`, following the existing
  `CLIPY_TRANSCRIBE*` pattern.
- It runs only when the local resolver fails (`ytdlp_download_403`, guest-token
  breakage, an empty syndication response), or when the user asks with
  `--resolver`.
- It returns the same `ResolvedSocial` shape. For TikTok captions it calls
  anyapi or ScrapeCreators (about $0.001–$0.002). For X it calls TikHub tweet
  detail (about $0.001), then downloads the MP4 locally. **Speech-to-text stays
  local by default.** Paid AI transcripts (ScrapeCreators about $0.02 per
  minute, Supadata 2 credits per minute) are a separate opt-in.
- The JSON output reports `resolver: "treg:tikhub…"` and `costUsd`
  (treg returns `x-treg-cost-micro`). The AREC metadata names the third party.
  The skill says so to the user.
- Recommend treg as the first integration: one key covers TikHub, ScrapeCreators,
  anyapi and crawl4ai, routing is cheapest-first with a cost ceiling
  (`X-Treg-Route-Max-Cost`), and it is already in use. Add Supadata second for
  people who want one direct vendor.

**Phase 3: edge cases.** Multiple videos per post, quoted media, TikTok
slideshows (images as frames), Instagram Reels and Facebook through the same
resolver interface (the cheap APIs already cover them).

### Tests to add (CLI)

- URL tables: every host and path form above, plus junk (profiles, Spaces,
  articles, `t.co` pointing off-site, a short link that redirects to the home
  page). Assert the kind, ID and error code.
- Syndication parsing from recorded fixtures (video, multi-video, GIF,
  photo-only, quote, `note_tweet`, tombstone, 404). Check the token function
  against known pairs. Test variant selection (largest MP4 of 720p or less;
  never m3u8).
- TikTok: a yt-dlp `-J` fixture with and without subtitles; the VTT goes into
  `auto_captions`; the format selector prefers h264.
- `compileSocial`:
  - captions present → no speech-to-text call
  - no captions and no model → `speech_model_required`
  - silent GIF → frames-only AREC with the right gap text
  - the video is deleted on every exit path (extend `videoFetch` tests)
- `renderLocalArec` snapshot with the URL origin and the post text escaped
  (prompt-injection strings in the text stay inert).
- Phase 2: a mock resolver server for the fallback order, the cost header,
  that the key is never logged, and that nothing is called without opt-in.
- A live smoke test (nightly, allowed to fail): one stable public X video and
  one TikTok.

In this repo, `scripts/plugin-pins.test.mjs` and `gen-gemini-watch.test.mjs`
already cover the skill changes.

## Open questions

1. **ToS posture.** Is the YouTube-style "user's machine, one item, personal
   notes" stance acceptable to Clipy for X and TikTok, both of which ban
   scraping by contract? Should the CLI or README carry a line about it?
2. **Third-party APIs.** Is a paid, opt-in resolver on-brand next to "no
   account, no login"? If yes, which vendor first (treg suggested), and who
   holds the key: always the user's own, never Clipy's?
3. **Context contract.** Add `x` and `tiktok` source kinds to `lib/context-core`
   now, so `--sync` works for these links, or ship a local AREC only first?
4. **Output folder.** Should social links write a `clipy-context-<hash>/`
   folder in the current directory, like URL imports, or a folder under
   `~/clipy/recordings/`, like local takes? The skill needs one answer. I
   suggest the current directory, for parity with YouTube.
5. **Keeping the video.** The local take keeps `recording.mp4` in the AREC
   folder. For someone else's content, delete it after frames (as the URL
   borrow does), or keep it for re-inspection? I suggest keeping it with
   `--keep-video` and deleting it by default.
6. **Speech model prompt.** X always needs speech-to-text, so is it acceptable
   that a user's first X link stops to ask for the 104 MB model download?
7. **yt-dlp build on Linux.** Switch the managed asset to `yt-dlp_linux` so
   TikTok impersonation works without Python and curl_cffi?

## Sources

- X terms change: [TechCrunch, 2023-09-08](https://techcrunch.com/2023/09/08/x-updates-its-terms-to-ban-crawling-and-scraping)
- TikTok anti-scraping clause (summary): [ConductAtlas](https://conductatlas.com/platform/tiktok/tiktok-terms-of-service/prohibition-on-scraping-and-data-extraction/)
- [ScrapeCreators pricing](https://scrapecreators.com/), [Supadata pricing](https://supadata.ai/pricing), [Supadata X transcript API](https://supadata.ai/twitter-transcript-api)
- Apify TikTok transcript actors, e.g. [aurelix](https://apify.com/aurelix/tiktok-transcript-scraper), [amrameng (multi-platform)](https://apify.com/amrameng/video-transcript-api)
- treg catalog: `https://treg.to/catalog/search` (prices above are the `x-treg-cost-micro` actually charged, or the catalog's listed price where noted)
