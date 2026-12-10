# Phencord — Antigravity Project Rules

Follow `AGENTS.md` at the repository root as the single source of truth for architecture, commands, and invariants.

- Before broad code searches, consult `graphify-out/GRAPH_REPORT.md` or run `graphify query`, `graphify explain`, `graphify path`, and `graphify affected` against `graphify-out/graph.json`. Refresh with `./scripts/refresh-graph.sh` after structural edits.
- **NEVER** re-sign `/Applications/Discord Development.app` (causes macOS Keychain `SecurityAgent` prompt). Hot-swap only `libphencord.dylib` and verify `SECURITY_AGENT=false`.
- **NEVER** modify `/Applications/Discord.app` or `~/Library/Application Support/Vencord`.
- Preserve all security and FFI invariants documented in `AGENTS.md` (`attach_into`/`attach_sret_into`, zero `innerHTML`, SHA-256 before tar extraction, `resolve_contained`, `0o700`/`0o600`, lazy zero-I/O plugin hooks).
- Verify edits with `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo check --target x86_64-apple-darwin --workspace`.
