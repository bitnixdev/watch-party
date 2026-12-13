{
  description = "Watch Party service, NixOS module and development environment";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    chips.url = "github:jasonrm/nix-chips";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = inputs @ {chips, rust-overlay, ...}:
    chips.lib.mkFlake {
      inherit inputs;
      sources.packages = ./nix/packages;
      sources.devShells = ./nix/devShells;
      modules.nixos = [(import ./nix/watch-party.nix inputs.self)];
      nixpkgs.overlays = [rust-overlay.overlays.default];
    }
    // {
      overlays.default = final: _: {
        watch-party = inputs.self.packages.${final.stdenv.hostPlatform.system}.default;
      };
    };
}
