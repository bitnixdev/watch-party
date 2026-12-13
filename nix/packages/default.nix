{
  makeRustPlatform,
  rust-bin,
  bun,
  pkg-config,
  sqlite,
  ffmpeg,
  dejavu_fonts,
}: let
  toolchain = rust-bin.stable.latest.default;
  platform = makeRustPlatform {
    cargo = toolchain;
    rustc = toolchain;
  };
in
  platform.buildRustPackage {
    pname = "watch-party";
    version = "0.1.0";
    src = ../..;
    cargoLock.lockFile = ../../Cargo.lock;
    nativeBuildInputs = [bun ffmpeg pkg-config];
    buildInputs = [sqlite];
    WATCH_FONT = "${dejavu_fonts}/share/fonts/truetype/DejaVuSansMono.ttf";
    meta.mainProgram = "watch-party";
  }
