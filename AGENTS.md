# Rust development

Use the Nix dev shell (`nix develop` or direnv). Prefer `blaze check`, `blaze build`, `blaze run`, and `blaze test` over their Cargo equivalents for faster incremental development. Use Cargo when Blaze is unavailable, doesn't support the task, or you need to verify behavior with the project's stable Rust toolchain.
