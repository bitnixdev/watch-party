# Development

From the repository root, enter the Nix shell and install the pinned browser dependencies:

```sh
nix develop
bun install --frozen-lockfile
cargo run -- demo
```

The nix-chips shell provides the stable Rust toolchain. Use Cargo for development; the browser tests below use its debug binary.

The build script uses Bun, FFmpeg and the font supplied by the shell to embed the client and generate a 60-second test clip with a visible timecode. The demo needs no external media or separate web server.

## Checks

In `nix develop` after `bun install --frozen-lockfile`:

```sh
nix eval --impure --file tests/module.nix  # NixOS settings, aliases and package override
cargo test                       # simulated clock, queue, persistence and retries
bun test                         # clock estimation and rate correction
bunx tsc --strict --noEmit --skipLibCheck --target esnext --types bun web/*.ts tests/*.ts
cargo build
bun tests/private.ts             # temporary TLS proxy, Chrome, admission, capacity and revocation
bun tests/demo.ts                # installed Chrome
bun tests/drawing.ts             # two Chrome viewers, cursor and ink lifetime across viewports
bun tests/latency.ts             # Chrome, 500 ms simulated round trip
bun tests/delivery.ts            # Chrome and Playwright WebKit on macOS with native HLS
bun tests/windows.ts             # 3-minute 29.97 fps video, cold seeks, timestamp continuity (WEBKIT=1 for Safari engine)
bun tests/uploads.ts             # Chrome, mixed drops, upload progress, deduplication and audio playback
bun tests/ingest.ts              # Chrome, generated local clips, reuse, repair and previews
bun tests/provider.ts            # Chrome, offline downloader stub and interrupted acquisition
```

Each browser check starts its own temporary room on an ephemeral loopback port. The demo checks the media gate, concurrent edits, late join, a simulated stall, pause, seek, skip, advancement and restart. It compares presented frame timestamps against expected display times on the same machine and requires <250 ms absolute drift after settling. The latency check repeats clicks, loses an acknowledgment and disconnects after commit. The delivery check pairs throttled Chrome with WebKit in isolated touch contexts, checks the actual requested tracks, switches to audio and back, and exercises unavailable storage. These are not real WAN or physical device results.

## Playback diagnostics

Estimates use encoded sizes including audio, not the planning bitrates in the [design](design.md#metered-playback). The server counts HLS response body bytes per WebSocket connection, including playlists, ranges and retries, refreshed on clock pings. It resets on reconnect and excludes scripts, network overhead and other traffic. Canceled requests may count bytes handed to HTTP but not received. Native players can buffer more than hls.js. Neither figure is a billing guarantee.

The demo uses same-origin WebSocket commands and full snapshots with one SQLite WAL writer. The server clock advances the queue. Slow actions show a pending state. The browser retries unacknowledged operations after three seconds or on reconnect with the **same ID and arguments**. The writer persists success or rejection, so late retries cannot repeat an edit or make an earlier rejection succeed. An intentional new Add after confirmation creates another occurrence.
