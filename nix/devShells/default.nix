{pkgs, ...}: {
  devShell.contents = [pkgs.ffmpeg pkgs.bun pkgs.yt-dlp pkgs.curl pkgs.openssl pkgs.pkg-config pkgs.sqlite];
  devShell.environment = ["export WATCH_FONT=${pkgs.dejavu_fonts}/share/fonts/truetype/DejaVuSansMono.ttf"];
  programs.rust = {
    enable = true;
    toolchain = pkgs.rust-bin.stable.latest.default.override {
      extensions = ["rust-src" "rust-analyzer"];
    };
  };
}
