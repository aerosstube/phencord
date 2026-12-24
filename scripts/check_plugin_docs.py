#!/usr/bin/env python3
"""The list of plugins people read has to match the plugins that are built.

Every plugin in plugins/wasm and the native FakeNitro have one row in docs/PLUGINS.md,
under the name the Plugins page shows, and every "N built-in plugins" is the right number.
"""

import re
import sys
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LIST = "docs/PLUGINS.md"
COUNTED = ("README.md", LIST, "AGENTS.md")
NATIVE = "FakeNitro"

ATTRIBUTE_NAME = re.compile(r'#\[(?:phencord_sdk::)?plugin(?:_v\d+)?\([^#]*?\bname\s*=\s*"([^"]+)"')
ROW = re.compile(r"^\| \*\*(.+?)\*\* \|", re.MULTILINE)
COUNT = re.compile(r"\b(\d+) built-in plugins\b")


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


def main():
    texts = {path: (ROOT / path).read_text(encoding="utf-8") for path in COUNTED}
    names = built_plugins(ROOT)
    found = problems(names, texts)
    print("\n".join(found) or f"All {len(names)} built-in plugins are listed.")
    return bool(found)


if __name__ == "__main__":
    sys.exit(main())
