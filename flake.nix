{
  description = "Watch Party development environment";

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
    devShells = forSystems (pkgs: {
      default = pkgs.callPackage ./nix/devShells {};
    });
  };
}
