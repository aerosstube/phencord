"""The themes that somebody has tried in Discord Phoenix, for build_site.py."""

from dataclasses import dataclass


@dataclass(frozen=True)
class Theme:
    """A theme somebody tried in Discord Phoenix. One with colors has a picture and a page of its own."""

    slug: str
    name: str
    author: str
    home: str
    file: str
    words: str = ""
    colors: tuple[str, ...] = ()

    @property
    def path(self):
        return f"themes/{self.slug}/"

    @property
    def picture(self):
        return f"theme-{self.slug}"


RAW, FLAVORS = "https://raw.githubusercontent.com/", "https://catppuccin.github.io/discord/dist/"
THEMES = (
    Theme("gruvbox", "Gruvbox Dark", "shvedes", "https://github.com/shvedes/discord-gruvbox", f"{RAW}shvedes/discord-gruvbox/refs/heads/main/gruvbox-dark.theme.css",
          "Warm dark browns with muted red, green and yellow, after the Gruvbox colors that many know from their editor.", ("#fabd2f", "#fb4934", "#b8bb26", "#fe8019", "#8ec07c")),
    Theme("tokyo-night", "Tokyo Night", "ashtrath", "https://github.com/ashtrath/Tokyo-Night", f"{RAW}ashtrath/Tokyo-Night/main/themes/tokyo-night.theme.css",
          "Deep blue with violet and cyan, made after the theme of the same name for VS Code.", ("#7aa2f7", "#bb9af7", "#7dcfff", "#1a1b26", "#c0caf5")),
    Theme("catppuccin-mocha", "Catppuccin Mocha", "Catppuccin", "https://github.com/catppuccin/discord", f"{FLAVORS}catppuccin-mocha.theme.css",
          "Soft pastel colors on a dark blue gray, the darkest of the four Catppuccin flavors.", ("#cba6f7", "#f5c2e7", "#89b4fa", "#a6e3a1", "#fab387")),
    Theme("midnight", "Midnight", "refact0r", "https://github.com/refact0r/midnight-discord", f"{RAW}refact0r/midnight-discord/refs/heads/master/themes/midnight.theme.css",
          "Dark blue gray with quiet colors. Its own layout needs the web-based Discord, but the colors work here.", ("#11131a", "#1c1f2b", "#5c6ac4", "#a3abd9", "#0b0c10")),
    Theme("system24", "System24", "refact0r", "https://github.com/refact0r/system24", f"{RAW}refact0r/system24/refs/heads/main/theme/system24.theme.css"),
    Theme("catppuccin-latte", "Catppuccin Latte", "Catppuccin", "https://github.com/catppuccin/discord", f"{FLAVORS}catppuccin-latte.theme.css",
          "The light one of the four Catppuccin flavors. Turn on light mode in Discord's settings too.", ("#eff1f5", "#8839ef", "#ea76cb", "#df8e1d", "#ccd0da")),
)
SHOWN = tuple(theme for theme in THEMES if theme.colors)
