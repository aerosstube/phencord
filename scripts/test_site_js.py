import json
import shutil
import subprocess
import unittest
from pathlib import Path

SITE_JS = Path(__file__).resolve().parent.parent / "docs" / "site" / "site.js"
BIRD_JS = Path(__file__).resolve().parent.parent / "docs" / "site" / "bird.js"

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
# somewhere, it is let go, and some milliseconds pass. It prints the place that the cord gets, where one sees it after every
# step, every way that it glides, in hundredths of the width and in milliseconds, and where the browser thinks that it is.
COMPARE = """
const [script, steps, isCalm] = [require('fs').readFileSync(process.argv[1], 'utf8'), process.argv[2].split(' '), process.argv[3] === 'calm'];
const exact = (number) => +number.toFixed(3), places = [], glides = [], seen = [], running = new Set();
let to = 66, now = 1000;
// The youngest one counts, and when it ends an older one that still runs counts again.
const rest = () => [...running].filter((glide) => now < glide.end).map(({ way, end, long }) => (way * (end - now)) / long).at(-1) ?? 0;
const frame = {
  style: { setProperty: (name, value) => places.push((to = +value)) },
  animate({ '--rest': way }, { duration }) {
    const glide = { way: way[0], long: duration, end: now + duration };
    glides.push([...way, duration].map(exact)), running.add(glide);
    return { cancel: () => running.delete(glide) };
  },
};
const input = { value: '46', parentElement: frame, addEventListener(name, run) { this[name] = run; } };
const document = { querySelector: () => null, querySelectorAll: (selector) => (selector === '.compare input' ? [input] : []) };
const look = (element) => ({ getPropertyValue: (name) => (element === frame ? ` ${name === '--to' ? to : rest()}` : '') });
new Function('document', 'navigator', 'matchMedia', 'getComputedStyle', 'performance', script)(document, { userAgent: '' }, () => ({ matches: isCalm }), look, { now: () => now });
const first = +input.value;
for (const step of steps) {
  const [what, where] = step.split(':');
  if (what === 'wait') now += +where;
  else if (what === 'pull') (input.value = where), input.input();
  else if (what === 'mouse' || what === 'touch') input.pointerdown({ pointerType: what });
  else input[what]();
  seen.push(exact(to + rest()));
}
console.log(JSON.stringify({ first, places, seen, glides, last: +input.value }));
"""


@unittest.skipUnless(shutil.which("node"), "site.js needs Node.js to run")
class CompareTests(unittest.TestCase):
    def see(self, steps, motion="any"):
        done = subprocess.run(["node", "-e", COMPARE, str(SITE_JS), steps, motion], capture_output=True, text=True, encoding="utf-8", timeout=60)
        self.assertEqual(done.returncode, 0, done.stderr)
        return json.loads(done.stdout)

    def test_a_click_makes_the_cord_glide_and_then_it_goes_along_with_the_hand(self):
        answer = self.see("mouse pull:20 wait:125 wait:125 pull:20.4 pull:21.75 change")
        self.assertEqual((answer["first"], answer["last"], answer["glides"]), (66, 21.75, [[46, 0, 250]]))
        self.assertEqual((answer["places"], answer["seen"]), ([20, 20.4, 21.75], [66, 66, 43, 20, 20.4, 21.75, 21.75]))

    def test_a_hand_on_the_cord_moves_it_at_once(self):
        self.assertEqual(self.see("mouse pull:66.2 wait:8 pull:67 wait:8 pull:70 pull:90")["seen"], [66, 66, 66.2, 67, 67, 70, 90])

    def test_every_key_makes_it_glide(self):
        self.assertEqual(self.see("pull:67 change wait:250 pull:68 change wait:250 pull:78 change")["glides"], [[-1, 0, 250], [-1, 0, 250], [-10, 0, 250]])

    def test_a_key_makes_it_glide_after_a_hand_that_changed_nothing(self):
        for hand in ("mouse", "mouse pull:90 pull:66 wait:250", "touch pointercancel", "touch pull:24.6 pointercancel"):
            answer = self.see(f"{hand} keydown pull:67 change")
            self.assertEqual((answer["places"][-1], answer["glides"][-1]), (67, [-1, 0, 250]), hand)

    def test_the_next_click_makes_it_glide_even_when_the_last_one_changed_nothing(self):
        self.assertEqual(self.see("mouse pull:50 wait:250 pull:66 mouse pull:40")["glides"], [[16, 0, 250], [26, 0, 250]])

    def test_a_cord_on_its_way_goes_on_from_where_it_is(self):
        answer = self.see("mouse pull:20 change wait:125 mouse pull:80 wait:250")
        self.assertEqual((answer["seen"], answer["glides"]), ([66, 66, 66, 43, 43, 43, 80], [[46, 0, 250], [-37, 0, 250]]))

    def test_a_hand_that_catches_the_cord_on_its_way_keeps_it(self):
        self.assertEqual(self.see("mouse pull:20 change wait:125 mouse pull:43 wait:25 pull:44")["seen"], [66, 66, 66, 43, 43, 43, 43, 44])

    def test_a_hand_that_goes_on_meanwhile_gets_the_cord_at_the_same_time(self):
        """It neither jumps nor flies past the hand."""
        answer = self.see("mouse pull:10 wait:50 pull:90 wait:100 pull:100 wait:50 pull:99 wait:50 pull:30")
        self.assertEqual(answer["seen"], [66, 66, 54.8, 54.8, 72.4, 72.4, 86.2, 86.2, 99, 30])
        self.assertEqual([glide[2] for glide in answer["glides"]], [250, 200, 100, 50])

    def test_a_finger_that_scrolls_the_page_leaves_the_cord_alone(self):
        for end in ("pointercancel", "pointercancel change"):
            answer = self.see(f"touch pull:24.6 {end}")
            self.assertEqual((answer["places"], answer["glides"], answer["last"]), ([], [], 66))

    def test_a_finger_pulls_the_cord_or_taps_somewhere(self):
        pulled, tapped = self.see("touch pull:64 pull:61 pull:59 wait:125 change"), self.see("touch pull:83 change")
        self.assertEqual((pulled["places"], pulled["seen"][-1], pulled["glides"][0]), ([61, 59], 59, [5, 0, 125]))
        self.assertEqual((tapped["places"], tapped["glides"]), ([83], [[-17, 0, 250]]))

    def test_the_mouse_and_the_keys_work_after_a_finger(self):
        self.assertEqual(self.see("touch pull:24.6 pointercancel mouse pull:30 pull:31 change pull:32 change")["places"], [30, 31, 32])

    def test_people_who_asked_for_less_motion_see_the_cord_there_at_once(self):
        answer = self.see("mouse pull:20 pull:80", "calm")
        self.assertEqual((answer["seen"], answer["glides"]), ([66, 20, 80], []))


# Headless Node harness for docs/site/bird.js (ES module) with controllable DOM, rAF, observers, and WASM mock.
BIRD = """
import { pathToFileURL } from 'node:url';
const [file, scenario] = process.argv.slice(1);
const calls = [], events = [], fetches = [], rafQueue = new Map(), listeners = { win: {}, doc: {} };
let nextRaf = 1, nowMs = 1000, movingFrames = scenario === 'moving' ? 3 : 1, palette = 0, w = 860, h = 620, dpr = 2;
let rect = scenario === 'offscreen' ? { left: 0, top: 2000, width: 860, height: 620, bottom: 2620, right: 860 } : { left: 10, top: 20, width: 860, height: 620, bottom: 640, right: 870 };
let visibility = 'visible', isCalm = scenario === 'calm', resizeCb = null, ioCb = null, dprListeners = [];

const makeEl = (tag) => {
  const el = {
    tagName: tag.toUpperCase(), dataset: {}, style: {}, children: [], _ev: {},
    setAttribute(k, v) { this[k] = v; },
    appendChild(child) { this.children.push(child); child.parent = this; return child; },
    remove() { if (this.parent) this.parent.children = this.parent.children.filter((c) => c !== this); },
    getBoundingClientRect: () => rect,
    addEventListener(n, fn) { (this._ev[n] ??= []).push(fn); },
    removeEventListener(n, fn) { this._ev[n] = (this._ev[n] ?? []).filter((f) => f !== fn); },
    dispatchEvent(ev) { events.push([ev.type, ev.detail]); return true; },
    getContext: () => ({ putImageData: (...a) => calls.push(['putImageData', a[1], a[2]]) }),
  };
  return el;
};
const host = makeEl('DIV');
host.dataset.bird = '';
const fallback = makeEl('IMG');
host.appendChild(fallback);

globalThis.CustomEvent = class { constructor(type, opts = {}) { this.type = type; this.detail = opts.detail; } };
globalThis.ImageData = class { constructor(data, width, height) { this.data = data; this.width = width; this.height = height; } };
globalThis.requestAnimationFrame = (cb) => { const id = nextRaf++; rafQueue.set(id, cb); return id; };
globalThis.cancelAnimationFrame = (id) => { rafQueue.delete(id); };
globalThis.performance = { now: () => nowMs };
globalThis.getComputedStyle = () => ({ position: 'static' });
globalThis.ResizeObserver = class { constructor(cb) { resizeCb = cb; } observe() {} disconnect() { calls.push(['ro.disconnect']); } };
globalThis.IntersectionObserver = class { constructor(cb) { ioCb = cb; } observe() {} disconnect() { calls.push(['io.disconnect']); } };
globalThis.matchMedia = (q) => ({
  matches: q.includes('reduced-motion') ? isCalm : true,
  addEventListener: (_n, fn) => { if (q.includes('resolution')) dprListeners.push(fn); },
  removeEventListener: () => {},
});
globalThis.window = {
  get devicePixelRatio() { return dpr; },
  innerWidth: 1280, innerHeight: 800,
  addEventListener: (n, fn) => { (listeners.win[n] ??= []).push(fn); },
};
globalThis.document = {
  baseURI: 'https://phencord.com/',
  readyState: scenario === 'defer' ? 'interactive' : 'complete',
  get visibilityState() { return visibility; },
  createElement: makeEl,
  querySelector: () => null,
  querySelectorAll: (sel) => (sel === '[data-bird]' ? [host] : []),
  addEventListener: (n, fn) => { (listeners.doc[n] ??= []).push(fn); },
  removeEventListener: (n, fn) => { listeners.doc[n] = (listeners.doc[n] ?? []).filter((f) => f !== fn); },
};
globalThis.fetch = async (url) => {
  fetches.push(url);
  if (scenario === '404') return { ok: false, status: 404 };
  return { ok: true, status: 200, clone() { return this; }, arrayBuffer: async () => new ArrayBuffer(8) };
};
if (scenario === 'no-wasm') {
  delete globalThis.WebAssembly;
} else {
  const mem = new WebAssembly.Memory({ initial: 64 });
  const exports = {
    memory: mem,
    bird_new: (calm) => (calls.push(['new', calm]), 1),
    bird_free: (id) => calls.push(['free', id]),
    bird_set_calm: (_h, c) => calls.push(['calm', c]),
    bird_resize: (_h, rw, rh, rd) => { w = Math.round(rw * rd); h = Math.round(rh * rd); calls.push(['resize', rw, rh, +rd.toFixed(2)]); },
    bird_show_preset: (_h, p, inst) => calls.push(['preset', p, inst]),
    bird_set_look: (...a) => calls.push(['look', ...a.slice(1)]),
    bird_start_laying: (_h, d, s) => { movingFrames = 2; calls.push(['startLaying', d, s]); },
    bird_set_share: (_h, sh, sl, d) => { movingFrames = 1; calls.push(['setShare', sh, sl, d]); },
    bird_fly: () => { movingFrames = 2; calls.push(['fly']); },
    bird_land: () => { movingFrames = 1; calls.push(['land']); },
    bird_next_dye: () => { palette = (palette + 1) % 4; movingFrames = 1; calls.push(['nextDye', palette]); return palette; },
    bird_set_palette: (_h, idx) => { palette = idx % 4; calls.push(['setPalette', palette]); return palette; },
    bird_set_lost_pins: (_h, n) => { movingFrames = 1; calls.push(['lostPins', n]); },
    bird_set_unplugged: (_h, u, s) => { movingFrames = 1; calls.push(['unplugged', u, s]); },
    bird_set_knot: (_h, k) => { movingFrames = 1; calls.push(['knot', k]); },
    bird_set_eager: (_h, e) => { movingFrames = 1; calls.push(['eager', e]); },
    bird_play_chord: (_h, st, sc, ft) => { movingFrames = 1; calls.push(['chord', st, sc, ft]); },
    bird_pluck_stage: (_h, ...a) => { movingFrames = 1; calls.push(['pluck', ...a]); return 1; },
    bird_pointer_move: (_h, x, y) => { calls.push(['move', x, y]); if (x > 100 && x < 200) { movingFrames = 1; return 3; } return 0; },
    bird_pointer_leave: () => calls.push(['leave']),
    bird_click: (_h, x, y) => { calls.push(['click', x, y]); if (x > 100 && x < 200) { palette = (palette + 1) % 4; movingFrames = 1; return 1; } return 0; },
    bird_advance: (_h, dt) => { calls.push(['advance', +dt.toFixed(4)]); const m = movingFrames > 0 ? 1 : 0; if (movingFrames > 0) movingFrames -= 1; return m | 2; },
    bird_pixels_ptr: () => 0,
    bird_pixels_len: () => Math.min(w * h * 4, mem.buffer.byteLength),
    bird_width: () => w,
    bird_height: () => h,
    bird_laid_share: () => 1,
    bird_dyed_share: () => 1,
    bird_palette: () => palette,
    bird_away_pins: () => 0,
    bird_lift: () => 0,
    bird_is_over_bird: () => 0,
    bird_is_flown: () => 0,
    bird_is_calm: () => (isCalm ? 1 : 0),
  };
  globalThis.WebAssembly = {
    compileStreaming: async () => ({}),
    compile: async () => ({}),
    instantiate: async () => ({ exports }),
  };
}

const flush = async () => { for (let i = 0; i < 6; i++) await new Promise((r) => setTimeout(r, 0)); };
const stepRaf = () => {
  const list = [...rafQueue.entries()];
  rafQueue.clear();
  nowMs += 16;
  for (const [, fn] of list) fn(nowMs);
  return list.length;
};

const mod = await import(pathToFileURL(file).href);
const bird = mod.getBird(host);
await flush();

if (scenario === 'no-wasm' || scenario === 'calm' || scenario === '404') {
  const st = await bird.getState();
  console.log(JSON.stringify({ mode: host.dataset.birdMode, ready: host.dataset.birdReady ?? null, fallbackVis: fallback.style.visibility ?? '', fetches: fetches.length, children: host.children.length, stateMode: st.mode }));
} else if (scenario === 'defer') {
  const beforeLoad = fetches.length;
  for (const fn of listeners.win.load ?? []) fn();
  await flush();
  const afterLoad = fetches.length;
  const ran = stepRaf();
  console.log(JSON.stringify({ beforeLoad, afterLoad, ran, ready: host.dataset.birdReady, fallbackVis: fallback.style.visibility, events: events.map((e) => e[0]) }));
} else if (scenario === 'offscreen') {
  const initialRafs = rafQueue.size;
  ioCb([{ isIntersecting: true }]);
  const afterEnterRafs = rafQueue.size;
  stepRaf();
  console.log(JSON.stringify({ initialRafs, afterEnterRafs, ready: host.dataset.birdReady }));
} else if (scenario === 'moving') {
  const r1 = stepRaf();
  visibility = 'hidden';
  for (const fn of listeners.doc.visibilitychange ?? []) fn();
  const hiddenRafs = rafQueue.size;
  visibility = 'visible';
  for (const fn of listeners.doc.visibilitychange ?? []) fn();
  const resumedRafs = rafQueue.size;
  ioCb([{ isIntersecting: false }]);
  const awayRafs = rafQueue.size;
  ioCb([{ isIntersecting: true }]);
  stepRaf();
  stepRaf();
  stepRaf();
  const settledRafs = rafQueue.size;
  console.log(JSON.stringify({ r1, hiddenRafs, resumedRafs, awayRafs, settledRafs }));
} else if (scenario === 'controls') {
  bird.startLaying({ dyed: true, slack: 0.2 });
  bird.setShare(0.4, { slack: 0.5, dyed: 0 });
  bird.fly();
  bird.land();
  bird.nextDye();
  bird.setLostPins(2);
  bird.setUnplugged(true, 0.45);
  bird.setKnot(true);
  bird.setEager(true);
  stepRaf();
  const canvas = host.children.find((c) => c.tagName === 'CANVAS');
  // Mouse move over bird + click; then drag >= 14px should NOT click.
  canvas._ev.pointermove.forEach((f) => f({ clientX: 160, clientY: 120, pointerType: 'mouse' }));
  const cursorOver = canvas.style.cursor;
  canvas._ev.pointerdown.forEach((f) => f({ clientX: 160, clientY: 120, pointerType: 'mouse' }));
  canvas._ev.click.forEach((f) => f({ clientX: 162, clientY: 121, pointerType: 'mouse' }));
  canvas._ev.pointerdown.forEach((f) => f({ clientX: 160, clientY: 120, pointerType: 'mouse' }));
  canvas._ev.click.forEach((f) => f({ clientX: 200, clientY: 120, pointerType: 'mouse' }));
  // Touch drag plucks and does NOT click; short touch tap clicks and leaves pointer.
  canvas._ev.pointerdown.forEach((f) => f({ clientX: 140, clientY: 120, pointerType: 'touch' }));
  canvas._ev.pointermove.forEach((f) => f({ clientX: 180, clientY: 120, pointerType: 'touch' }));
  canvas._ev.pointerup.forEach((f) => f({ clientX: 180, clientY: 120, pointerType: 'touch' }));
  canvas._ev.pointerdown.forEach((f) => f({ clientX: 150, clientY: 120, pointerType: 'touch' }));
  canvas._ev.pointerup.forEach((f) => f({ clientX: 152, clientY: 121, pointerType: 'touch' }));
  // Resize and DPR change.
  rect = { left: 0, top: 0, width: 600, height: 400, bottom: 400, right: 600 };
  dpr = 1;
  resizeCb();
  for (const fn of dprListeners.splice(0)) fn();
  bird.destroy();
  console.log(JSON.stringify({
    cursorOver,
    calls: calls.map((c) => c[0]),
    clicks: calls.filter((c) => c[0] === 'click'),
    resizes: calls.filter((c) => c[0] === 'resize'),
    dyeEvents: events.filter((e) => e[0] === 'bird:dye').length,
    fallbackAfterDestroy: fallback.style.visibility,
  }));
}
"""


@unittest.skipUnless(shutil.which("node"), "bird.js needs Node.js to run")
class BirdTests(unittest.TestCase):
    def run_bird(self, scenario):
        done = subprocess.run(["node", "--input-type=module", "-e", BIRD, str(BIRD_JS), scenario], capture_output=True, text=True, encoding="utf-8", timeout=60)
        self.assertEqual(done.returncode, 0, done.stderr)
        return json.loads(done.stdout)

    def test_static_fallback_stays_without_wasm_or_under_reduced_motion_or_on_404(self):
        for scenario, mode, expected_fetches in (("no-wasm", "no-wasm", 0), ("calm", "still", 0), ("404", "fallback", 1)):
            seen = self.run_bird(scenario)
            self.assertEqual(seen["mode"], mode, scenario)
            self.assertEqual(seen["stateMode"], mode, scenario)
            self.assertIsNone(seen["ready"], scenario)
            self.assertEqual(seen["fallbackVis"], "", scenario)
            self.assertEqual(seen["fetches"], expected_fetches, scenario)
            self.assertEqual(seen["children"], 1, scenario)

    def test_wasm_loads_only_after_page_load_and_hides_fallback_on_first_frame(self):
        seen = self.run_bird("defer")
        self.assertEqual((seen["beforeLoad"], seen["afterLoad"], seen["ran"]), (0, 1, 1))
        self.assertEqual((seen["ready"], seen["fallbackVis"]), ("1", "hidden"))
        self.assertIn("bird:ready", seen["events"])

    def test_zero_frames_when_offscreen_hidden_or_settled(self):
        off = self.run_bird("offscreen")
        self.assertEqual((off["initialRafs"], off["afterEnterRafs"], off["ready"]), (0, 1, "1"))
        mov = self.run_bird("moving")
        self.assertEqual((mov["r1"], mov["hiddenRafs"], mov["resumedRafs"], mov["awayRafs"], mov["settledRafs"]), (1, 0, 1, 0, 0))

    def test_handles_pointer_touch_resize_and_destroy(self):
        seen = self.run_bird("controls")
        self.assertEqual(seen["cursorOver"], "pointer")
        for expected in ("startLaying", "setShare", "fly", "land", "nextDye", "lostPins", "unplugged", "knot", "eager", "leave", "free", "ro.disconnect", "io.disconnect"):
            self.assertIn(expected, seen["calls"])
        # Exactly 2 clicks: mouse click at (152, 101) and short touch tap at (142, 101); long mouse drag and touch swipe must not click.
        self.assertEqual(seen["clicks"], [["click", 152, 101], ["click", 142, 101]])
        self.assertGreaterEqual(seen["dyeEvents"], 3)
        self.assertIn(["resize", 600, 400, 1], seen["resizes"])
        self.assertEqual(seen["fallbackAfterDestroy"], "")


if __name__ == "__main__":
    unittest.main()
