import json
import shutil
import subprocess
import unittest
from pathlib import Path

SITE_JS = Path(__file__).resolve().parent.parent / "docs" / "site" / "site.js"

# A page with one command and one address of a theme, and a browser around it. It prints what the visitor sees.
PAGE = """
const [script, clipboard] = [require('fs').readFileSync(process.argv[1], 'utf8'), process.argv[2]];
const buttons = [], copied = [], timers = [], classes = [];
const element = (text) => ({
  textContent: text,
  classList: { add: (name) => classes.push(name) },
  after: (button) => buttons.push(button),
  closest: () => element(''),
  parentElement: { after: (button) => buttons.push(button) },
  addEventListener(name, run) { this[name] = run; },
});
const found = { '.steps pre code': element(' command '), '.addresses code': element(' address ') };
const document = {
  querySelector: () => null,
  querySelectorAll: (selector) => Object.keys(found).filter((name) => selector.startsWith(name)).map((name) => found[name]),
  createElement: () => element(''),
};
const navigator = { userAgent: '' };
if (clipboard !== 'none') navigator.clipboard = { writeText: async (text) => {
  if (clipboard === 'refuses') throw new Error('NotAllowedError');
  copied.push(text);
} };
new Function('document', 'navigator', 'setTimeout', script)(document, navigator, (run, wait) => timers.push([run, wait]));
(async () => {
  const words = () => buttons.map((button) => button.textContent);
  const before = words();
  for (const button of buttons) await button.click();
  const after = words(), waits = timers.map(([, wait]) => wait);
  for (const [run] of timers) run();
  console.log(JSON.stringify({ before, after, waits, later: words(), copied, classes }));
})();
"""


@unittest.skipUnless(shutil.which("node"), "site.js needs Node.js to run")
class CopyButtonTests(unittest.TestCase):
    def click(self, clipboard):
        done = subprocess.run(["node", "-e", PAGE, str(SITE_JS), clipboard], capture_output=True, text=True, encoding="utf-8", timeout=60)
        self.assertEqual(done.returncode, 0, done.stderr)
        return json.loads(done.stdout)

    def test_a_click_copies_and_says_so_for_two_seconds(self):
        words = ["Copy", "Copy address"]
        self.assertEqual(
            self.click("works"),
            {"before": words, "after": ["Copied", "Copied"], "waits": [2000, 2000], "later": words, "copied": ["command", "address"], "classes": ["copied"]},
        )

    def test_a_refusal_gets_an_answer(self):
        seen = self.click("refuses")
        self.assertEqual((seen["after"], seen["waits"], seen["copied"]), (["Not copied", "Not copied"], [2000, 2000], []))
        self.assertEqual(seen["later"], seen["before"])

    def test_without_a_clipboard_the_addresses_stay_in_sight(self):
        seen = self.click("none")
        self.assertEqual((seen["before"], seen["classes"]), ([], []))


if __name__ == "__main__":
    unittest.main()
