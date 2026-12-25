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

# Three pictures below their spools. The steps say what happens one after the other: somebody chooses a picture, its file is
# ready, it has come through. It prints the classes of the pictures after every step.
CHOICE = """
const [script, steps, isCalm] = [require('fs').readFileSync(process.argv[1], 'utf8'), process.argv[2].split(' '), process.argv[3] === 'calm'];
const listed = () => { const names = new Set(); return { names, add: (...more) => more.forEach((name) => names.add(name)), remove: (...less) => less.forEach((name) => names.delete(name)) }; };
const inputs = [{ checked: true }, { checked: false }, { checked: false }], waiting = {}, long = [];
const later = (name) => new Promise((ok) => (waiting[name] = [...(waiting[name] ?? []), ok]));
const pictures = inputs.map((_, i) => ({ classList: listed(), decode: () => later(`ready${i}`), animate: (_, { duration }) => (long.push(duration), { finished: later(`done${i}`) }) }));
const stack = { children: pictures, classList: listed() };
const choice = { querySelector: () => stack, querySelectorAll: () => inputs, addEventListener(name, run) { this[name] = run; } };
const document = { querySelector: () => null, querySelectorAll: (selector) => (selector === '.choice' ? [choice] : []) }, page = {};
new Function('document', 'navigator', 'matchMedia', 'addEventListener', script)(document, { userAgent: '' }, () => ({ matches: isCalm }), (name, run) => (page[name] = run));
(async () => {
  const seen = [], see = () => seen.push(pictures.map((picture) => [...picture.classList.names].join(' ')));
  see();
  for (const step of steps) {
    const which = step.at(-1);
    if (step.startsWith('choose')) {
      inputs.forEach((input, i) => (input.checked = i === +which));
      (step.startsWith('chooseback') ? page.pageshow : choice.change)();
    } else (waiting[step] ?? []).splice(0).forEach((ok) => ok());
    await new Promise((ok) => setImmediate(ok));
    see();
  }
  console.log(JSON.stringify({ seen, long, stack: [...stack.classList.names] }));
})();
"""
FIRST, SECOND, THIRD = ["shown", "", ""], ["", "shown", ""], ["", "", "shown"]


@unittest.skipUnless(shutil.which("node"), "site.js needs Node.js to run")
class ChoiceTests(unittest.TestCase):
    def see(self, steps, motion="any"):
        done = subprocess.run(["node", "-e", CHOICE, str(SITE_JS), steps, motion], capture_output=True, text=True, encoding="utf-8", timeout=60)
        self.assertEqual(done.returncode, 0, done.stderr)
        return json.loads(done.stdout)

    def test_the_picture_before_stays_until_the_new_one_has_come_through(self):
        answer = self.see("choose1 ready1 done1")
        self.assertEqual(answer["seen"], [FIRST, FIRST, ["shown", "shown coming", ""], SECOND])
        self.assertEqual((answer["stack"], answer["long"]), (["fades"], [250]))

    def test_only_the_last_of_several_quick_choices_comes_through(self):
        coming = ["shown", "shown coming", ""]
        self.assertEqual(self.see("choose1 ready1 choose2 ready2 choose0 ready0 done1 done0")["seen"], [FIRST, FIRST, coming, coming, coming, coming, coming, ["shown coming", "shown", ""], FIRST])

    def test_a_slow_file_does_not_hold_up_the_next_choice(self):
        self.assertEqual(self.see("choose1 choose2 ready2 done2 ready1")["seen"], [FIRST, FIRST, FIRST, ["shown", "", "shown coming"], THIRD, THIRD])

    def test_the_way_back_to_the_picture_that_is_just_coming(self):
        self.assertEqual(self.see("choose1 ready1 choose0 ready0 choose1 ready1 done1")["seen"][-1], SECOND)

    def test_a_choice_that_the_browser_brings_back_is_shown(self):
        self.assertEqual(self.see("chooseback2 ready2 done2")["seen"][-1], THIRD)

    def test_people_who_asked_for_less_motion_get_it_at_once(self):
        self.assertEqual(self.see("choose1 ready1 done1", "calm")["long"], [0])


if __name__ == "__main__":
    unittest.main()
