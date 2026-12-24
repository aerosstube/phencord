#!/usr/bin/env python3
"""The list of plugins people read has to match the plugins that are built.

Every plugin in plugins/wasm and the native FakeNitro have one row in docs/PLUGINS.md,
under the name the Plugins page shows, and every "N built-in plugins" is the right number.
The numbers for each system are the count of the rows that work there, fully or in part. How many
plugins work somewhere and how many wait for a fix is counted from the same rows.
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

ATTRIBUTE_NAME = re.compile(r'#\[(?:phencord_sdk::)?plugin(?:_v\d+)?\([^#]*?\bname\s*=\s*"([^"]+)"')
ROW = re.compile(r"^\| \*\*(.+?)\*\* \|", re.MULTILINE)
COUNT = re.compile(r"\b(\d+) built-in plugins\b")
MARKS = re.compile(r"^\| \*\*.+?\*\* \| .* \| (✓|part|-) \| (✓|part|-) \| (✓|part|-) \| (✓|part|-) \|$", re.MULTILINE)
TOTALS = re.compile(r"^\| Plugins that do something\b[^|]*\| (\d+) \| (\d+) \| (\d+) \| (\d+) \|$", re.MULTILINE)
SECTION_TEXT = re.compile(r'\bSECTION_TEXT: &CStr = c"([^"]+)"')
WAY = re.compile(r"\bPhencord(?: \w+)*(?= > )")
WORKING = re.compile(r"\b(\d+) (?:plugins with the names|work today|of them do something)\b")
WAITING = re.compile(r"\b(?:These|other) (\d+)\b")


def built_plugins(root):
    names = [NATIVE]
    for plugin in sorted((root / "plugins" / "wasm").iterdir()):
        sources = sorted((plugin / "src").rglob("*.rs"))
        found = [name for path in sources for name in ATTRIBUTE_NAME.findall(path.read_text(encoding="utf-8"))]
        if sources and len(found) != 1:
            sys.exit(f"{plugin.relative_to(root)}: expected one plugin name, found {found}")
        names += found
    return names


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
    """The number of plugins for each system, of all that work somewhere, and of those that wait for a fix."""
    marks = MARKS.findall(texts[LIST])
    working = sum(set(row) != {"-"} for row in marks)
    waiting = len(ROW.findall(texts[LIST])) - len(marks)
    expected = [tuple(str(sum(mark != "-" for mark in column)) for column in zip(*marks))]
    found = [
        f"{path}: says {totals} plugins for the four systems, the rows of {LIST} give {expected}"
        for path in ("README.md", LIST)
        if (totals := TOTALS.findall(texts[path])) != expected
    ]
    for path in ("README.md", LIST):
        for numbers, right, what in ((WORKING, working, "work"), (WAITING, waiting, "wait for a fix")):
            if set(said := numbers.findall(texts[path])) != {str(right)}:
                found.append(f"{path}: says {said} plugins {what}, there are {right}")
    return found


def wrong_ways(heading, texts):
    return [f"{path}: {way} > is {heading} > in Discord" for path, text in texts.items() for way in WAY.findall(text) if way != heading]


def settings_heading(root):
    return SECTION_TEXT.search((root / HEADING).read_text(encoding="utf-8"))[1]


def main():
    texts = {path: (ROOT / path).read_text(encoding="utf-8") for path in COUNTED}
    names = built_plugins(ROOT)
    guides = {path: (ROOT / path).read_text(encoding="utf-8") for path in GUIDES}
    found = problems(names, texts) + wrong_totals(texts) + wrong_ways(settings_heading(ROOT), guides)
    print("\n".join(found) or f"All {len(names)} built-in plugins are listed.")
    return bool(found)


if __name__ == "__main__":
    sys.exit(main())
