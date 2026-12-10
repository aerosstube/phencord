# Phencord — Copilot Instructions

Follow `AGENTS.md` at the repository root as the authoritative project guide.

## Navigation
- Start with `graphify-out/GRAPH_REPORT.md` and `graphify query` / `graphify explain` / `graphify affected` against `graphify-out/graph.json` before broad searches.
- Run `./scripts/refresh-graph.sh` after structural refactors.

## Non-Negotiable Rules
- Never re-sign `/Applications/Discord Development.app` during macOS dev testing; hot-swap only `libphencord.dylib`.
- Never touch `/Applications/Discord.app` or `Vencord`.
- Always use `InlineHook::attach_into` / `attach_sret_into` so trampolines are published before prologue patching.
- Keep `crates/phencord-installer/src/installer.html` free of `innerHTML` and preserve CSP/navigation/URL/path validation.
- Keep all 180 native plugins in `plugins/` strictly lazy with zero synchronous disk I/O in message hooks.
- Run `cargo test --workspace` and `cargo clippy --workspace --all-targets -- -D warnings` before finalizing edits.
