{
  makeRustPlatform,
  rust-bin,
  bun,
  fetchurl,
  pkg-config,
  sqlite,
  ffmpeg,
  yt-dlp,
  curl,
  makeWrapper,
  stdenv,
  bubblewrap,
  lib,
  dejavu_fonts,
}: let
  hls = fetchurl {
    url = "https://registry.npmjs.org/hls.js/-/hls.js-1.7.4.tgz";
    hash = "sha512-3GlxGdPvT2YHvQYOt+yOzT/DEior/qJVNIylHA77kgeoBTdQQqi70GwefNEUmHQeNGyjC8U62+bruqW/Tpm+tg==";
  };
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
    postPatch = ''
      mkdir -p node_modules/hls.js
      tar xzf ${hls} -C node_modules/hls.js --strip-components=1
    '';
    env = lib.optionalAttrs stdenv.hostPlatform.isLinux {
      WATCH_BWRAP = "${bubblewrap}/bin/bwrap";
      WATCH_WORKER_PATH = lib.makeBinPath [ffmpeg yt-dlp curl];
    };
    nativeBuildInputs = [bun ffmpeg pkg-config makeWrapper];
    postInstall = ''
      wrapProgram "$out/bin/watch-party" --prefix PATH : ${lib.makeBinPath [ffmpeg yt-dlp curl]}
    '';
    buildInputs = [sqlite];
    WATCH_FONT = "${dejavu_fonts}/share/fonts/truetype/DejaVuSansMono.ttf";
    meta.mainProgram = "watch-party";
  }
