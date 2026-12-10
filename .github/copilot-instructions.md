# Phencord — Copilot Instructions

Follow `AGENTS.md` at the repository root as the authoritative project guide, crate/module map, and architecture reference.

## Repository Map
- `crates/phencord-loader/src/` — injected native library (`lib.rs`, `settings.rs`, `gpui.rs`, `native_input.rs`, `theme_hook.rs`, `plugin_bus.rs`).
- `plugins/` — 180 lazy native Rust plugins (`api.rs`, `fakenitro/mod.rs`, and 10 thematic modules).
- `crates/phencord-sigscan`, `phencord-hook`, `phencord-themes`, `phencord-backdrop`, `phencord-runtime`, `phencord-updater`, `phencord-installer`, `phencord-launcher`, `phencord-common`.

## Non-Negotiable Rules
- Never re-sign `/Applications/Discord Development.app` during macOS dev testing; hot-swap only `libphencord.dylib`.
- Never touch `/Applications/Discord.app` or `Vencord`.
- Always use `InlineHook::attach_into` / `attach_sret_into` so trampolines are published before prologue patching.
- Keep `crates/phencord-installer/src/installer.html` free of `innerHTML` and preserve CSP/navigation/URL/path validation.
- Keep all 180 native plugins in `plugins/` strictly lazy with zero synchronous disk I/O in message hooks.
- **Hard 500-line-per-file limit:** Every source code file in `crates/`, `plugins/`, and `scripts/` (`*.rs`, `*.html`, `*.css`, `*.js`, `*.sh`, `*.ps1`, `*.m`) **MUST NOT exceed 500 lines**. Never let a file grow past 500 lines when adding features, plugins, hooks, or tests; split into cohesive submodules proactively.
- **Avoid `unsafe` by default:** Prefer safe Rust or vetted safe crates (`muda`, `winreg`), never weaken `#![forbid(unsafe_code)]` / `#[forbid(unsafe_code)]` locks, and encapsulate unavoidable FFI/hook `unsafe` inside minimal safe wrappers with `// SAFETY:` comments.
- Keep cross-platform `#[cfg(...)]` code warning-free on Linux, macOS, and Windows under `cargo clippy --workspace --all-targets -- -D warnings`.
- Run `./scripts/check-file-lines.sh`, `cargo test --workspace`, and `cargo clippy --workspace --all-targets -- -D warnings` before finalizing edits.
