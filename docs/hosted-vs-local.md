# Hosted Clipy vs Clipy Local

## Purpose

This document records the Windows local-capture testing performed while investigating the differences between Hosted Clipy and Clipy Local.

## Test environment

- Operating system: Windows
- Local Clipy CLI: 0.21.0
- FFmpeg: 9.1
- Local speech engine: sherpa-onnx-node 2.0.1
- Transcription model: english-fast

## Clipy Local findings

- Local configuration and speech engine passed `clipy local status`.
- FFmpeg desktop capture initially failed because `-thread_queue_size` was rejected for the Windows `gdigrab` input.
- Removing that option from the `gdigrab` arguments allowed the capture fallback to produce an MP4 recording.
- The capture reported that `ddagrab` was unavailable and fell back to `gdigrab`.
- Pointer-position recording also produced a warning.

## Hosted Clipy findings

Hosted Clipy access was not completed because the available flow requested sign-in and payment. No hosted recording was obtained.

## Comparison status

A complete comparison cannot yet be made.

| Requirement | Status |
|---|---|
| Local capture smoke test | Completed |
| Hosted capture of the same bug | Blocked |
| Matching AREC recordings | Not completed |
| Same AI prompt on both recordings | Not completed |
| AI output comparison | Not completed |

## Conclusion

The local Windows capture fallback was tested successfully at the MP4 level. This is not a completed Hosted Clipy versus Clipy Local comparison. Hosted access and matching AREC recordings are still required before drawing conclusions about differences in the two products.
