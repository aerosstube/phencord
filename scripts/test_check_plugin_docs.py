import tempfile
import unittest
from pathlib import Path

import check_plugin_docs as cpd

NAMES = ["FakeNitro", "ClearURLs", "oneko"]
LIST = """Phencord comes with 3 built-in plugins.

| Plugin | What it does |
|---|---|
| **ClearURLs** | Cleans links |
| **FakeNitro** | Sends pictures |

| **oneko** | A cat |
"""


TOTALS = "| Plugins that do something today | 2 | 2 | 1 | 0 |\n"
README = f"""### 2 plugins with the names you know

Of the 3 built-in plugins, 2 work today. The other 1 waits.

{TOTALS}"""
MARKED = f"""2 of them do something, and the other 1 waits.

{TOTALS}
| **ClearURLs** | Cleans links | ✓ | ✓ | part | - |
| **FakeNitro** | Sends pictures. *Not all.* | part | ✓ | - | - |

These 1 can be turned on, but do nothing yet.

| **oneko** | A cat |
"""


def problems(plugins=LIST, readme="There are 3 built-in plugins.", agents="runs **3 built-in plugins** in all"):
    return cpd.problems(NAMES, {"README.md": readme, cpd.LIST: plugins, "AGENTS.md": agents})


def wrong(plugins=MARKED, readme=README):
    return cpd.wrong_totals({"README.md": readme, cpd.LIST: plugins})


class PluginDocsTests(unittest.TestCase):
    def test_a_complete_list_with_the_right_numbers_passes(self):
        self.assertEqual(problems(), [])

    def test_every_plugin_has_exactly_one_row(self):
        self.assertEqual(problems(LIST.replace("| **oneko** | A cat |\n", "")), ["docs/PLUGINS.md: no row for oneko"])
        self.assertEqual(problems(LIST + "| **oneko** | Again |\n"), ["docs/PLUGINS.md: oneko has 2 rows"])
        self.assertEqual(problems(LIST + "| **Gone** | Removed |\n"), ["docs/PLUGINS.md: Gone is not a built-in plugin"])

    def test_every_number_is_the_real_one(self):
        self.assertEqual(problems(readme="3 built-in plugins, 180 built-in plugins"), ["README.md: says 180 built-in plugins, there are 3"])
        self.assertEqual(problems(plugins=LIST.replace("with 3", "with 4")), ["docs/PLUGINS.md: says 4 built-in plugins, there are 3"])
        self.assertEqual(problems(agents="many plugins"), ['AGENTS.md: says nowhere "3 built-in plugins"'])

    def test_the_numbers_of_the_systems_are_counted_from_the_rows(self):
        self.assertEqual(wrong(), [])
        self.assertEqual([line[:9] for line in wrong(readme=README.replace("| 1 |", "| 2 |"))], ["README.md"])
        self.assertEqual([line[:9] for line in wrong(readme=README.replace(TOTALS, "no table"))], ["README.md"])
        self.assertEqual(len(wrong(MARKED.replace("| part | - |", "| - | - |"))), 2)

    def test_the_plugins_that_work_somewhere_and_those_that_wait_are_counted_from_the_rows(self):
        list_, waits = "docs/PLUGINS.md: says", "plugins wait for a fix, there are 1"
        self.assertEqual(wrong(MARKED.replace("These 1", "These 2")), [f"{list_} ['1', '2'] {waits}"])
        self.assertEqual(wrong(MARKED.replace("the other 1", "the other 4")), [f"{list_} ['4', '1'] {waits}"])
        self.assertEqual(wrong(MARKED.replace("2 of them", "3 of them")), [f"{list_} ['3'] plugins work, there are 2"])
        self.assertEqual(wrong(readme=README.replace("2 work today", "3 work today")), ["README.md: says ['2', '3'] plugins work, there are 2"])
        self.assertEqual(wrong(readme=README.replace("### 2", "### 3")), ["README.md: says ['3', '2'] plugins work, there are 2"])
        self.assertEqual(wrong(readme=README.replace("other 1", "rest")), [f"README.md: says [] {waits}"])
        nowhere = MARKED.replace("| ✓ | ✓ | part | - |", "| - | - | - | - |")
        self.assertIn("docs/PLUGINS.md: says ['2'] plugins work, there are 1", wrong(nowhere))

    def test_a_way_through_the_settings_starts_with_the_heading_of_the_sidebar(self):
        right = "Open **User Settings > Phencord Settings > Plugins** or `Phencord Settings > Updater`."
        self.assertEqual(cpd.wrong_ways("Phencord Settings", {"a.md": right}), [])
        for way in ("User Settings > Phencord > Plugins", "`Phencord > Updater`"):
            self.assertEqual(cpd.wrong_ways("Phencord Settings", {"a.md": way}), ["a.md: Phencord > is Phencord Settings > in Discord"])

    def test_names_come_out_of_the_plugin_attribute(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            sources = {
                "clear-urls/src/lib.rs": '#[phencord_sdk::plugin(\n    id = "clearURLs",\n    name = "ClearURLs",\n)]\nstruct A;',
                "clear-urls/src/other.rs": 'const LABEL: &str = "name";',
                "oneko/src/model/mod.rs": '#[phencord_sdk::plugin_v3(id = "oneko", name = "oneko")]\nstruct B;',
            }
            for path, text in sources.items():
                file = root / "plugins/wasm" / path
                file.parent.mkdir(parents=True, exist_ok=True)
                file.write_text(text, encoding="utf-8")
            self.assertEqual(cpd.built_plugins(root), NAMES)
            (root / "plugins/wasm/oneko/src/model/mod.rs").write_text("struct B;", encoding="utf-8")
            with self.assertRaises(SystemExit):
                cpd.built_plugins(root)

    def test_the_repository_itself(self):
        texts = {path: (cpd.ROOT / path).read_text(encoding="utf-8") for path in cpd.COUNTED}
        self.assertEqual(cpd.problems(cpd.built_plugins(cpd.ROOT), texts), [])
        self.assertEqual(cpd.wrong_totals(texts), [])
        guides = {path: (cpd.ROOT / path).read_text(encoding="utf-8") for path in cpd.GUIDES}
        self.assertEqual(cpd.wrong_ways(cpd.settings_heading(cpd.ROOT), guides), [])

    def test_a_plugin_that_waits_is_still_of_use(self):
        """What Discord does itself stands in the list below them."""
        text = (cpd.ROOT / "docs/PLUGINS.md").read_text(encoding="utf-8")
        rows = [line for line in text.partition("## Waiting for a fix")[2].partition("\n## ")[0].splitlines() if line.startswith("| **")]
        self.assertEqual(len([row for row in rows if "**DontRoundMyTimestamps**" in row]), 1)
        self.assertEqual([row for row in rows if "Discord now does" in row], [])


if __name__ == "__main__":
    unittest.main()
