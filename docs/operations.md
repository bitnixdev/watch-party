# Operating a private room

Use a **fresh working directory**, not the demo directory. Without the explicit `demo` command, Watch Party requires a canonical `WATCH_ORIGIN` such as `https://room.example.org`. The private service listens only on `WATCH_SOCKET` (default `.watch-party/http.sock`). The trusted TLS proxy must preserve Host and Origin, support WebSocket upgrades and ranges, and never cache responses or log request bodies or cookies. Use a dedicated origin. Never proxy the demo.

Add `inputs.watch-party.url = "github:bitnixdev/watch-party";` to your flake. The flake exports `packages.<system>.default` and `nixosModules.default`. Import the module and optionally override `services.watch-party.package` to run a different version. Example **for staging**, using existing TLS files:

```nix
{
  imports = [ inputs.watch-party.nixosModules.default ];
  services.watch-party = {
    enable = true;
    hostName = "room.example.org";
    settings = {
      # library = "/srv/videos";  # optional, read-only to watch-party
      reserveMB = 1000;
      maxClients = 32;
      maxTransfers = 24;
      # Additional application settings can go here, including nested objects.
    };
    nginx = {
      enable = true;
      certificate = "/run/ssl/room/fullchain.pem";
      key = "/run/ssl/room/key.pem";
    };
  };
}
```

`settings` is a free-form JSON object. Nix checks known fields but passes additional keys to the package unchanged. This version ignores unknown fields. Keep service wiring (`hostName`, `package`, `nginx`) outside `settings`. **Do not put secrets in settings**: the generated JSON file is in the Nix store.

The service reads the file named by `WATCH_CONFIG`. For compatibility with older configurations and packages, `library` and `reserveMB` still work directly under `services.watch-party`, and the module also sets the corresponding `WATCH_LIBRARY` and `WATCH_RESERVE_MB` environment variables. These take precedence over the file when running manually.

The module uses `/var/lib/watch-party` as its working directory and `/run/watch-party/http.sock` for nginx. It does not provision DNS, certificates or firewall rules. Leave nginx disabled until ready to serve HTTPS. Run `sudo watch-party-admin` to print a fresh invite, or `sudo watch-party-admin access` to list access. The module supplies the service account, directory and origin. Set `managedLibrary = true;` to create a curated library at `/srv/watch-party`. Existing state is bound to its configured HTTPS origin.

- `invite` prints a reusable link valid until revoked or rotated. Existing timed links keep their deadlines. Use `keep-invite ID` to make an unexpired link permanent without changing its URL. Share it privately. Its random secret stays in the URL fragment after entry, so you can share the address directly. It does not appear in HTTP request URLs or referrers, but is visible in the address bar and browser history. Entering the room creates a 30-day Secure, HttpOnly, SameSite=Strict cookie; media loads automatically with the saved limit, defaulting to Auto (240p with Data Saver). Only secret hashes are stored in `.watch-party/access.sqlite`.
- `access` lists invitation and active session IDs and expiry times. `revoke-session ID` signs out one browser; it can still redeem a valid link. **Use `revoke-invite ID` for a leaked link**: it also revokes sessions issued by that invitation. `rotate` replaces all invitations and revokes all sessions.
- New requests check the session, including every range, playlist, media segment and preview. Streams are also bound to their requesting session. WebSockets recheck on commands, state changes and a one-second timer. Revocation cannot recall bytes already delivered or in flight. Default limits include 32 room sockets, 24 concurrent media responses and a three-second WebSocket send deadline.

Private ingestion requires the Linux Nix package and working unprivileged user namespaces. Avoid unit overrides that mask paths inside `/proc`, including `ProtectKernelTunables` and `ProtectKernelLogs`: they can cause `bwrap: Can't mount proc on /proc` even with user namespaces enabled. The module instead makes sysfs read-only, denies kernel log syscalls and runs without capabilities. The service preflights Bubblewrap for configured media and never falls back to unsandboxed tools. FFprobe and FFmpeg run without networking and see the read-only Nix store, a private temporary filesystem and only the selected input and/or staging output from room storage. By default the module limits the service and workers together to two CPUs of time, 2 GiB of memory and 160 tasks. These are **shared** limits, not independent worker reservations. The local demo runs native tools; use only trusted fixtures there.

On Linux with an Intel iHD GPU at `/dev/dri/renderD128`, set `services.watch-party.intelVaapi = true;` and, for example, `services.watch-party.cpuQuota = 600;` for up to six CPUs. The private service retains a private /dev with only that render device added. Only the video encoder sandbox receives the node and its read-only PCI sysfs directory, not downloaders, probes or audio workers. Check the startup journal for `On-demand H.264: Intel VAAPI`. If the encoder probe fails the process uses software. Unsupported inputs retry with CPU decode and GPU scaling/encoding. VAAPI windows are cached separately; restart with acceleration disabled to revert.

## Tailnet-only HTTPS with Tailscale Serve

Watch Party has one persistent room per state directory. Connecting does not create a new room or grant access. On a NixOS machine already joined to your tailnet, use its full MagicDNS name as the origin. In place of the public TLS virtual host above, configure a loopback-only bridge:

```nix
{
  services.watch-party = {
    enable = true;
    hostName = "room.example-tailnet.ts.net"; # replace with your node's name
  };
  users.users.nginx.extraGroups = [ "watch-party" ];
  services.nginx.enable = true;
  services.nginx.virtualHosts."room.example-tailnet.ts.net" = {
    listen = [{ addr = "127.0.0.1"; port = 8090; }];
    locations."/" = {
      proxyPass = "http://unix:/run/watch-party/http.sock";
      proxyWebsockets = true;
      recommendedProxySettings = false;
      extraConfig = ''
        proxy_set_header Host $host;
        proxy_cache off;
        access_log off;
      '';
    };
    locations."= /upload" = {
      proxyPass = "http://unix:/run/watch-party/http.sock";
      recommendedProxySettings = false;
      extraConfig = ''
        proxy_set_header Host $host;
        proxy_http_version 1.1;
        client_max_body_size 4m;
        proxy_request_buffering off;
        proxy_read_timeout 90s;
        access_log off;
      '';
    };
  };
}
```

With tailnet HTTPS enabled and this node's HTTPS root available, run:

```sh
sudo tailscale serve --bg http://127.0.0.1:8090
sudo tailscale serve status
sudo watch-party-admin
```

Open the printed invitation on a device allowed by your tailnet policy. Use **Serve**, not Funnel. [Serve's `--bg` configuration](https://tailscale.com/kb/1242/tailscale-serve) survives restarts; the room data lives separately under `/var/lib/watch-party`. The room does not expire. After a browser session expires, open the same valid invitation to rejoin.

## Public video links

Use only permitted videos. yt-dlp downloads directly by default, including in private rooms. Only the downloader and its subprocesses have network access among media workers. Direct downloads do not filter outbound destinations. When upgrading a proxy-based installation, remove `youtubeProxy` and `WATCH_YOUTUBE_PROXY` explicitly; old proxy settings are rejected rather than silently bypassed. For compatibility the switch is still named `settings.youtube`. Set `settings.youtube = false;` to disable **all** remote downloads and give the NixOS service a private network namespace.

Paste an HTTPS link to one video or post into **Add to playlist**. Click **Fetch** to check the metadata, then **Add to playlist** to start acquisition. The lookup uses cached details when available or a sandboxed, time-limited yt-dlp simulation in private mode. Accepted sites include YouTube, X/Twitter, TikTok (including vm, vt and /t/ share links), Instagram, Facebook (watch, video and reel links), Reddit, Vimeo, Dailymotion, Twitch clips, Streamable, Bilibili, Bluesky, Pinterest, Snapchat Spotlight, Rumble, Imgur, Coub, Tumblr and LinkedIn. Use the full post URL if a shortened or app-specific link is rejected.

Watch Party reconstructs a site-specific URL without tracking parameters and disables the generic extractor, user configuration, plugins and cookie imports. It requests at most one video from a post. Downloads need direct HTTPS tracks up to 1080p (including 1080×1920 portrait). Live streams, manifest-only sources and login-required videos are not supported. A public page, particularly on Facebook or Instagram, can still require authentication from a server IP. No account credentials are supplied. Provider tests use a local downloader stub, not live sites.

## Preparation and storage

- The room writer persists source records and queue references in SQLite. One background worker acquires originals in queue order, starting at the current entry, and prepares short clips. When a new remote download exposes usable partial files, the worker snapshots up to 32 MiB of video and 8 MiB of separate audio, then remuxes without network access. Split formats fetch audio first. Playback and seeking can start within the temporary clip (16–112 seconds); reaching its end holds the clock until the original is ready. The client then reloads the full timeline at the shared position. This can briefly interrupt playback. Fast downloads, retries and incompatible formats use the full-download path. Only complete originals enter the persistent cache. Sources over 16 seconds use on-demand HLS: the server exposes the complete timeline, and up to two additional FFmpeg workers generate requested four-second video segments, eight-second shared audio windows and optional preview sheets. Duplicate requests share a single cache job. Auto requests only the renditions chosen by the player. Usage estimates for on-demand tracks are based on encoding targets rather than measured totals. Scheduling is reconsidered between steps; removing the last reference stops new work, not an already running encode. The room lock excludes a second worker process. Interrupted work resumes from validated artifacts, with automatic retries and manual retry after repeated failures.
- Any admitted viewer can upload, even with remote downloads disabled. For custom proxies, stream POST /upload with Content-Length intact and allow 4 MiB requests (16 GiB per file). Two requests can be active at once. Unfinished uploads are scoped to the session and cleared after an hour of inactivity or on restart. Allow staging space for the entire incoming file even for duplicates. The server probes uploads before adding them to the playlist.
- Originals, including private copies of local inputs, go in `.watch-party/sources/` keyed by SHA-256. The library is read-only. **Allow disk space for the original plus all renditions.** `.watch-party/artifacts/` uses source and recipe digests. Work stages under `.watch-party/work/`; complete renditions are published by rename. Startup and re-add check manifests, initialization files and segment lengths. This is not a full bit-rot scan.
- The software path uses FFprobe and FFmpeg, H.264 at source cadence without upscaling, four-second boundaries, and separate AAC (silence for video-only inputs). Preparation progress counts completed steps, not elapsed encoding time. The worker checks a free-space reserve (`WATCH_RESERVE_MB`, default 1000 decimal MB); this is not a hard quota. Queue removal **does not delete files**. The macOS demo probes VideoToolbox at startup for on-demand video encoding and uses libx264 if unavailable. Set `WATCH_SOFTWARE_ONLY=1` to force software. The encoder stays fixed until restart, with separate video caches to keep initialization segments compatible. Automatic eviction and remux optimization remain future work.
