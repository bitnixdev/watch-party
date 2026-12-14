# Watch Party

Watch videos together in a private browser room. Everyone can edit the queue, play, pause, seek and skip. Each viewer can set their own data limit, so one person can listen in audio-only mode while another watches in HD.

The server keeps the room on a shared clock. Play starts the clock immediately. A viewer who buffers catches up locally without pausing anyone else. Rejoining takes you to the current position.

## Try it locally

With [Nix](https://nixos.org/download/) and flakes enabled, run this in a writable directory:

```sh
nix run github:bitnixdev/watch-party -- demo
```

From a checkout, use `nix run . -- demo`. The first build generates a timestamped test video. You don't need to supply any media.

1. Open [http://127.0.0.1:3781/](http://127.0.0.1:3781/) in two browser windows. If you set `WATCH_PORT`, use the address printed at startup. Enter a display name when prompted.
2. In one window, click **Play** to start the room.
3. Click **Play** in the other window a few seconds later to catch up with sound. Compare the timecodes, seek in either window, or change quality in just one.

On phones in landscape, video quality, **Play/Pause**, sound, drawing and viewer count stay on the right. Tap the arrow at the bottom to show or hide the timeline and other controls. The video stays centered in the remaining space.

On taller screens the controls sit below the video and dim during playback. On touchscreens, they hide after a few seconds if the video can fill the screen height. Tap the video to bring them back. Pausing from either device also restores them.

Use the speaker to toggle sound, or adjust the volume slider on desktop. Toggle the **Playlist** pane from the controls, or press Escape to hide it.

Tap **Fullscreen** to hide the browser controls. Tap it again to return. On iPhones that only support fullscreen video, start playback first, then tap **Fullscreen**. The native player’s controls don’t change playback for the room. Use its close button to return to the shared controls and drawings.

Press **Space** to play or pause. **,** and **.** pause the room and step backward or forward by roughly one frame (using the average rate for variable-rate video). Select a playlist item before joining, or use **Play** on any item after joining to start it for everyone without reordering. Scrubbing shows thumbnails automatically when available in video mode.

Click the **viewer count** to edit your name or see viewer stats. Open the quality menu for estimated data usage per hour. Everyone in the room can see active viewers’ latest latency (round trip to the server) and playback lag (milliseconds behind the room clock, or marked “ahead”). A dash means no current measurement.

Your browser remembers your name and ink color. Turn on **Draw** to share a colored cursor over the video. Drag the palette by its grip to move it. Opening **Playlist** closes **Draw**, and vice versa. Drag with a mouse, pen or finger to draw. Marks fade after about two seconds unless **Keep ink** is on when you draw. Kept lines survive reconnects and late joins, not a clip change or server restart. The room keeps the latest 4,096 line segments in memory. **Clear mine** removes just your own ink. **Clear all** erases everyone's marks.

The last viewer leaving pauses the room. Restarting from the same directory restores the queue and position paused. State and cached media live in `.watch-party/`.

**The demo has no authentication and runs media tools without a sandbox.** Use trusted files only. Keep it on loopback and never put it behind a reverse proxy.

## Add your own videos

The server fetches provider artwork on demand for acquired playlist entries and caches a small JPEG locally. For library videos or missing artwork it extracts a frame instead. Viewers load thumbnails from the room, never from the provider.

Under **Add to playlist**, paste an HTTPS link to a public post on YouTube, X/Twitter, TikTok, Instagram, Reddit or another [supported site](docs/operations.md#public-video-links). Choose **Fetch** to preview the title, creator and duration when available, then **Add to playlist** to start downloading. Editing the link clears the preview. Watch Party uses yt-dlp without account cookies. Use videos you have permission to download. To add local files instead, point the server at a library:

```sh
WATCH_LIBRARY=/absolute/path/to/videos nix run github:bitnixdev/watch-party -- demo
```

Keep the working directory outside the library. At startup, Watch Party lists MP4, M4V, MOV, MKV, WebM and AVI files directly inside the approved directory. It ignores symlinks and subdirectories.

JPEG, PNG and WebP stills play as 10-second slides. Pause to keep a photo on screen. For public X/Twitter photo posts, paste the post link for the first photo or a link ending in `/photo/2`, for example, to select another. Mixed posts default to video. Photo imports depend on X’s public embed service; if unavailable, upload the image instead.

Drop one or more image, video or audio files anywhere in the room, or choose **Upload** in the playlist. Files upload in order. Tap **Cancel** to stop a transfer, then **Resume** to continue from the last completed 4 MiB chunk. Before the first chunk completes, tap **Retry**. Keep the tab open: unfinished uploads expire after an hour of inactivity or a server restart. Each successful upload adds a playlist entry. Identical files share the original title, stored file and prepared media, even under different filenames. The server accepts up to 16 GiB per file; a proxy may impose a smaller limit.

Open **Library** to search local videos by title and click **Add**. Open **Recently removed** to search the removal history, newest first, and click **Restore** to append a video to the queue. Neither dialog changes the link you’re typing.

For supported remote videos, playback can start from the first usable portion while the server finishes downloading. Seeking is limited to that portion until the full timeline loads. Otherwise, videos longer than 16 seconds become playable once the server has downloaded or copied and probed the original. FFmpeg encodes only the windows requested by viewers, keeping the source cadence. Viewers share cached segments. Longer seeks show the destination, elapsed wait and current stage. Encoding percentages measure FFmpeg’s progress through the requested audio or video window, not the remaining download or buffering time. Short clips are still prepared in the background. Playback defaults to **Auto** (adaptive, uncapped) or 240p if the browser signals Data Saver. HLS adapts to throughput, not your data allowance. Media can download immediately on opening the player. A saved limit or audio-only choice takes priority.

The library is read-only. Watch Party stores a private copy of each queued source and reuses prepared media. **Removing a queue entry does not reclaim disk space.** Automatic eviction is not implemented.

## Share a private room

Use a fresh state directory and the private service, not the demo. The [deployment guide](docs/operations.md) covers the NixOS module, HTTPS proxy, worker isolation, invitations and session revocation. On NixOS, run `sudo watch-party-admin` to get an invite that works until revoked or rotated. The invite opens the player directly. The invite remains in your browser address bar, so you can copy the link to invite others. Anyone with the link can enter. Browser sessions last 30 days; reuse the same link to return.

Before deploying, verify sandboxing and network restrictions on your host. Live provider access and playback on physical mobile devices have not been verified.

## Development

Watch Party uses Rust, Axum, Tokio and SQLite. Bluth renders the room, queue, source choices and data limits in Rust. The TypeScript client handles browser events, canvas drawing and playback synchronization. It uses native HLS where available and loads hls.js on demand otherwise.

- [Build and run the tests](docs/development.md)
- [Design, playback protocol and acceptance criteria](docs/design.md)
