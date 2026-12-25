#!/usr/bin/env python3
"""The list of plugins people read has to match the plugins that are built.

Every plugin in plugins/wasm and the native FakeNitro have one row in docs/PLUGINS.md,
under the name the Plugins page shows, and every "N built-in plugins" is the right number.
Its card on that page says the same as the row, only without the small print.
The numbers for each system are the count of the rows that work there, fully or in part. A plugin
that works on no system does not belong into the program. One that asks for something Phencord does
not get from Discord on a system cannot work there fully.
A way through the settings starts with the heading that Discord's sidebar shows.
"""

import re
import sys
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LIST = "docs/PLUGINS.md"
COUNTED = ("README.md", LIST, "AGENTS.md")
GUIDES = (*COUNTED, "docs/ADVANCED.md")
HEADING = "crates/phencord-host/src/settings/mod.rs"
NATIVE = "FakeNitro"
NATIVE_SPEC = "crates/phencord-host/src/plugins/registry.rs"

ATTRIBUTE_NAME = re.compile(r'#\[(?:phencord_sdk::)?plugin(?:_v\d+)?\([^#]*?\bname\s*=\s*"([^"]+)"')
NATIVE_NAME = re.compile(rf'\bPluginSpec \{{[^}}]*?\bname:\s*"{NATIVE}"')
DESCRIPTION = re.compile(r'\bdescription\s*[=:]\s*"((?:[^"\\]|\\.)*)"')
ROW = re.compile(r"^\| \*\*(.+?)\*\* \|", re.MULTILINE)
# The name of a plugin and what it does, without the small print in italics.
CARD = re.compile(r"^\| \*\*(.+?)\*\* \| (.+?)(?: \*[^|]*\*)? \| (?:✓|part|-) \|", re.MULTILINE)
COUNT = re.compile(r"\b(\d+) built-in plugins\b")
MARKS = re.compile(r"^\| \*\*.+?\*\* \| .* \| (✓|part|-) \| (✓|part|-) \| (✓|part|-) \| (✓|part|-) \|$", re.MULTILINE)
TOTALS = re.compile(r"^\| Plugins that do something\b[^|]*\| (\d+) \| (\d+) \| (\d+) \| (\d+) \|$", re.MULTILINE)
NOWHERE = ("-",) * 4
NEEDS = re.compile(r"\bneeds(?:_v2)?\s*=\s*\[([^\]]*)\]")
# The column in the list, and what the plugins there do without.
MISSING = {
    "an Intel Mac": (2, {"UiTapLayout", "UiTapMouse", "UiTapText"}),
    "Linux": (3, {"Gateway", "IncomingMessage"}),
}
# Without its events it takes the color of a folder from the window.
WHOLE_ANYWAY = {("PlainFolderIcon", "Linux")}
SECTION_TEXT = re.compile(r'\bSECTION_TEXT: &CStr = c"([^"]+)"')
WAY = re.compile(r"\bPhencord(?: \w+)*(?= > )")
HEADLINE = re.compile(r"\b(\d+) plugins with the names\b")


def built_plugins(root):
    names = [NATIVE]
    for plugin in sorted((root / "plugins" / "wasm").iterdir()):
        sources = sorted((plugin / "src").rglob("*.rs"))
        found = [name for path in sources for name in ATTRIBUTE_NAME.findall(path.read_text(encoding="utf-8"))]
        if sources and len(found) != 1:
            sys.exit(f"{plugin.relative_to(root)}: expected one plugin name, found {found}")
        names += found
    return names


def needs(root):
    """What every plugin asks for, by its name."""
    sources = [path.read_text(encoding="utf-8") for path in (root / "plugins" / "wasm").glob("*/src/**/*.rs")]
    return {name[1]: set(re.findall(r"\w+", " ".join(NEEDS.findall(text)))) for text in sources if (name := ATTRIBUTE_NAME.search(text))}


def too_good(plugins, asked):
    """Marks of `plugins`, the text of the list, that promise more than `asked` allows."""
    marks = {ROW.match(line)[1]: MARKS.match(line).groups() for line in plugins.splitlines() if MARKS.match(line)}
    return [
        f"{LIST}: {name} cannot work fully on {system}, it needs {', '.join(sorted(asked[name] & missing))}"
        for name in marks
        for system, (column, missing) in MISSING.items()
        if marks[name][column] == "✓" and asked.get(name, set()) & missing and (name, system) not in WHOLE_ANYWAY
    ]


def descriptions(root):
    """What the card of every plugin says, by its name."""
    sources = [path.read_text(encoding="utf-8") for path in (root / "plugins" / "wasm").glob("*/src/**/*.rs")]
    found = {name[1]: DESCRIPTION.search(text, name.start()) for text in sources if (name := ATTRIBUTE_NAME.search(text))}
    spec = (root / NATIVE_SPEC).read_text(encoding="utf-8")
    found[NATIVE] = DESCRIPTION.search(spec, NATIVE_NAME.search(spec).start())
    return {name: said[1].replace(r"\"", '"') for name, said in found.items()}


def other_words(plugins, said):
    """Cards that say something else than `plugins`, the text of the list. A single sentence has no period there."""
    cards = {name: does if ". " in does else does.rstrip(".") for name, does in CARD.findall(plugins)}
    return [f"{LIST}: {name} {card!r}, in the settings {said.get(name)!r}" for name, card in cards.items() if said.get(name) != card]


def problems(names, texts):
    """`texts` holds the files of COUNTED by path."""
    rows = Counter(ROW.findall(texts[LIST]))
    found = [f"{LIST}: no row for {name}" for name in names if name not in rows]
    found += [f"{LIST}: {name} is not a built-in plugin" for name in rows if name not in names]
    found += [f"{LIST}: {name} has {count} rows" for name, count in rows.items() if count > 1]
    for path, text in texts.items():
        counts = COUNT.findall(text)
        if not counts:
            found.append(f'{path}: says nowhere "{len(names)} built-in plugins"')
        found += [f"{path}: says {count} built-in plugins, there are {len(names)}" for count in counts if int(count) != len(names)]
    return found


def wrong_totals(texts):
    """The number of plugins for each system and of all, and plugins that work nowhere."""
    marks = MARKS.findall(texts[LIST])
    expected = [tuple(str(sum(mark != "-" for mark in column)) for column in zip(*marks))]
    found = [
        f"{path}: says {totals} plugins for the four systems, the rows of {LIST} give {expected}"
        for path in ("README.md", LIST)
        if (totals := TOTALS.findall(texts[path])) != expected
    ]
    rows = [line for line in texts[LIST].splitlines() if ROW.match(line)]
    found += [f"{LIST}: {ROW.match(line)[1]} works on no system" for line in rows if set(MARKS.findall(line) or [NOWHERE]) == {NOWHERE}]
    if (said := HEADLINE.findall(texts["README.md"])) != [str(len(rows))]:
        found.append(f"README.md: says {said} plugins with the names, there are {len(rows)}")
    return found


def wrong_ways(heading, texts):
    return [f"{path}: {way} > is {heading} > in Discord" for path, text in texts.items() for way in WAY.findall(text) if way != heading]


def settings_heading(root):
    return SECTION_TEXT.search((root / HEADING).read_text(encoding="utf-8"))[1]


def main():
    texts = {path: (ROOT / path).read_text(encoding="utf-8") for path in COUNTED}
    names = built_plugins(ROOT)
    guides = {path: (ROOT / path).read_text(encoding="utf-8") for path in GUIDES}
    found = problems(names, texts) + wrong_totals(texts) + too_good(texts[LIST], needs(ROOT)) + wrong_ways(settings_heading(ROOT), guides)
    found += other_words(texts[LIST], descriptions(ROOT))
    print("\n".join(found) or f"All {len(names)} built-in plugins are listed.")
    return bool(found)


if __name__ == "__main__":
    sys.exit(main())
