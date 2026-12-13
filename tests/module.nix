# nix eval --impure --file tests/module.nix
let
  flake = builtins.getFlake (toString ../.);
  inherit (flake.inputs.nixpkgs) lib;
  evaluate = options:
    (lib.nixosSystem {
      system = "x86_64-linux";
      modules = [
        flake.nixosModules.default
        {
          services.watch-party =
            {
              enable = true;
              hostName = "room.example.org";
            }
            // options;
        }
      ];
    }).config;
  future = {
    nested = {
      enabled = true;
      codecs = ["av1" "vp9"];
    };
  };
  custom = evaluate {
    package = flake.inputs.nixpkgs.legacyPackages.x86_64-linux.hello;
    intelVaapi = true;
    cpuQuota = 600;
    settings = {
      inherit future;
      youtube = false;
      maxClients = 5;
    };
  };
  unit = custom.systemd.services.watch-party;
  legacy = evaluate {
    library = "/data/videos";
    reserveMB = 42;
  };
  defaults = evaluate {};
  invalid = evaluate {settings.maxClients = 0;};
in
  assert custom.services.watch-party.settings.future == future;
  assert unit.serviceConfig.PrivateNetwork;
  assert unit.serviceConfig.PrivateDevices;
  assert unit.serviceConfig.CPUQuota == "600%";
  assert unit.serviceConfig.BindPaths == ["-/dev/dri/renderD128"];
  assert unit.serviceConfig.SupplementaryGroups == ["render"];
  assert unit.environment ? WATCH_VAAPI_DRIVER;
  assert defaults.systemd.services.watch-party.serviceConfig.CPUQuota == "200%";
  assert unit.serviceConfig.DeviceAllow == ["/dev/dri/renderD128 rw"];
  assert !(defaults.systemd.services.watch-party.environment ? WATCH_VAAPI_DRIVER);
  assert !(unit.serviceConfig.ProtectKernelTunables or false);
  assert !(unit.serviceConfig.ProtectKernelLogs or false);
  assert builtins.elem "~syslog" unit.serviceConfig.SystemCallFilter;
  assert lib.hasSuffix "/bin/hello" unit.serviceConfig.ExecStart;
  assert lib.hasSuffix "watch-party.json" (toString unit.environment.WATCH_CONFIG);
  assert legacy.systemd.services.watch-party.environment.WATCH_RESERVE_MB == "42";
  assert legacy.systemd.services.watch-party.environment.WATCH_LIBRARY == "/data/videos";
  assert !defaults.systemd.services.watch-party.serviceConfig.PrivateNetwork;
  assert defaults.services.watch-party.settings.maxClients == 32;
  assert !(builtins.tryEval invalid.services.watch-party.settings.maxClients).success; true
