# Watch Party

**Status: milestone 1 local demo.** One loopback-only room, one synthetic fixture, no authentication or deployment. See the [design](docs/design.md) for planned behavior.

## Run the two-browser demo

From a writable directory in this checkout, run `nix run .`, or use the development shell:

```sh
nix develop
cargo run
```

Use Cargo here because the build script invokes FFmpeg and Bun and reads the shell's font path, which Blaze's sandboxed build script does not provide. The build generates and embeds a 60-second 240p H.264/AAC MP4 with a 25 fps timecode and one tick per second. No media download, separate web server or client package install is needed to run it.

1. Open **http://127.0.0.1:3781/** in two independent windows (e.g. normal and private Chrome). Use this exact origin. Do not expose or proxy the demo.
2. The room starts with one test clip. Add a couple more from either window and move them in the queue. Each number identifies a separate occurrence of the same fixture. No media URL is attached in the lobby.
3. Check the data estimate and click **Join playback** in the first window, then **Play**. Join from the second a few seconds later. Compare the timecodes side by side. Audio starts muted; **Unmute** is local. Either joined viewer can pause, scrub, skip or remove the current entry. At the end of the last clip playback stops.
4. Try leaving and rejoining. The last viewer leaving pauses the room. Stop and restart in the same directory to restore the queue and position paused (checkpoints every two seconds during playback). Room data lives under `.watch-party/`; use another working directory with the built binary for a fresh room.

Bluth and bluth_ui render the page; TypeScript drives HTML video and the shared controls. The demo uses same-origin WebSocket commands and full snapshots with a single SQLite WAL writer. The server clock, not browser end events, advances the queue. Byte-range delivery uses one file. The sole data option is 240p; estimates use actual file size and average rate, excluding retries and overhead. Browsers may buffer the entire current fixture. Adaptive HLS, additional caps, ingest and private sharing are **not** implemented yet.

### Checks

In `nix develop`:

```sh
cargo test                       # simulated clock, queue, persistence and retries
bun test                         # clock estimation and rate correction
bun install --frozen-lockfile    # development checks only
bunx tsc --strict --noEmit --skipLibCheck --target esnext --types bun web/*.ts tests/demo.ts
cargo build
bun tests/demo.ts                # installed Chrome required; stop the demo first
```

The browser check runs a temporary room on the same port with two isolated Chrome contexts. It checks the media gate, concurrent edits, late join, a simulated decoder stall, pause, seek, skip, automatic advancement and restart. It compares presented frame timestamps against their expected display times on the same machine and requires <250 ms absolute drift after settling. This is a local check, not a WAN or Safari result.
