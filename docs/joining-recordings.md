# Joining recordings into one AREC

`node scripts/join-arecs.mjs` locally joins **already processed Clipy recording folders**. It keeps each source AREC as a labeled section, preserves the source's own recording-clock timestamps, transcript, key moments and screenshot links, and writes a `recordings.json` order manifest beside the output assets.

```sh
node scripts/join-arecs.mjs ./my-task/ --output ./recording.arec
```

The input folder should contain one subfolder per recording, each with its own `recording.arec` and linked assets. The source folder is only read; the joiner writes a new AREC and a matching `recording.assets/` directory next to it. It refuses to overwrite either output. Only files linked from each AREC (plus its standard metadata and status sidecars) are copied; unreferenced files are left out.

By default, sources are sorted by `metadata.json`'s `createdAtMs` or `createdAt`, falling back to the AREC file's modification time, then the folder name. To specify the complete order manually, list every immediate source-folder name once:

```sh
node scripts/join-arecs.mjs ./my-task/ --output ./recording.arec --order laptop,phone
```

Timestamps inside each source section remain relative to that recording; they are not converted into a synthetic shared clock. A source's folder name is its label, so use names such as `laptop` and `phone`.

This prototype joins Clipy recordings that already have ARECs. It does **not** transcribe or analyze raw phone videos; import those recordings individually first, then place their completed Clipy recording folders under the task folder. The current repository does not contain the published `@clipy/cli` source, so this utility is not yet exposed as `clipy context import`.

The container uses AREC 1.4 Markdown with separate recording sections. It is intended to be readable by agents, but it is a Clipy extension rather than a standardized multi-recording AREC profile; consumers that require strict validation of a single recording profile should use each source AREC from `recording.assets/recordings.json` instead.

Run the focused tests with:

```sh
node --test scripts/join-arecs.test.mjs
```
