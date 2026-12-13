{
  description = "Watch Party service, NixOS module and development environment";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = {
    self,
    nixpkgs,
    rust-overlay,
  }: let
    forSystems = f:
      nixpkgs.lib.genAttrs ["aarch64-darwin" "aarch64-linux" "x86_64-linux"]
      (system:
        f (import nixpkgs {
          inherit system;
          overlays = [rust-overlay.overlays.default];
        }));
  in {
    packages = forSystems (pkgs: {
      default = pkgs.callPackage ./nix/packages {};
    });
    devShells = forSystems (pkgs: {
      default = pkgs.callPackage ./nix/devShells {};
    });
    overlays.default = final: _: {
      watch-party = self.packages.${final.stdenv.hostPlatform.system}.default;
    };
    nixosModules.default = import ./nix/watch-party.nix self;
  };
}
