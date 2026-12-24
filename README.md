<p align="center">
  <img src="assets/phencord.svg" width="96" height="96" alt="">
</p>

<h1 align="center">Phencord</h1>

<p align="center">
  <b>Vencord-style plugins, themes and wallpapers for Discord Phoenix,</b><br>
  the new native Discord that Vencord and BetterDiscord cannot load into.
</p>

<p align="center">
  <a href="https://github.com/aerosstube/phencord/releases/latest/download/PhencordInstaller-windows-x86_64.exe"><img src="docs/media/get-windows.svg" height="60" alt="Get it for Windows"></a>
  <a href="https://github.com/aerosstube/phencord/releases/latest/download/PhencordInstaller-macos-universal.dmg"><img src="docs/media/get-macos.svg" height="60" alt="Get it for macOS"></a>
  <a href="https://github.com/aerosstube/phencord/releases/latest/download/PhencordInstaller-linux-x86_64"><img src="docs/media/get-linux.svg" height="60" alt="Get it for Linux"></a>
</p>

<p align="center">
  Free and open source. Your usual Discord stays as it is.<br>
  Windows and macOS warn about the download, <a href="#the-warnings">here is why</a>.
</p>

<p align="center">
  <a href="https://github.com/aerosstube/phencord/actions/workflows/ci.yml"><img src="https://github.com/aerosstube/phencord/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"></a>
  <a href="https://github.com/aerosstube/phencord/releases/latest"><img src="https://img.shields.io/github/v/release/aerosstube/phencord?label=release" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license"></a>
</p>

<p align="center">
  <img src="docs/media/hero.webp" width="880" alt="Discord Phoenix with Phencord: a mountain wallpaper shows through the chat, channels without access are in the list, names stand next to the reactions"><br>
  <sub>A wallpaper behind the chat, hidden channels in the list, names next to the reactions. The people and the server are made up.</sub>
</p>

Vencord, Equicord and BetterDiscord change a web page. Discord Phoenix is a real program and has none, so they do not start there. Phencord is made for Phoenix. Its pages sit in Discord's own settings and work the way you know from Vencord.

Windows and Macs with Apple Silicon get everything below. Linux and Intel Macs get less, [see what works where](#what-works-where).

## What you get

### 141 built-in plugins

They have the names you know from Vencord. Most of them start and stop while Discord runs, and Discord tells you when one needs a restart.

- **FakeNitro** sends emoji and stickers of any server. Others see them as pictures.
- **ShowHiddenChannels** lists channels you cannot open, with the people in their voice rooms. Names and messages stay hidden, because Discord does not send them.
- **MessageLogger** keeps what a message said before it was edited. It does not keep deleted messages.
- **WhoReacted** writes up to three names next to each reaction.
- **SilentTyping** hides that you are typing.
- **NoTrack** stops the usage reports Discord sends about you.
- **ClearURLs** takes the tracking parts out of links you send.
- **VolumeBooster** makes a quiet friend up to four times as loud.
- **ImageZoom** zooms into pictures up to 50 times.
- **ShikiCodeblocks** colors code like an editor does.

**[See all 141](docs/PLUGINS.md)**, what each one does, on which system it works, and which ones still wait for a fix.

<img src="docs/media/plugins.webp" width="880" alt="The Plugins page inside Discord's settings, with a switch for every plugin">

### Themes

Use the `.theme.css` files made for Vencord and BetterDiscord. Put one into the themes folder, or paste its link under **Themes > Online Themes** and click **Sync Online Themes**. Then switch it on under **Local Themes**, and Discord changes at once. Parts written for the layout of the old web page have no effect, and [fonts](docs/ADVANCED.md#themes) have to be on your computer.

<img src="docs/media/themes.webp" width="880" alt="One Discord window in four themes: Catppuccin Latte, Gruvbox, Catppuccin Mocha and Midnight">

### Your own wallpaper

Put a picture behind the whole window and choose how much of it shines through, how blurred and how dark it is. Settings and menus stay solid, so everything remains easy to read. This needs Windows or a Mac with Apple Silicon.

### All of it without a restart

<picture>
  <source media="(prefers-reduced-motion: reduce)" srcset="docs/media/hero.webp">
  <img src="docs/media/live.webp" width="880" alt="One window in plain Discord, with plugins on, in three themes and with a wallpaper, one after the other">
</picture>

## What works where

| | Windows | Mac, Apple Silicon | Mac, Intel | Linux |
|---|:--:|:--:|:--:|:--:|
| Plugins that do something today, of 141 | 124 | 125 | 64 | 44 |
| Themes | ✓ | ✓ | - | ✓ |
| Wallpaper | ✓ | ✓ | - | - |

Checked with Discord Phoenix 2.0.102043. We counted the plugins by reading the code of each one, not by trying every one by hand. Nobody has tried Phencord on an Intel Mac yet. There are [installers for Windows and Linux on ARM](https://github.com/aerosstube/phencord/releases/latest) too, but Phencord has no settings pages there yet, and Discord's own build for Linux on ARM has expired.

With all plugins on, Discord opens 0.3 seconds later on Windows and 0.1 seconds later on Linux. On a Mac we could not measure a difference. [How we measured](https://github.com/aerosstube/phencord/pull/62)

## Install

> Phencord needs its own copy of Discord Phoenix, and the installer gets it for you. If you switched Phoenix on inside your usual Discord, that one does not work yet.

1. Get the installer for [Windows](https://github.com/aerosstube/phencord/releases/latest/download/PhencordInstaller-windows-x86_64.exe), [macOS](https://github.com/aerosstube/phencord/releases/latest/download/PhencordInstaller-macos-universal.dmg) or [Linux](https://github.com/aerosstube/phencord/releases/latest/download/PhencordInstaller-linux-x86_64) and open it.
2. Click **Download and install**. Discord Phoenix comes straight from Discord, 240 to 370 MB.
3. Click **Start Discord** and sign in. The new pages are in **User Settings**, below **Phencord Settings**.

<picture>
  <source media="(prefers-reduced-motion: reduce)" srcset="docs/media/installer-still.webp">
  <img src="docs/media/installer.webp" width="720" alt="The Phencord installer: while Discord downloads, one cord strings up a phoenix, and with Phencord it takes on its colors">
</picture>

<details>
<summary>Install from a terminal</summary>

<br>

The command downloads the release, compares its checksum and opens the installer. On a Mac this avoids the warning.

```powershell
# Windows, PowerShell
irm https://raw.githubusercontent.com/aerosstube/phencord/main/scripts/install.ps1 | iex
```

```sh
# macOS and Linux
curl -fsSL https://raw.githubusercontent.com/aerosstube/phencord/main/scripts/install.sh | sh
```

</details>

### The warnings

The files are not signed, because a certificate costs money every year. This is what you will see.

- **Windows** says "Windows protected your PC". Click **More info**, then **Run anyway**. If Smart App Control is on, Windows does not run unsigned programs at all.
- **macOS** says that it cannot check the app for malware. Allow it in **System Settings > Privacy & Security > Open Anyway**, or use the terminal command above. During the installation macOS also asks whether codesign may use a key named privateKey. Phencord makes this key on your Mac to sign the changed Discord, which would not start otherwise. Enter your Mac password and click **Always Allow**.
- **Linux** needs `chmod +x` for the downloaded file and WebKitGTK 4.1, which is part of Ubuntu since 24.04. Where it is missing, the terminal command prints three more commands that finish the job without the window.

Do not switch off your antivirus for Phencord. If it complains, please [tell us](https://github.com/aerosstube/phencord/issues/new).

## Before you install

- **Your account.** Client mods are against Discord's Terms of Service, and nobody can promise that yours is safe. If losing the account would hurt, do not use one.
- **What the installer changes.** Files of the separate Discord Phoenix, nothing in your usual Discord. On Windows it adds `phencord.dll` and makes Discord load it. On macOS it adds a library to the app and signs it again. On both it also changes one media library so that noise suppression keeps working. On Linux it puts a small start script in the place of Discord's program.
- **How to remove it.** Open the installer and choose **More**, then **Uninstall**. On Windows and Linux Discord's files are the original ones again. On macOS Discord's own signature is gone, so [get a fresh copy](docs/ADVANCED.md#remove-everything) if you want to keep Phoenix. Your settings and themes stay until you delete their folder.
- **What plugins may do.** 140 of the 141 run in a WebAssembly sandbox. They cannot read your files or your keyboard. Seven of them can reach the internet, at 16 fixed hosts, and MusicRichPresence asks Last.fm or the ListenBrainz server you choose. FakeNitro and Phencord itself are native code inside Discord, like in any mod.
- **What it sends.** Nothing about you. It asks GitHub for updates, which you can switch off, and gets Phoenix from Discord. A few plugins such as ReviewDB ask their own service once you switch them on.

## Questions

**Does Vencord work on Discord Phoenix?** No, and [its author does not plan it](https://github.com/Vendicated/Vencord/issues/4890).

**Do I have two Discords then?** Yes. The new one is called Discord Development. Your usual one stays and works as before.

**Can I take my Vencord settings along?** Not the list of plugins, you switch them on again. Your themes work as they are.

**What is on after the installation?** FakeNitro and NoTrack. Everything else waits for you.

**What happens when Discord updates?** Phencord tells you once it works with the new Phoenix and updates both with one click.

**Something is broken.** [Open an issue](https://github.com/aerosstube/phencord/issues/new), or look into [the manual](docs/ADVANCED.md#when-something-goes-wrong).

## More

- [All plugins](docs/PLUGINS.md)
- [Files, Safe Mode, command line, nightly builds, building from source, your own plugin](docs/ADVANCED.md)
- [How to contribute](CONTRIBUTING.md)

If Phencord is useful to you, a star helps other people find it.

## Credits and license

Names and ideas of the plugins come from [Vencord](https://github.com/Vendicated/Vencord) and its contributors. Phencord is an independent project and has nothing to do with Discord Inc., Vencord or BetterDiscord.

[MIT](LICENSE)
