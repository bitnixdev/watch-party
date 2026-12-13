self: {
  config,
  lib,
  pkgs,
  ...
}: let
  inherit (lib) mkEnableOption mkOption types mkIf optionalAttrs;
  cfg = config.services.watch-party;
  dir = "/var/lib/watch-party";
  socket = "/run/watch-party/http.sock";
  format = pkgs.formats.json {};
  inherit (cfg) settings;
  tls = cfg.nginx;
in {
  imports = map (name:
    lib.mkAliasOptionModule ["services" "watch-party" name]
    ["services" "watch-party" "settings" name])
  ["library" "reserveMB"];

  options.services.watch-party = {
    enable = mkEnableOption "the private Watch Party room";
    package = mkOption {
      type = types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
      defaultText = lib.literalExpression "watch-party.packages.${pkgs.stdenv.hostPlatform.system}.default";
      description = "Private service and local invitation administration executable.";
    };
    hostName = mkOption {
      type = types.strMatching "[a-z0-9][a-z0-9.-]*";
      description = "Canonical DNS name of the HTTPS origin on port 443.";
    };
    intelVaapi = mkEnableOption "Intel iHD video acceleration on /dev/dri/renderD128";
    cpuQuota = mkOption {
      type = types.ints.positive;
      default = 200;
      description = "Shared service CPU quota in percent (100 per CPU).";
    };
    managedLibrary = mkEnableOption "provisioning a read-only curated library at /srv/watch-party";
    settings = mkOption {
      default = {};
      description = ''
        Watch Party JSON configuration. Additional keys are forwarded to the
        selected package without requiring an updated module. Do not include
        secrets: the generated file is readable in the Nix store.
      '';
      type = types.submodule {
        freeformType = format.type;
        options = {
          library = mkOption {
            type = types.nullOr (types.strMatching "/[^%\n]+");
            default = null;
            description = "Approved local media directory readable by watch-party, outside its state directory.";
          };
          reserveMB = mkOption {
            type = types.ints.unsigned;
            default = 1000;
            description = "Free space reserve for preparation, in decimal megabytes.";
          };
          youtube = mkOption {
            type = types.bool;
            default = true;
            description = "Allow anonymous yt-dlp downloads from supported video sites, including YouTube, X and TikTok.";
          };

          maxClients = mkOption {
            type = types.ints.between 1 65535;
            default = 32;
            description = "Maximum simultaneous room WebSockets.";
          };
          maxTransfers = mkOption {
            type = types.ints.between 1 65535;
            default = 24;
            description = "Maximum simultaneous media responses.";
          };
        };
      };
    };
    nginx = {
      enable = mkEnableOption "a TLS-only nginx virtual host with an existing certificate";
      certificate = mkOption {
        type = types.nullOr types.str;
        default = null;
        description = "Absolute runtime path to the PEM certificate chain.";
      };
      key = mkOption {
        type = types.nullOr types.str;
        default = null;
        description = "Absolute runtime path to the private key; never put it in the Nix store.";
      };
    };
  };

  config = mkIf cfg.enable {
    assertions = [
      {
        assertion = !tls.enable || lib.all (p: p != null && lib.hasPrefix "/" p && !(lib.hasPrefix "/nix/store/" p)) [tls.certificate tls.key];
        message = "Watch Party nginx requires existing certificate and key paths outside the Nix store.";
      }
      {
        assertion = (settings.youtubeProxy or null) == null;
        message = "Remove youtubeProxy for direct downloads or set settings.youtube = false and remove youtubeProxy to disable downloads.";
      }
    ];
    users.groups.watch-party = {};
    users.users.watch-party = {
      isSystemUser = true;
      group = "watch-party";
      home = dir;
    };
    services.watch-party.settings.library = mkIf cfg.managedLibrary "/srv/watch-party";
    systemd.tmpfiles.rules = lib.optional cfg.managedLibrary "d /srv/watch-party 0750 root watch-party -";
    environment.systemPackages = [
      cfg.package
      (pkgs.writeShellScriptBin "watch-party-admin" ''
        set -eu
        cd ${dir}
        if [ "$#" -eq 0 ]; then set -- invite; fi
        exec ${pkgs.util-linux}/bin/runuser -u watch-party -- ${pkgs.coreutils}/bin/env -i \
          WATCH_ORIGIN=https://${cfg.hostName} ${lib.getExe cfg.package} "$@"
      '')
    ];
    systemd.services.watch-party = {
      description = "Private Watch Party room";
      wantedBy = ["multi-user.target"];
      environment =
        {
          WATCH_ORIGIN = "https://${cfg.hostName}";
          WATCH_SOCKET = socket;
          WATCH_CONFIG = format.generate "watch-party.json" settings;
          # Older packages only read the original environment variables.
          WATCH_RESERVE_MB = toString settings.reserveMB;
        }
        // optionalAttrs cfg.intelVaapi {
          WATCH_VAAPI_DRIVER = "${pkgs.intel-media-driver}/lib/dri";
        }
        // optionalAttrs (settings.library != null) {
          WATCH_LIBRARY = settings.library;
        };
      serviceConfig = {
        User = "watch-party";
        Group = "watch-party";
        StateDirectory = "watch-party";
        StateDirectoryMode = "0700";
        WorkingDirectory = dir;
        RuntimeDirectory = "watch-party";
        RuntimeDirectoryMode = "0750";
        UMask = "0077";
        ExecStart = lib.getExe cfg.package;
        Restart = "on-failure";
        RestartSec = 3;
        KillMode = "control-group";
        NoNewPrivileges = true;
        ProtectSystem = "strict";
        ProtectHome = true;
        PrivateDevices = true;
        BindPaths = mkIf cfg.intelVaapi ["-/dev/dri/renderD128"];
        DeviceAllow = mkIf cfg.intelVaapi ["/dev/dri/renderD128 rw"];
        SupplementaryGroups = mkIf cfg.intelVaapi ["render"];
        PrivateTmp = true;
        PrivateNetwork = !settings.youtube;
        RestrictAddressFamilies = ["AF_UNIX" "AF_INET" "AF_INET6" "AF_NETLINK"];
        # Masking paths under /proc prevents an unprivileged PID namespace
        # from mounting its own procfs. Keep the service capability-free,
        # protect sysfs and deny kernel logging without overmounting /proc.
        ReadOnlyPaths = ["/sys"];
        SystemCallFilter = ["~syslog"];
        ProtectKernelModules = true;
        ProtectControlGroups = true;
        LockPersonality = true;
        RestrictSUIDSGID = true;
        CapabilityBoundingSet = "";
        TasksMax = 160;
        CPUQuota = "${toString cfg.cpuQuota}%";
        MemoryHigh = "1536M";
        MemoryMax = "2G";
        IOWeight = 25;
        LimitNOFILE = 1024;
      };
    };
    users.users.${config.services.nginx.user}.extraGroups = mkIf tls.enable ["watch-party"];
    services.nginx = mkIf tls.enable {
      enable = true;
      virtualHosts.${cfg.hostName} = {
        onlySSL = true;
        sslCertificate = tls.certificate;
        sslCertificateKey = tls.key;
        locations."= /upload" = {
          proxyPass = "http://unix:${socket}";
          recommendedProxySettings = false;
          extraConfig = ''
            proxy_set_header Host $host;
            proxy_http_version 1.1;
            client_max_body_size 16g;
            proxy_request_buffering off;
            proxy_read_timeout 90s;
            access_log off;
          '';
        };
        locations."/" = {
          proxyPass = "http://unix:${socket}";
          proxyWebsockets = true;
          recommendedProxySettings = false;
          extraConfig = ''
            proxy_set_header Host $host;
            proxy_cache off;
            client_max_body_size 1k;
            proxy_read_timeout 30s;
            send_timeout 15s;
            access_log off;
          '';
        };
      };
    };
  };
}
