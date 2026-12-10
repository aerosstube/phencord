# Phencord — Antigravity Project Rules

Follow `AGENTS.md` at the repository root as the single source of truth for architecture, crate/module map, runtime flows, commands, and invariants.

- Start from the architecture and module map in `AGENTS.md` (`crates/phencord-loader`, `crates/phencord-sigscan`, `crates/phencord-hook`, `crates/phencord-themes`, `crates/phencord-backdrop`, `crates/phencord-runtime`, `crates/phencord-updater`, `crates/phencord-installer`, `crates/phencord-launcher`, `crates/phencord-common`, and `plugins/`).
- **NEVER** re-sign `/Applications/Discord Development.app` (causes macOS Keychain `SecurityAgent` prompt). Hot-swap only `libphencord.dylib` and verify `SECURITY_AGENT=false`.
- **NEVER** modify `/Applications/Discord.app` or `~/Library/Application Support/Vencord`.
- Preserve all security and FFI invariants documented in `AGENTS.md` (`attach_into`/`attach_sret_into`, zero `innerHTML`, SHA-256 before tar extraction, `resolve_contained`, `0o700`/`0o600`, lazy zero-I/O plugin hooks, cross-platform `#[cfg]` clippy cleanliness).
- Verify edits with `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo check --target x86_64-apple-darwin --workspace`.
