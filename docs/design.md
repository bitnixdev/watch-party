# Watch Party design and acceptance criteria

This document describes the intended behavior, including work that is not yet implemented. See the [README](../README.md) for current capabilities and limitations.

## Product decisions

Two people open one private link, add a few videos and watch together. One might be on fiber and the other on an intermittent metered connection. Both see the same content at the same position, not necessarily at the same resolution. The person on a data plan must be able to choose a limit **before any media downloads**.

These decisions are settled:

- One persistent room. No room directory, multi-room abstraction or host election.
- Every admitted participant can play, pause, seek, skip, add, remove and reorder. The queue is always collaborative. No host-only transport or queue mode.
- Wait for a struggling participant after a short grace period. Correct modest drift locally by speeding up or slowing down, not repeated jumps.
- Ingest permitted public video links and local files. Fetch the best available video up to 1080p plus best suitable audio on the server. Viewer preferences never reduce source quality for others. No embedded YouTube players or independent ad timelines.
- Standalone Rust application. Serve a browser client; no viewer installation. The queue is primary. Looping is optional for testing, not the delivery model.
- Removing an entry is not deleting media. Re-adding should reuse expensive work. Thumbnails and high resolutions never gate playback.

The timings, bitrates, tools and storage thresholds below are proposed defaults to measure and tune, not additional product decisions.

## Architecture

```text
browser  ── HTTPS commands / WebSocket events ── Rust room coordinator ── SQLite
   │                                                    │
   └── authenticated HLS + previews ── artifact store ◀── background workers
                                                         ▲
                                       local files / server-side yt-dlp fetch
```

Use Rust (Tokio and Axum) for the service, coordinator and worker orchestration. Start with one process, SQLite in WAL mode and bounded subprocess workers. Use a small TypeScript browser client with HTML video, hls.js where supported and native HLS fallback for Safari. No separate broker, WebRTC relay or always-running live encoder. Serve the same prepared media to all clients with separate quality choices. Keep high-volume segment delivery off the coordinator's event loop.

Provide a Nix flake with a dev shell, package and NixOS module. Write project code and tooling in Rust or TypeScript, not Python. Invoke packaged tools such as yt-dlp, ffprobe and FFmpeg as external commands, never shell-interpolate user input. Keep provider details behind a source adapter. Use synthetic or authorized local fixtures for repeatable tests, not a live YouTube dependency.

## Room contract

### Authoritative time and commands

Persist the ordered queue, current entry, playback generation, desired playing/paused state, position and increasing room revision. One serialized writer commits each accepted mutation before broadcasting it. Return a full snapshot on join, reconnect or missed revisions; clients ignore older events. Keep high-frequency presence, clock and buffer telemetry out of the durable revision stream.

- Each queue occurrence has its own ID, even for the same asset. Address moves by entry and neighbor IDs, not stale indices. Resolve concurrent changes in server order. Reject invalid targets with a fresh snapshot.
- Expect multi-continent latency. Reflect play/pause intent immediately, coalesce repeated toggles while awaiting acknowledgment, and report failures without flashing confirmation messages. Each user intent carries a unique operation ID. Retry the same ID and payload on a lost acknowledgment; repeated delivery must preserve the original outcome, even across reconnects and service restarts. Use explicit `play` and `pause`, never `toggle`. Guard transport operations with the expected entry and generation so stale seeks, readiness reports and end events cannot affect a later playback. Increment generation on seek, skip, replay or item change. Do not reject a pause merely because another user appended a video.
- A playing snapshot anchors media position to a server monotonic timestamp. Estimate server time with periodic WebSocket ping/echo midpoint samples, favoring low RTT. Target = anchored position + elapsed server time while actually playing, clamped to duration. Freeze the anchor when paused or waiting. Do not compare client wall clocks or persist monotonic timestamps across restarts.
- Checkpoint position periodically and on transitions. On service restart restore the queue and last checkpoint **paused**. Pause when the last active viewer leaves. Rejoining takes the current snapshot, not a replay of old controls.
- One server transition advances at end of media. Duplicate `ended` reports cannot skip two items. Play the next entry in order when playable; show a waiting reason otherwise. Show failures with retry, remove and skip; don't silently reorder. Stop at queue end. Removing the current entry advances once, preserving play intent if there is a successor.

### Synchronization and buffering

Separate **user intent** from **temporary holds**. A manual pause during buffering must survive all subsequent ready events. A seek during a hold invalidates old readiness and starts a new readiness check at the requested position.

1. Open the player directly. Apply the saved data setting or wait for a selection before requesting media. Start muted and provide a Play fallback if autoplay is blocked. Only joined, active playback clients participate in the barrier. A lobby tab, blocked autoplay or a disconnected browser must not freeze the room.
2. Report media position, buffered seconds ahead, readiness and stalls approximately once a second and immediately on transitions. Distinguish network stalls from deliberate pauses, seeks and quality switches.
3. While playing, ignore drift under ~100 ms. For 100 ms–1.5 s drift, apply a local rate near `clamp(1 + 0.08 × (target − actual), 0.95, 1.05)` with pitch preservation where available. Behind speeds up; ahead slows down. Return to 1× when aligned. Avoid acceleration when nearly out of buffer. For larger drift, explicit seeks or reconnects, seek once to the target and wait for readiness. Suppress corrective seeks until the prior seek settles.
4. Let a short stall recover for ~2 seconds while the client adapts downward. If it persists, freeze shared playback at the coordinator's target. Show who is buffering. Clients align and buffer at that frozen position without advancing. Avoid a deadlock: `ready` means able to resume there, not already playing.
5. When all active clients have ~3 seconds buffered (or the remaining tail), schedule a common near-future resume if play is still requested. Use hysteresis to prevent rapid stop/start. Expire missing heartbeats after ~10 seconds. For a still-connected but indefinitely stuck viewer, offer **Leave playback** locally and **Continue without waiting** to the group; allow rejoining at the current position.

Local volume, mute, subtitles, fullscreen, picture-in-picture, quality and temporary rate corrections never become shared commands. Programmatic `pause`, `play` and `seeked` events must not echo as new user actions. Scrubbing previews locally; commit one shared seek on release.

## Metered playback

Offer a visible selector with estimated usage per hour and for the remaining duration. Remember the choice locally when possible; handle unavailable storage and fresh Safari private windows. Default to a conservative selection on first visit, not an automatic HD download. Auto without a ceiling is an explicit choice.

| Mode | Approx. total kb/s including audio | Decimal MB/hour |
| --- | ---: | ---: |
| Audio only | 48 | 22 |
| Extreme saver · 144p | 120 | 54 |
| Data saver · 240p | 250 | 113 |
| Low · 360p | 450 | 203 |
| Standard · 480p | 850 | 383 |
| HD · 720p | 1800 | 810 |
| Full HD · 1080p | 4000 | 1800 |

- A selection is a **ceiling**, not a fixed quality. Adapt down and recover only within it. Offer audio-only without losing the room position. Never silently exceed the cap when a rendition isn't ready; offer a lower option or wait. No upscaling. Consider reduced frame rates at the lowest rates.
- Generate per-policy HLS master playlists exposing only eligible renditions, including on native Safari. Enforce on the server rather than relying on player controls. On a cap change cancel obsolete loads where possible, swap the playlist at the shared position and avoid sending room commands. Do not mix up users' playlists in caches.
- Measure actual encoded sizes including audio. Bitrates are planning estimates, not billing guarantees: VBR peaks, seeks, retries, previews and protocol overhead matter. Count delivered media bytes per session server-side where browser metrics are incomplete. Label estimates and the limits of measurement honestly.
- No viewer-side prefetch of upcoming items. Keep forward buffers modest where controllable. Lazy-load previews for the visible time range only, automatically while scrubbing video. Server-side fetching and encoding may run ahead independently.

## Ingest and preparation

A queue append returns immediately with a stable entry and provisional title. Resolve metadata asynchronously. Show title, duration, preparation stage, playable qualities, progress when known and actionable failures. Browsing and transport must remain responsive during downloads, encoding and thumbnail work.

1. **Resolve:** accept individual public video URLs from supported sites or opaque local library IDs. Normalize provider video IDs and look up cached media before fetching. No arbitrary URL fetcher, playlist expansion, DRM bypass or arbitrary filesystem paths in v1. Local inputs are read-only. Detect changed local files, don't trust a path as immutable identity.
2. **Acquire:** coalesce simultaneous requests for the same source. Download best video at or below 1080p and appropriate audio, merging without unnecessary conversion. Preserve the acquired original. Probe duration, tracks, timestamps, codecs and dimensions. If no compatible source exists, report why. Start from completed downloads initially; overlap ingest and preparation only where the format safely supports it.
3. **Prepare:** output HLS VOD with aligned fragmented MP4 segments, initially H.264 + AAC, separate audio, ~4-second segments with keyframes on common boundaries. Normalize time origins so switching quality, seeking and audio-only stay aligned. Remux compatible tracks only when codec, timing, keyframes and bitrate fit. Benchmark hardware encoding against software encoding for low bitrate quality; retain a CPU fallback.
4. **Publish:** atomically expose validated files and manifests. `Playable` means at least one rendition with audio can play; `Ready` means planned jobs are complete. Distinguish availability per viewer cap. Initially publish complete seekable renditions independently, low quality first. Never advertise missing segments. Progressive partial playback is a later optimization: publish only available ranges, prioritize sought regions where possible and expose pending seeks honestly.
5. **Preview:** generate ~160×90 frames every 5 seconds in small WebP/JPEG spritesheets indexed by WebVTT `xywh` cues. Reuse compatible source storyboards when possible. Prefer cheap sampled frames or a low-res rendition. Publish sheets incrementally; missing previews fall back to timestamps. No thumbnail dependency in playback readiness or seek handling.

Use durable idempotent jobs, bounded CPU/GPU/download concurrency, progress events, leases, retry backoff and recovery of interrupted work. Prioritize current viewer needs and seeks, next entry's playable baseline, then remaining queue items and optional qualities. Run previews opportunistically with bounded resources so they appear early without delaying playback. Reprioritize on reorder. Cancel unneeded speculative work without discarding valid results or disrupting another reference. Leave headroom for other services on shared hosts.

## Persistence and retention

Keep these identities separate:

- **Queue entry:** one occurrence, order and playback history. Removal is reversible through recent history or a fresh add.
- **Asset:** stable metadata and provider aliases resolving to a source version.
- **Source version:** immutable content digest and location (managed download or read-only library reference).
- **Artifact:** source digest + kind + versioned recipe digest (codec, bitrate, dimensions, segment timing, thumbnail settings as applicable). Change only the affected recipe. Track size, validation, last use, pin and recreation cost.
- **Job:** unique active work for a source or artifact key, independent of queue occurrence.

Store SQLite state separately from managed source, artifact and temporary directories. Write temporary outputs on the destination filesystem and publish atomically. Reconcile missing files and interrupted writes on startup. Re-adding a cached video should not wait for a remote metadata refresh. Rebuild only missing or invalid outputs.

**Queue removal never deletes files.** Keep metadata and history by default. Prefer pressure-based cleanup over age-only expiry. Initial policy: protect managed originals for 90 days after use and renditions for 60; retain tiny previews and subtitles preferentially. Use configurable high/low watermarks on a dedicated cache budget and a filesystem free-space reserve. Evict cold, large, cheap-to-recreate outputs first. Never evict pinned, queued, playing, leased or in-progress data, or delete external library files. Recheck references before deletion. If no safe space is available, pause ingest and explain instead of silently violating retention. Provide a dry-run reclamation report before enabling automatic cleanup.

## Privacy and deployment boundary

Private does not mean public write access. Use revocable high-entropy invitations exchanged for secure, HttpOnly, same-site sessions over HTTPS. Avoid secrets in logs, referrers or media URLs. Authenticate HTTP, WebSockets, manifests, ranges, segments and previews; validate request origins and protect mutations against CSRF. All admitted users are peers; administration (invite rotation, storage policy) is outside room controls.

Run workers unprivileged, isolate network fetches from internal services and metadata endpoints, constrain redirects and subprocess resource use, and restrict library selection to approved roots. Don't expose raw local paths or downloader credentials. Treat fetched metadata as untrusted text.

## Implementation order and acceptance checks

### 1. First vertical slice — two browsers, one local fixture

Scaffold the flake, Rust service, SQLite schema and minimal browser client. Use a short synthetic timestamped fixture prepared by FFmpeg; no external services. Bind to loopback until authentication exists. Implement the room clock as a deterministic state machine with simulated time tests. Connect two independent browser sessions to the same room. Include a minimal quality gate before loading media.

- Either client can enqueue, reorder, play, pause, seek and skip. A late join lands at the current position. Concurrent edits, duplicate commands and duplicate end notifications cannot corrupt order or double-advance.
- Test brief stalls, sustained stalls, rate correction in both directions, manual pause during a hold, seek during a hold, disconnect and rejoin. After settling on a healthy network aim for <250 ms observed drift; measure with the timestamped fixture.
- Restart restores the queue and position paused. No media request before join. Document how to run the two-client demo and tests.

### 2. Adaptive delivery, data limits and phone/tablet support

Produce audio-only and at least two aligned video variants, then expand the ladder. Test a fast client and a throttled client together. Inspect network requests in Safari (including Private Browsing) and an hls.js browser: no over-cap variants, no video in audio-only mode, no next-item downloads, and no transport echo on quality changes. Compare byte counts against estimates.

Test on real phones and tablets in Safari on iOS/iPadOS and Chrome on Android. In portrait and landscape, verify that viewers can choose a data limit before any media loads, join playback, scrub and manage the queue by touch. Check that backgrounding or locking a device does not leave the group waiting indefinitely and that returning viewers can rejoin at the current position.

### 3. Durable ingestion, cache and previews

Add local library selection, anonymous yt-dlp acquisition, worker scheduling, progressive rendition availability, seeking sprites and recent history. Test duplicate URLs, remove/re-add, restart mid-encode, bad inputs, missing artifacts, recipe changes and storage pressure. Verify cached re-add performs no unnecessary download or encode. Confirm a failed thumbnail worker never blocks a seek.

### 4. Private sharing and deployment

Implement invitations, revocation, authorization and worker isolation before exposing the service. Test unauthorized access to every media route and WebSocket, session revocation, slow clients and resource contention. Package the NixOS module, benchmark on representative hardware before deployment. Optional repeat-one/repeat-queue can use the same generation transitions as normal advancement.
