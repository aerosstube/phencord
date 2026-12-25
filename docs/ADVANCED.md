# Phencord manual

[Install Phencord](../README.md#install) · [All plugins](PLUGINS.md)

- [Files and folders](#files-and-folders)
- [Themes](#themes)
- [When something goes wrong](#when-something-goes-wrong)
- [Remove everything](#remove-everything)
- [Beta and nightly](#beta-and-nightly)
- [Command line](#command-line)
- [Check a download](#check-a-download)
- [Build from source](#build-from-source)
- [Write a plugin](#write-a-plugin)
- [Repository layout](#repository-layout)

## Files and folders

Phencord keeps its settings, themes, plugins and log in one folder.

| System | Folder |
|---|---|
| Windows | `%LOCALAPPDATA%\Phencord` |
| macOS | `~/Library/Application Support/Phencord` |
| Linux | `~/.local/share/phencord`, or `$XDG_DATA_HOME/phencord` |

| In this folder | What it is |
|---|---|
| `config.json` | All settings. Phencord reads it again as soon as it changes |
| `themes` | Your `.theme.css` files |
| `plugins` | Your own `.wasm` plugins. The built-in ones are in `plugins/builtin` |
| `logs/phencord.log` | What Phencord did, with the newest lines at the end |
| `phoenix` | The Discord that the installer downloaded, on Windows and Linux. On macOS it is `Discord Development.app` in Applications |

The Phencord, Plugins and Themes pages in the settings have buttons that open these folders.

## Themes

A theme shows up under **Themes > Local Themes** when its `.theme.css` file is in the `themes` folder, which the button **Open Themes Folder** opens. **Sync Online Themes** downloads the links you saved under **Online Themes** into the same folder. On Linux you cannot type in Phencord's text fields yet, so use the folder there. Only one theme can be on at a time, and changes to its file show up right away.

- **The file has to hold the whole theme.** `@import` is skipped. If a file only imports another one, use the address from that line.
- **Fonts never come from the web.** A theme can use one that is on your computer, named in `@font-face` with `src: local("Inter")`. On a Mac with Apple Silicon a TTF, OTF or TTC file in the `themes` folder works too, with `src: url("Inter.ttf")`.
- **Element rules can place local pictures in `::before` and `::after`.** Set `content: url("...")` to a PNG, WebP or JPEG path inside the Phencord folder (checked up to 8192 px per side and 16 MiB when the theme loads), and choose `object-fit: fill` (default), `contain` or `cover`. Pictures do not catch clicks or scrolling, and follow the rule's size, corner radii, opacity and `display: none`.

```css
#user-panels-host::after {
  content: url("backgrounds/new-year/panel.webp");
  position: absolute;
  left: 0;
  top: -10px;
  width: 100%;
  height: 26px;
  object-fit: cover;
}
```

## When something goes wrong

- **Phencord is broken.** Open the installer. It checks whether all files are there and whether it recognizes this build of Discord. Then it tells you what is wrong and offers to repair it. If Discord is open, the installer closes it for the repair and starts it again.
- **Phencord is gone after a Discord update.** Open the installer and click **Install Phencord**. Your settings are still there.
- **Discord does not start or looks wrong.** In the installer, choose **More**, then **Start without plugins**. If Discord is fine this way, a plugin, a theme or the wallpaper is to blame. In this mode Phencord's own pages are missing too, so close Discord and open `config.json` in the [Phencord folder](#files-and-folders). Under `plugins`, change the value of a plugin to `false`, or change `active_theme` to `null`. FakeNitro and the wallpaper each have their own `enabled` setting, under `fake_nitro` and `backdrop`. Then start Discord as usual.
- **The wallpaper is gone.** While windows of several accounts are open, Phencord hides it. It comes back when only one is left.
- **A plugin does nothing.** Look it up in [the list](PLUGINS.md), which says what works on which system.
- **Something else.** [Open an issue](https://github.com/aerosstube/phencord/issues/new/choose). Name your system and add the lines from `logs/phencord.log` around the time of the problem. Read them before you post them.

## Remove everything

1. In the installer, choose **More**, then **Uninstall**. This takes Phencord out of Discord Phoenix. On Windows it also takes Discord Development out of the Start menu and the list of installed apps.
2. Delete the [Phencord folder](#files-and-folders). It holds your settings, your themes, your own plugins and the log. On Windows and Linux it also holds the downloaded Discord Phoenix.
3. On macOS, move **Discord Development** and **Phencord Installer** from Applications to the Trash. Then open **Keychain Access** and delete the certificate **Phencord Local Signer** with its key.
4. If you used the terminal command, delete the shortcuts **Phencord** and **Phencord (Safe Mode)** from the Start menu on Windows, or the folder `~/.local/opt/phencord` on Linux.

To keep Discord Phoenix without Phencord on a Mac, replace the changed copy with a fresh one from Discord after the first step.

```sh
"/Applications/Phencord Installer.app/Contents/MacOS/phencord" download-phoenix
```

## Beta and nightly

Phencord has two update channels. **Beta** is the default and gets the numbered releases. **Nightly** is built from `main` once a day if something has changed since the last release. It is for trying things out.

Switch in **User Settings > Phencord Settings > Updater > Release Channel**, or install a nightly from the terminal.

```sh
# macOS and Linux
curl -fsSL https://raw.githubusercontent.com/aerosstube/phencord/main/scripts/install.sh | PHENCORD_CHANNEL=nightly sh
```

```powershell
# Windows, PowerShell
$env:PHENCORD_CHANNEL = "nightly"; irm https://raw.githubusercontent.com/aerosstube/phencord/main/scripts/install.ps1 | iex
```

## Command line

Everything the installer does also works without its window, through the `phencord` program. It is not on the `PATH`, so use its full path.

| System | Path |
|---|---|
| Windows | `%LOCALAPPDATA%\Phencord\bin\phencord.exe` |
| macOS | `/Applications/Phencord Installer.app/Contents/MacOS/phencord` |
| Linux | `~/.local/opt/phencord/phencord` after the terminal command, `~/.local/share/phencord/bin/phencord` after the installer |

```sh
phencord download-phoenix           # Download Discord Phoenix from Discord and check it
phencord install                    # Add Phencord to it and restart Discord if it is open
phencord run                        # Start Discord with Phencord
phencord safe                       # Start with plugins and themes off
phencord uninstall                  # Take Phencord out again
phencord check                      # Show what Phencord recognizes in this Discord build
phencord update --channel nightly   # Look for a newer release
phencord init                       # Create the folders and a default config
```

## Check a download

Every release includes a file named `checksums.sha256` with the SHA-256 of every other file. Use it to check that a download is not damaged. The terminal commands and the updater inside Discord do this automatically.

```powershell
# Windows, PowerShell
Get-FileHash .\PhencordInstaller-windows-x86_64.exe
```

```sh
shasum -a 256 PhencordInstaller-macos-universal.dmg   # macOS
sha256sum PhencordInstaller-linux-x86_64              # Linux
```

## Build from source

You need the `stable` Rust toolchain from [rustup](https://rustup.rs/) with the target for the plugins. On Linux the installer also needs `libfontconfig1-dev`, `libxkbcommon-dev` and `libxkbcommon-x11-dev`.

```sh
git clone https://github.com/aerosstube/phencord.git
cd phencord
rustup target add wasm32-unknown-unknown

cargo run --release -p phencord-wasm-build   # the 140 WebAssembly plugins
cd target/wasm-plugins
tar -czf phencord-plugins-wasm.tar.gz plugins-manifest.json *.wasm
cd ../..
```

In PowerShell, write `(Get-ChildItem *.wasm).Name` instead of `*.wasm`. On a Mac, leave out the `tar` line, because `package-macos.sh` packs the plugins itself. After that, the script for your system builds the rest and puts the installer in `dist/`. If you skip the steps above, the installer contains only FakeNitro.

| System | Script |
|---|---|
| Windows | `./scripts/package-windows.ps1` |
| macOS | `./scripts/package-macos.sh` |
| Linux | `./scripts/package-linux.sh` |

Before a pull request, run the checks from [CONTRIBUTING.md](../CONTRIBUTING.md).

## Write a plugin

Plugins are written in Rust and built into one `.wasm` file. The example below writes `brb` out in full. In a clone of the Phencord repository, create a folder `plugins/wasm/brb` with two files.

`Cargo.toml`

```toml
[package]
name = "phencord-plugin-brb"
version.workspace = true
edition.workspace = true
license.workspace = true

[lib]
crate-type = ["cdylib", "rlib"]

[dependencies]
phencord-sdk.workspace = true
serde_json.workspace = true
```

`src/lib.rs`

```rust
use phencord_sdk::{Cx, NoSettings, Plugin, PluginError, PluginManifest, Verdict};
use serde_json::Value;

#[phencord_sdk::plugin(
    id = "brb",
    name = "Brb",
    description = "Writes brb out in full",
    authors = ["you"],
    needs = [OutgoingMessage],
)]
#[derive(Default)]
pub struct Brb;

impl Plugin for Brb {
    type Settings = NoSettings;

    fn manifest() -> PluginManifest {
        Brb::manifest()
    }

    fn enable(&mut self, _cx: &mut Cx<'_, NoSettings>) -> Result<(), PluginError> {
        Ok(())
    }

    fn on_outgoing_message(&mut self, _cx: &mut Cx<'_, NoSettings>, message: &str) -> Verdict {
        let Ok(mut message) = serde_json::from_str::<Value>(message) else {
            return Verdict::Pass;
        };
        if message["content"] != "brb" {
            return Verdict::Pass;
        }
        message["content"] = "be right back".into();
        Verdict::Modified(message.to_string())
    }
}
```

Build it and copy `brb.wasm` into Phencord's `plugins` folder. It appears on the Plugins page, turned off.

```sh
cargo run --release -p phencord-wasm-build -- --plugin brb --out my-plugins
```

A plugin gets only the permissions it lists in `needs`. The [140 built-in WebAssembly plugins](../plugins/wasm) are the best examples, and [`wit/`](../wit) describes the whole interface.

## Repository layout

| Path | What lives there |
|---|---|
| `crates/phencord-loader` | The thin library that Discord loads. It hands over to `phencord-host` |
| `crates/phencord-host` | Settings pages, hooks, events, plugins, everything that runs inside Discord |
| `crates/phencord-wasm-host` | The sandbox of the WebAssembly plugins, their limits and permissions |
| `crates/phencord-wasm-build` | Builds the plugins and `plugins-manifest.json` |
| `crates/phencord-sdk` | What a plugin is written with (plus `phencord-sdk-abi-v2` and `phencord-sdk-macros`) |
| `crates/phencord-hook` | Redirects functions of Discord on ARM64 and x86_64 |
| `crates/phencord-sigscan` | Finds these functions in Discord's program and patches it on disk |
| `crates/phencord-themes` | Reads `.theme.css` and changes Discord's color table |
| `crates/phencord-backdrop` | The wallpaper window and the update notice |
| `crates/phencord-updater` | Looks for releases, downloads Phoenix |
| `crates/phencord-common` | Paths, settings, log |
| `crates/phencord-processes` | Closes an open Discord Phoenix |
| `crates/phencord-launcher` | The program `phencord` |
| `crates/phencord-installer` | The installer window |
| `plugins/` | `plugins/wasm/` with 140 plugins, `plugins/fakenitro/` |

[AGENTS.md](../AGENTS.md) goes deeper into how the parts work together.
