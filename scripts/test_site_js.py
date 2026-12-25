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

    def test_the_same_picture_chosen_again_before_it_is_there(self):
        for steps in ("choose1 choose0 choose1 ready1 done1", "choose1 chooseback1 ready1 done1", "choose1 ready1 choose2 ready2 choose0 ready0 choose2 ready2 done1 done2"):
            self.assertEqual(self.see(steps)["seen"][-1], THIRD if steps.endswith("2") else SECOND, steps)

    def test_a_choice_that_the_browser_brings_back_is_shown(self):
        self.assertEqual(self.see("chooseback2 ready2 done2")["seen"][-1], THIRD)

    def test_people_who_asked_for_less_motion_get_it_at_once(self):
        self.assertEqual(self.see("choose1 ready1 done1", "calm")["long"], [0])


# The comparison with its cord at 66 hundredths. The steps say what happens: the mouse or a finger goes down, it pulls the cord
# somewhere, it is let go, and how far the cord still is from its place on the way there. It prints every place that the cord
# got, every way that it glides, in hundredths of the width and in milliseconds, and where the browser thinks that it is.
COMPARE = """
const [script, steps, isCalm] = [require('fs').readFileSync(process.argv[1], 'utf8'), process.argv[2].split(' '), process.argv[3] === 'calm'];
const style = { '--to': 66, '--rest': 0 }, places = [], glides = [];
const frame = {
  style: { setProperty: (name, value) => places.push([name, (style[name] = +value)]) },
  animate: ({ '--rest': way }, { duration }) => glides.push([...way, duration]),
};
const input = { value: '46', parentElement: frame, addEventListener(name, run) { this[name] = run; } };
const document = { querySelector: () => null, querySelectorAll: (selector) => (selector === '.compare input' ? [input] : []) };
const look = (element) => ({ getPropertyValue: (name) => (element === frame ? ` ${style[name]}` : '') });
new Function('document', 'navigator', 'matchMedia', 'getComputedStyle', script)(document, { userAgent: '' }, () => ({ matches: isCalm }), look);
const first = +input.value;
for (const step of steps) {
  const [what, where] = step.split(':');
  if (what === 'way') style['--rest'] = +where;
  else if (what === 'pull') (input.value = where), input.input();
  else if (what === 'mouse' || what === 'touch') input.pointerdown({ pointerType: what });
  else input[what]();
}
console.log(JSON.stringify({ first, places: places.map(([name, place]) => (name === '--to' ? place : name)), glides, last: +input.value }));
"""


@unittest.skipUnless(shutil.which("node"), "site.js needs Node.js to run")
class CompareTests(unittest.TestCase):
    def see(self, steps, motion="any"):
        done = subprocess.run(["node", "-e", COMPARE, str(SITE_JS), steps, motion], capture_output=True, text=True, encoding="utf-8", timeout=60)
        self.assertEqual(done.returncode, 0, done.stderr)
        return json.loads(done.stdout)

    def test_a_click_makes_the_cord_glide_and_then_it_goes_along_with_the_hand(self):
        self.assertEqual(self.see("mouse pull:20 pull:20.4 pull:21.75 change"), {"first": 66, "places": [20, 20.4, 21.75], "glides": [[46, 0, 250]], "last": 21.75})

    def test_every_key_makes_it_glide(self):
        self.assertEqual(self.see("pull:67 change pull:68 change pull:78 change")["glides"], [[-1, 0, 250], [-1, 0, 250], [-10, 0, 250]])

    def test_the_next_click_makes_it_glide_even_when_the_last_one_changed_nothing(self):
        self.assertEqual(self.see("mouse pull:70 pull:66 mouse pull:60")["glides"], [[-4, 0, 250], [6, 0, 250]])

    def test_a_cord_on_its_way_goes_on_from_where_it_is(self):
        self.assertEqual(self.see("mouse pull:20 change way:30 mouse pull:80")["glides"], [[46, 0, 250], [-30, 0, 250]])

    def test_a_finger_that_scrolls_the_page_leaves_the_cord_alone(self):
        for end in ("pointercancel", "pointercancel change"):
            self.assertEqual(self.see(f"touch pull:24.6 {end}"), {"first": 66, "places": [], "glides": [], "last": 66})

    def test_a_finger_pulls_the_cord_or_taps_somewhere(self):
        pulled, tapped = self.see("touch pull:64 pull:60 pull:59 change"), self.see("touch pull:83 change")
        self.assertEqual((pulled["places"], pulled["glides"]), ([60, 59], [[6, 0, 250]]))
        self.assertEqual((tapped["places"], tapped["glides"]), ([83], [[-17, 0, 250]]))

    def test_the_mouse_and_the_keys_work_after_a_finger(self):
        self.assertEqual(self.see("touch pull:24.6 pointercancel mouse pull:30 pull:31 change pull:32 change")["places"], [30, 31, 32])

    def test_people_who_asked_for_less_motion_see_the_cord_there_at_once(self):
        self.assertEqual(self.see("mouse pull:20", "calm")["glides"], [[46, 0, 0]])


if __name__ == "__main__":
    unittest.main()
