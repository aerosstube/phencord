"""The pictures of the website: windows with their own cord, two of one window to compare, and cutouts of plugins at work."""

import json
from html import escape
from pathlib import Path

import site_cord as cord

SITE = Path(__file__).resolve().parent.parent / "docs/site"
# What the picture of a plugin shows, media/plugin-<slug>.webp, the spot to look at and where the end of the cord goes.
LIVE = json.loads((SITE / "plugins.json").read_text(encoding="utf-8"))
# How wide a picture is shown, so that a browser can take the smaller file.
WIDTHS = {"full": "(min-width: 78rem) 70rem, 92vw", "half": "(min-width: 72rem) 46rem, 92vw", "list": "(min-width: 40rem) 19rem, 92vw"}


def picture_size(path):
    """Width and height of a WebP file. Pages name them, so that nothing jumps while pictures load."""
    data = path.read_bytes()[:30]
    if data[12:16] == b"VP8X":
        return int.from_bytes(data[24:27], "little") + 1, int.from_bytes(data[27:30], "little") + 1
    if data[12:16] == b"VP8L":
        bits = int.from_bytes(data[21:25], "little")
        return (bits & 0x3FFF) + 1, (bits >> 14 & 0x3FFF) + 1
    return int.from_bytes(data[26:28], "little") & 0x3FFF, int.from_bytes(data[28:30], "little") & 0x3FFF


def image(name, alt, width="full", extra="", lazy=True):
    size = picture_size(SITE / "media" / f"{name}.webp")
    later = ' loading="lazy"' if lazy else ""
    return (
        f'<img src="/media/{name}.webp" srcset="/media/{name}-800.webp 800w, /media/{name}.webp {size[0]}w" sizes="{WIDTHS[width]}"'
        f' width="{size[0]}" height="{size[1]}" alt="{escape(alt)}" decoding="async"{later}{extra}>'
    )


def shot(name, alt, width="full", color=""):
    return cord.held(image(name, alt, width), color)


def compare(with_it, without, alt, alt_without):
    """Two pictures of one window with a cord between them. style.css says where the cord hangs at first."""
    pictures = image(without, alt_without, lazy=False) + image(with_it, alt, extra=' class="with"', lazy=False)
    handle = '<span class="pull" aria-hidden="true"><i></i></span><input type="range" min="0" max="100" value="46" aria-label="How much of the window shows Phencord">'
    return cord.held(f'<div class="stack">{pictures}</div>') + handle


def figure(name, alt, caption):
    return f'<figure>{shot(name, alt)}<figcaption>{caption}</figcaption></figure>'


def live(slug):
    """A cutout of a real window with a loop of cord around what the plugin has changed."""
    if slug not in LIVE:
        return ""
    words = LIVE[slug]["words"]
    width, height = picture_size(SITE / "media" / f"plugin-{slug}.webp")
    picture = f'<img src="/media/plugin-{slug}.webp" width="{width}" height="{height}" alt="{escape(words)}" decoding="async">'
    laid = {name: LIVE[slug][name] for name in ("spot", "tail") if name in LIVE[slug]}
    around = cord.loop(size=(width, height), **laid) if laid else ""
    return f'<figure class="part live">{cord.held(picture + around)}<figcaption>{escape(words, quote=False)}</figcaption></figure>'
