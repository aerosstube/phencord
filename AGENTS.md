# Phencord — Agent & Developer Guide

Phencord is a cross-platform (`macOS arm64 + x86_64`, `Windows x86_64 + arm64`, `Linux x86_64 + arm64`) native Rust mod loader for **Discord Phoenix** (currently shipped on the `Discord Development` channel). It injects a native library (`libphencord.dylib` / `phencord.dll` / `libphencord.so`) into the GPUI-based Discord binary, renders native Vencord-style Settings tabs directly inside Discord's GPUI tree, runs 180 lazy native Rust plugins plus an optional sandboxed QuickJS runtime, applies `.theme.css` themes onto `ManaTheme`, and renders a zero-idle Metal wallpaper backdrop on macOS.

> `CLAUDE.md` and `GEMINI.md` are symlinks to this file. Keep all repository-wide instructions here so every AI agent reads the exact same source of truth.

---

## 1. Start With the Knowledge Graph (`graphify`)

Before grepping or reading many files across this ~60K LOC codebase, orient yourself via the prebuilt AST + Cargo dependency graph (`4,380` nodes, `11,059` edges, `~178x` token reduction):

- Architecture overview: `graphify-out/GRAPH_REPORT.md`
- Interactive visual explorers: `graphify-out/graph.html` and `graphify-out/GRAPH_TREE.html`
- Machine-readable graph: `graphify-out/graph.json`

Use the `graphify` CLI from the repository root:

```sh
graphify god-nodes --top 20
graphify query "PluginBus" --budget 1500
graphify explain "phencord-loader"
graphify explain "InlineHook" --all
graphify path "phencord-installer" "phencord-sigscan"
graphify path "PhencordConfig" "ThemeEngine" --undirected
graphify affected "InlineHook" --depth 2
```

After adding, renaming, or refactoring files or Cargo dependencies, refresh the graph with zero API cost:

```sh
./scripts/refresh-graph.sh
```

### Top Architectural Hubs (from `graphify god-nodes`)

| Symbol | Role | Location |
|---|---|---|
| `PluginContext` / `PluginSpec` / `NativePlugin` | Native plugin contract, settings schema, store, and hook capabilities | `plugins/api.rs` |
| `Builder` / `Action` / `RawDiv` / `dispatch_action()` | Native GPUI settings page builder (Vencord 1-to-1 UI) | `crates/phencord-loader/src/gpui.rs` |
| `BinaryImage` / `locate_all()` | Mach-O / ELF / PE parser and signature scanner for Discord Phoenix | `crates/phencord-sigscan/src/` |
| `InlineHook` | Atomic cross-platform ARM64/x86_64 inline detour + `sret` hooker | `crates/phencord-hook/src/` |
| `PhencordConfig` / `PhencordPaths` | Atomic `0600` config persistence, sanitization, and OS paths | `crates/phencord-common/src/` |
| `ThemeEngine` | CSS variable resolver and `ManaTheme` live semantic color patcher | `crates/phencord-themes/src/` |

---

## 2. Workspace Layout

| Path | Purpose |
|---|---|
| `crates/phencord-common` | OS paths (`resolve_contained`), atomic `PhencordConfig` + `UpdateConfig`, rotating `0600` logger, subsystem health registry |
| `crates/phencord-hook` | Inline function hooking (`arm64.rs`, `x64.rs`, W^X `memory.rs`, thread parking, icache flush) |
| `crates/phencord-sigscan` | Binary parsers (`macho.rs`, `elf.rs`, `pe.rs`), signature locators (`locate*.rs`, `SCAN_SCHEMA_VERSION`), load-command/wrapper patcher (`patcher.rs`) |
| `crates/phencord-themes` | Vencord/BetterDiscord `.theme.css` parser (Billion-Laughs safe), color math, `ManaTheme` table applicator |
| `crates/phencord-backdrop` | macOS event-driven Metal wallpaper backdrop (`macos.rs`), decompression-bomb-safe image loader (`picture.rs`), bottom-right update toast (`toast.rs`) |
| `crates/phencord-runtime` | Sandboxed QuickJS user-plugin runtime (interrupt handler, stack cap, directory-bound enablement) |
| `crates/phencord-updater` | GitHub Releases checker (`stable` / `beta` / `nightly` channels + build commit stamping) and Discord Phoenix `full.distro` downloader |
| `crates/phencord-loader` | Injected `cdylib` (`libphencord`): bootstrap, settings sidebar/overlay hooks, GPUI UI, `native_input`, `theme_hook`, `plugin_bus`, `plugins` registry |
| `crates/phencord-launcher` | CLI (`phencord check|run|safe|init|install|uninstall|update|download-phoenix`) and Windows PE resource embedding |
| `crates/phencord-installer` | Native WebView GUI installer (`tao` + `wry`, Vencord style) with optional self-contained embedded payload (`cfg(phencord_embedded_payload)`) |
| `plugins/` | All **180 native Rust plugins** (`api.rs`, `fakenitro/`, and 10 thematic plugin group modules compiled into `phencord-loader`) |
| `themes/` | Built-in starter `.theme.css` theme (`phencord-glass.theme.css`) |
| `assets/` | App icons (`Phencord.icns`, `phencord.ico`, `phencord.png`, `phencord-128.png`) and Retina DMG background (`dmg-background.png`) |
| `scripts/` | `package-macos.sh`, `create-dmg.sh`, `gen-dmg-background.m`, `package-windows.ps1`, `package-linux.sh`, `install.sh`, `install.ps1`, `refresh-graph.sh` |
| `.github/workflows/` | `release.yml` (stable `v*` and beta `v*-beta.N` tags) and `nightly.yml` (versioned `vX.Y.Z-nightly.YYYYMMDD.<run>` prereleases from `main`) |

---

## 3. Critical Operational & Safety Invariants (NEVER VIOLATE)

### macOS Keychain / Hot-Swap Rule
- **NEVER re-sign `/Applications/Discord Development.app`** and **NEVER run `phencord install --app "/Applications/Discord Development.app"`** against an already-patched dev install. Re-signing the main app bundle changes its CDHash and triggers a blocking macOS `SecurityAgent` Keychain password prompt.
- **NEVER modify `/Applications/Discord.app` or `~/Library/Application Support/Vencord`.**
- To deploy a freshly built `libphencord.dylib` during local macOS testing, hot-swap **only** the dylib and verify `SECURITY_AGENT=false`:

```sh
pkill -f "Discord Development.app/Contents/MacOS/Discord Development" 2>/dev/null || true
sleep 1.2
cp -f target/release/libphencord.dylib "/Applications/Discord Development.app/Contents/MacOS/libphencord.dylib"
codesign --force --sign - "/Applications/Discord Development.app/Contents/MacOS/libphencord.dylib"
open -a "/Applications/Discord Development.app"
sleep 4
echo "SECURITY_AGENT=$(pgrep -x SecurityAgent >/dev/null && echo true || echo false)"
```

### FFI, Hook & Memory Safety Invariants
1. **Atomic trampoline publication:** Always install hooks through `InlineHook::attach_into` or `InlineHook::attach_sret_into`, which publishes the trampoline into `&AtomicUsize` (`Ordering::Release`) strictly **before** overwriting target prologue bytes. Never attach first and store the trampoline afterward.
2. **GPUI lifetime & input focus:** Never dereference cached GPUI `*mut Window` / `*mut App` outside guarded callbacks. Always check `settings::is_open()` and `is_window_alive()`, and call `native_input::blur()` whenever Settings closes or tabs switch.
3. **Unaligned & aligned FFI structs:** Keep `write_unaligned` for `StyleRefinement` fields in `gpui.rs`, keep `#[repr(C, align(16))]` (`AlignedCaps`) for `UserCapabilities` copies in `plugins/fakenitro/mod.rs`, and keep immutable `AtomicPtr<FastEntry>` snapshots in `theme_hook.rs`.
4. **ObjC / Metal lifecycle (`phencord-backdrop`):** Wrap background thread ObjC calls in `AutoreleasePool`, retain/release `CAMetalLayer` and `NSWindow` via `OwnedId`, and verify window membership in `NSApp.windows` before removing child windows.
5. **Lazy zero-overhead plugins:** Disabled native plugins must attach **zero** hooks and perform zero background work. Hot message hooks (`on_outgoing_message`, `on_edit_message`, `on_incoming_message`) must never perform synchronous disk I/O (`save_store`/`load_store`). Keep `plugin-data/` excluded from the hot-reload file watcher in `crates/phencord-loader/src/lib.rs`.

### Security Boundaries
- **Installer WebView (`crates/phencord-installer`):** Zero `innerHTML` (use DOM `createElement`/`textContent`/`replaceChildren`), keep strict CSP, `with_navigation_handler`, `with_new_window_req_handler(|_| false)`, `InFlightGuard`, `validate_phoenix_target`, and `validate_external_url` (`https://` only, no `cmd /C start`).
- **Updater & Cloud/Online Themes:** Enforce `https://`, SSRF IP/localhost blocking, timeouts, `redirects(0)`, bounded response reads, and SHA-256 verification strictly **before** archive decompression/extraction (`phoenix.rs`), blocking Tar-Slip symlinks/hardlinks.
- **Filesystem:** Use canonical symlink-safe `PhencordPaths::resolve_contained`, enforce `0o700` directories and `0o600` private files (config, logs, plugin stores) on Unix, and reject UNC paths in `phencord-backdrop`.
- **Untrusted imports (`apply_settings_json`):** Never allow imported JSON to overwrite `updates.github_repo`, `cloud.backend_url`, or `safe_mode`.

---

## 4. Standard Build, Test & Check Commands

Run these before finishing any change:

```sh
# 1. Full workspace unit & integration tests
cargo test --workspace
cargo test -p phencord-sigscan --features all-targets

# 2. Strict lint (must be 0 warnings)
cargo clippy --workspace --all-targets -- -D warnings

# 3. Cross-architecture macOS Intel check
cargo check --target x86_64-apple-darwin --workspace

# 4. Release build + live Discord Phoenix signature verification
cargo build --release --workspace
./target/release/phencord check --app "/Applications/Discord Development.app"

# 5. Verify embedded standalone installer cfg compiles cleanly
PHENCORD_EMBED_LOADER_PATH="$PWD/target/release/libphencord.dylib" \
PHENCORD_EMBED_LAUNCHER_PATH="$PWD/target/release/phencord" \
  cargo clippy -p phencord-installer --all-targets -- -D warnings
```

Note on Cargo output: `tao 0.30.8` currently emits a known upstream future-incompat warning for `block v0.1.6`; do not bump `tao`/`wry` major versions casually without re-testing WebView IPC on macOS/Windows/Linux.

---

## 5. Packaging & Release Channels

- **macOS:** `./scripts/package-macos.sh` builds `dist/Phencord Installer.app` (ad-hoc signed) and styled Retina `dist/PhencordInstaller-macos-universal.dmg` via `scripts/create-dmg.sh` and `assets/dmg-background.png` (regenerate artwork with `scripts/gen-dmg-background.m`).
- **Windows:** `./scripts/package-windows.ps1` builds loader + launcher, embeds both plus `assets/phencord.ico` (with `windows_subsystem = "windows"`, no console window) into standalone `dist/PhencordInstaller-windows-<arch>.exe`, plus `dist/phencord-windows-<arch>.zip`.
- **Linux:** `./scripts/package-linux.sh` builds standalone `dist/PhencordInstaller-linux-<arch>` plus `dist/phencord-linux-<arch>.tar.gz`.
- **Release channels:**
  - `stable` — git tags `vX.Y.Z` via `.github/workflows/release.yml` (`make_latest: true`).
  - `beta` — git tags `vX.Y.Z-alpha.N` / `vX.Y.Z-beta.N` / `vX.Y.Z-rc.N` via `.github/workflows/release.yml` (`prerelease: true`, `make_latest: false`).
  - `nightly` — versioned `vX.Y.Z-nightly.YYYYMMDD.<run>` prereleases built on `main` pushes and daily at `03:00 UTC` via `.github/workflows/nightly.yml` (`prerelease: true`, `make_latest: false`).
  - Users can switch channels in Discord Settings (`Phencord > Updater > Release Channel`), via `phencord update --channel <stable|beta|nightly>`, or via `PHENCORD_CHANNEL` in `scripts/install.sh` / `scripts/install.ps1`.

---

## 6. Code Style & UI Conventions

- All in-Discord UI copy, settings labels, and tooltips are **English** and match Vencord's layout, spacing, and native Discord GPUI components 1-to-1. Do not alter card geometry, padding, or modal layout unless explicitly requested.
- When bumping signature scanner structs or offsets in `crates/phencord-sigscan`, increment `SCAN_SCHEMA_VERSION` so stale user caches invalidate cleanly.
- Every new security boundary, parser hardening, or plugin pipeline change should include focused unit tests.
- Keep `git` commits clean and explicit; never commit `target/`, `dist/`, `.DS_Store`, or local logs.
