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

`settings` is a free-form JSON object. Nix checks known fields but passes additional keys, including those inside `settings.youtubeProxy`, to the package unchanged. This version ignores unknown fields. Keep service wiring (`hostName`, `package`, `nginx`) outside `settings`. **Do not put secrets in settings**: the generated JSON file is in the Nix store.

The service reads the file named by `WATCH_CONFIG`. For compatibility with older configurations and packages, `library`, `reserveMB` and `youtubeProxy` still work directly under `services.watch-party`, and the module also sets the corresponding `WATCH_LIBRARY`, `WATCH_RESERVE_MB` and `WATCH_YOUTUBE_PROXY` environment variables. These take precedence over the file when running manually.

The module uses `/var/lib/watch-party` as its working directory and `/run/watch-party/http.sock` for nginx. It does not provision DNS, certificates or firewall rules. Leave nginx disabled until ready to serve HTTPS. To administer the room locally, run commands as the service user in the **same working directory** with the same origin, for example:

```sh
sudo -u watch-party -D /var/lib/watch-party env WATCH_ORIGIN=https://room.example.org watch-party invite
```

- `invite` prints a reusable seven-day link. Share it privately. Its random secret is in the fragment, removed from the address bar before redemption. Entering the room creates a 30-day Secure, HttpOnly, SameSite=Strict cookie; the media gate still requires a separate join. Only secret hashes are stored in `.watch-party/access.sqlite`.
- `access` lists invitation and active session IDs and expiry times. `revoke-session ID` signs out one browser; it can still redeem a valid link. **Use `revoke-invite ID` for a leaked link**: it also revokes sessions issued by that invitation. `rotate` replaces all invitations and revokes all sessions. Sign out in the browser to end just that session.
- New requests check the session, including every range, playlist, media segment and preview. Streams are also bound to their requesting session. WebSockets recheck on commands, state changes and a one-second timer. Revocation cannot recall bytes already delivered or in flight. Default limits include 32 room sockets, 24 concurrent media responses and a three-second WebSocket send deadline.

Private ingestion requires the Linux Nix package and working unprivileged user namespaces. The service preflights Bubblewrap for configured media and never falls back to unsandboxed tools. FFprobe and FFmpeg run without networking and see the read-only Nix store, a private temporary filesystem and only the selected input and/or staging output from room storage. The module limits the service and workers together to two CPUs of time, 2 GiB of memory and 160 tasks. These are **shared** limits, not independent worker reservations. The local demo runs native tools; use only trusted fixtures there.

By default the service has a private network namespace. Setting `settings.youtubeProxy = { address = "…"; port = 3128; };` enables downloader networking and permits the specified dedicated IPv4 address at the service cgroup boundary. The downloader and its merge subprocesses inherit this policy. **Before enabling**, verify cgroup BPF enforcement on the actual host, restrict egress independently to the proxy port and verify the [filtering policy below](#youtube-optional). IP filtering alone does not constrain ports or validate destinations behind a proxy. Do not enable this on an unverified host.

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
  };
}
```

With tailnet HTTPS enabled and this node's HTTPS root available, run:

```sh
sudo tailscale serve --bg http://127.0.0.1:8090
sudo tailscale serve status
sudo -u watch-party -D /var/lib/watch-party env WATCH_ORIGIN=https://room.example-tailnet.ts.net watch-party invite
```

Open the printed invitation on a device allowed by your tailnet policy. Use **Serve**, not Funnel. [Serve's `--bg` configuration](https://tailscale.com/kb/1242/tailscale-serve) survives restarts; the room data lives separately under `/var/lib/watch-party`. Generate a new invitation when one expires; this does not replace the room.

## YouTube (optional)

Only use permitted videos. The loopback demo enables yt-dlp by default and downloads directly unless a proxy is configured. In private mode this adapter is **disabled without a filtering proxy**, including behind Tailscale Serve. Set `WATCH_YOUTUBE_PROXY` to an operator-controlled filtering HTTP proxy origin only in an environment that restricts worker egress. The proxy must check DNS and redirect destinations, deny internal and metadata addresses, and restrict access to necessary public provider hosts. The application does not provision or verify those network controls. Do not use an unrestricted proxy or expose the service.

Select **YouTube video** and enter a single HTTPS watch, short, embed or youtu.be link. Only the validated video ID is used to build a canonical URL. yt-dlp runs without user configuration, plugins or playlist expansion. It requests direct HTTPS video up to 1080p and audio, with a combined-stream fallback. Manifest-only sources and videos requiring credentials may fail. The automated adapter test substitutes a local executable and never requests a live video.

## Preparation and storage

- The room writer persists source records and queue references in SQLite. One background worker prioritizes playable baselines in queue order starting at the current entry, then extra qualities and previews. Scheduling is reconsidered between steps; removing the last reference stops new work, not an already running encode. The room lock excludes a second worker process. Interrupted work resumes from validated artifacts, with automatic retries and manual retry after repeated failures.
- Originals, including private copies of local inputs, go in `.watch-party/sources/` keyed by SHA-256. The library is read-only. **Allow disk space for the original plus all renditions.** `.watch-party/artifacts/` uses source and recipe digests. Work stages under `.watch-party/work/`; complete renditions are published by rename. Startup and re-add check manifests, initialization files and segment lengths. This is not a full bit-rot scan.
- The software path uses FFprobe and FFmpeg, 25 fps H.264 without upscaling, four-second boundaries, and separate AAC (silence for video-only inputs). Preparation progress counts completed steps, not elapsed encoding time. The worker checks a free-space reserve (`WATCH_RESERVE_MB`, default 1000 decimal MB); this is not a hard quota. Queue removal **does not delete files**. Automatic eviction, hardware acceleration, and remux optimization remain future work.
