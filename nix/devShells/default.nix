{
  mkShell,
  rust-bin,
}:
mkShell {
  packages = [
    (rust-bin.stable.latest.default.override {
      extensions = ["rust-src" "rust-analyzer"];
    })
  ];
}
