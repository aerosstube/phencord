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


def problems(plugins=LIST, readme="There are 3 built-in plugins.", agents="runs **3 built-in plugins** in all"):
    return cpd.problems(NAMES, {"README.md": readme, cpd.LIST: plugins, "AGENTS.md": agents})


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


if __name__ == "__main__":
    unittest.main()
