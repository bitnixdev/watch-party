{
  mkShell,
  rust-bin,
  bun,
  ffmpeg,
  yt-dlp,
  dejavu_fonts,
  pkg-config,
  sqlite,
}:
mkShell {
  packages = [
    (rust-bin.stable.latest.default.override {
      extensions = ["rust-src" "rust-analyzer"];
    })
    bun
    ffmpeg
    yt-dlp
    pkg-config
    sqlite
  ];
  WATCH_FONT = "${dejavu_fonts}/share/fonts/truetype/DejaVuSansMono.ttf";
}
