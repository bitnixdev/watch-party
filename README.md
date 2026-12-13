# Watch Party

**Status: milestone 2 local demo.** Adaptive delivery and touch layouts are implemented; real phone/tablet and Safari Private Browsing checks are still pending. One loopback-only room, one synthetic fixture, no authentication or deployment. See the [design](docs/design.md) for planned behavior.

## Run the two-browser demo

From a writable directory in this checkout, run `nix run .`, or use the development shell:

```sh
nix develop
bun install --frozen-lockfile
cargo run
```

Use Cargo here because the build script invokes FFmpeg and Bun and reads the shell's font path, which Blaze's sandboxed build script does not provide. The first build generates a 60-second synthetic HLS fixture at 25 fps with a timecode and one tick per second. It embeds aligned four-second H.264 fragments from 144p to 1080p and a separate AAC track. No external media, CDN or separate web server is needed. The Nix package supplies hls.js without a separate Bun install.

1. Open **http://127.0.0.1:3781/** in two independent windows (e.g. normal and private Chrome). Use the exact origin printed at startup (override the port with `WATCH_PORT`, or set it to `0` for an ephemeral port). Do not expose or proxy the demo.
2. The room starts with one test clip. Add a couple more from either window and move them in the queue. Each number identifies a separate occurrence of the same fixture. No media URL is attached in the lobby.
3. Check the data estimate and click **Join playback** in the first window, then **Play**. Join from the second a few seconds later. Compare the timecodes side by side. Audio starts muted; **Unmute** is local. Either joined viewer can pause, scrub, skip or remove the current entry. At the end of the last clip playback stops.
4. Try leaving and rejoining. The last viewer leaving pauses the room. Stop and restart in the same directory to restore the queue and position paused (checkpoints every two seconds during playback). Room data lives under `.watch-party/`; use another working directory with the built binary for a fresh room.

Bluth and bluth_ui render the page. TypeScript uses native HLS in Safari and loads hls.js on demand for Media Source playback. The default ceiling is 240p. Select audio only, a video ceiling or explicitly uncapped Auto. Change it during playback without sending a room command. The server issues a filtered master for each connection and selection, rejects stale versions and disallowed tracks, and never serves a public unfiltered directory. This is **not authentication**.

Estimates use encoded sizes including audio, not the planning bitrates below. The counter shows HLS response body bytes served on this WebSocket connection, including playlists, ranges and retries, refreshed on clock pings. It resets on reconnect and excludes scripts, network overhead and other traffic. Canceled requests may count bytes handed to HTTP but not received. Native players can buffer more than hls.js. Neither figure is a billing guarantee.

The demo uses same-origin WebSocket commands and full snapshots with one SQLite WAL writer. The server clock advances the queue. Slow actions show a pending state. The browser retries unacknowledged operations after three seconds or on reconnect with the **same ID and arguments**. The writer persists success or rejection, so late retries cannot repeat an edit or make an earlier rejection succeed. An intentional new Add after confirmation creates another occurrence. Ingest and private sharing are **not** implemented yet.

### Checks

In `nix develop` after `bun install --frozen-lockfile`:

```sh
cargo test                       # simulated clock, queue, persistence and retries
bun test                         # clock estimation and rate correction
bunx tsc --strict --noEmit --skipLibCheck --target esnext --types bun web/*.ts tests/*.ts
cargo build
bun tests/demo.ts                # installed Chrome
bun tests/latency.ts             # Chrome, 500 ms simulated round trip
bun tests/delivery.ts            # Chrome and Playwright WebKit on macOS with native HLS
```

Each browser check starts its own temporary room on an ephemeral loopback port. The demo checks the media gate, concurrent edits, late join, a simulated stall, pause, seek, skip, advancement and restart. It compares presented frame timestamps against expected display times on the same machine and requires <250 ms absolute drift after settling. The latency check repeats clicks, loses an acknowledgment and disconnects after commit. The delivery check pairs throttled Chrome with WebKit in isolated touch contexts, checks the actual requested tracks, switches to audio and back, and exercises unavailable storage. These are not real WAN or physical device results.
