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
  proxy = {
    address = "192.0.2.12";
    port = 3128;
  };
  future = {
    nested = {
      enabled = true;
      codecs = ["av1" "vp9"];
    };
  };
  custom = evaluate {
    package = flake.inputs.nixpkgs.legacyPackages.x86_64-linux.hello;
    settings = {
      inherit future;
      youtubeProxy = proxy // {futureOption = true;};
      maxClients = 5;
    };
  };
  unit = custom.systemd.services.watch-party;
  legacy = evaluate {
    library = "/data/videos";
    reserveMB = 42;
    youtubeProxy = proxy;
  };
  defaults = evaluate {};
  invalid = evaluate {settings.maxClients = 0;};
in
  assert custom.services.watch-party.settings.future == future;
  assert custom.services.watch-party.settings.youtubeProxy.futureOption;
  assert unit.serviceConfig.IPAddressAllow == [proxy.address];
  assert lib.hasSuffix "/bin/hello" unit.serviceConfig.ExecStart;
  assert lib.hasSuffix "watch-party.json" (toString unit.environment.WATCH_CONFIG);
  assert legacy.systemd.services.watch-party.environment.WATCH_RESERVE_MB == "42";
  assert legacy.systemd.services.watch-party.environment.WATCH_LIBRARY == "/data/videos";
  assert legacy.systemd.services.watch-party.environment.WATCH_YOUTUBE_PROXY == "http://192.0.2.12:3128";
  assert defaults.systemd.services.watch-party.serviceConfig.PrivateNetwork;
  assert defaults.services.watch-party.settings.maxClients == 32;
  assert !(builtins.tryEval invalid.services.watch-party.settings.maxClients).success; true
