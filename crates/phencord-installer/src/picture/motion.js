// Moves the picture to what should be seen. Nobody knows how long a step of the
// installation takes, in which order the answers come, or when the next command
// is given. So there is no script here: installer.js says what should be seen,
// and every part goes there by itself from wherever it is.
const calm = matchMedia('(prefers-reduced-motion: reduce)');

const QUIET = {
  laid: 1, // share of the bird that is there, null leaves it as it is
  slack: 0, // how loose the cords hang
  dyed: 0, // share of the cords that have a color
  palette: null, // null is the one the person has chosen
  brass: false,
  card: 1, // color that waits on the card
  lost: 0, // pins that are missing, up to three
  knot: false, // something went wrong
  unplugged: false, // the free cord has come off the card
  flying: false,
  // What goes on by itself while the program works: 'tighten', 'color', 'bleach'.
  work: '',
};
let goal = { ...QUIET, laid: 0 };
let ownPalette = 0;
let finale = false; // the work was a success, play all strings when it is done

const soil = (...names) => names.forEach((name) => dirty.add(name));
const approach = (value, to, step) => (value < to ? Math.min(to, value + step) : Math.max(to, value - step));
// Without motion everything is where it should be at once.
const pace = (speed) => (calm.matches ? 1e6 : speed);

// Moves `pic[key]`, returns true as long as it is on the way.
function move(key, to, speed, dt, ...layerNames) {
  if (pic[key] === to) return false;
  pic[key] = approach(pic[key], to, pace(speed) * dt);
  soil(...layerNames);
  return true;
}

// Work whose end nobody knows: fast in the beginning, then slower and slower,
// and never done. Half of it after 8 seconds, three quarters after half a minute.
const creep = (share) => Math.max(0, 0.96 - share) ** 2 / 7.7;

const allLaid = () => pic.laid >= STRETCHES;
const allTight = () => pic.tight >= STRETCHES;
// The main button is under the pointer: the picture shows what it is going to do.
const isEager = () => hover.main > 0 && !goal.work && !calm.matches;

// ---- Strings ----

const chords = [];
// Runs over all strings, from the beak to the tail or the other way round.
function playChord(strength, seconds, fromTail = false) {
  if (!calm.matches) chords.push({ strength, seconds, fromTail, at: 0 });
  wake();
}

function swingStrings(dt) {
  for (const chord of chords) {
    const from = Math.floor(chord.at);
    chord.at = Math.min(STRETCHES, chord.at + (STRETCHES * dt) / chord.seconds);
    for (let k = from; k < Math.floor(chord.at); k++) {
      const i = chord.fromTail ? k : STRETCHES - 1 - k;
      if (i < pic.resting)
        swing[i] = Math.max(swing[i], chord.strength * clamp(bird.length[i] / 170, 0.15, 1));
    }
  }
  while (chords.length && chords[0].at >= STRETCHES) chords.shift();

  let moving = chords.length > 0;
  const fade = Math.exp(-dt * 4.6);
  for (let i = 0; i < pic.laid; i++) {
    if (!swing[i]) continue;
    swing[i] = swing[i] * fade < 0.12 ? 0 : swing[i] * fade;
    soil(i < pic.resting ? 'cords' : 'live');
    moving = true;
  }
  return moving;
}

// ---- The bird ----

function prepareBoard(dt) {
  if (pic.flown) return false;
  // Somebody waits for the cord already, so the pins hurry.
  const hurry = goal.laid > 0;
  const drawing = move('drawn', 1, hurry ? 2 : 0.67, dt, 'shade', 'cords');
  const fading = move('chalk', goal.laid < 1 ? 1 : 0, 3, dt, 'cords');
  if (!freeCord.points && (pic.drawn > 0.66 || hurry)) {
    hangCord(handAt());
    soil('live', 'main');
    return true;
  }
  return drawing || fading;
}

// Colors as they should be, for a bird that is not seen at the moment.
function dress() {
  pic.palette = goal.palette ?? ownPalette;
  pic.below = UNDYED;
  pic.dyed = goal.dyed * STRETCHES;
  pic.climbed = goal.dyed > 0 ? 1 : 0;
}

function string(dt) {
  if (pic.flown) {
    if (goal.flying) return false;
    // It is needed again, a new one is strung on the same pins.
    pic.flown = false;
    dress();
  }
  const to = goal.laid * STRETCHES;
  const before = Math.floor(pic.laid);
  if (pic.laid > to) {
    pic.laid = Math.max(to, pic.laid - pace(620) * dt);
    pic.resting = Math.min(pic.resting, Math.floor(pic.laid));
    if (pic.laid === 0) dress();
    soil('shade', 'cords', 'live', 'main');
    return true;
  }
  if (pic.laid < to && pic.drawn > 0.7) {
    const slowest = goal.laid < 1 ? 0.6 : 14;
    pic.laid = Math.min(to, pic.laid + pace(Math.max(slowest, (to - pic.laid) * 5)) * dt);
    for (let i = before; i < Math.floor(pic.laid); i++) {
      laidAt[i] = clock;
      slack[i] = goal.slack;
      swing[i] = calm.matches ? 0 : Math.min(5, bird.length[i] / 50);
    }
    soil('live', 'main');
    return true;
  }
  return pic.laid !== to;
}

// Stretches that were just laid tremble on a layer of their own.
function bringToRest() {
  const laid = Math.floor(pic.laid);
  const from = pic.resting;
  while (pic.resting < laid && (calm.matches || clock - laidAt[pic.resting] > 0.45)) {
    swing[pic.resting++] = 0;
  }
  if (pic.resting > from) {
    paintNewStretches(from, pic.resting);
    soil('live');
  }
  return pic.resting < laid;
}

function pullTight(dt) {
  const before = Math.floor(pic.tight);
  const working = goal.work === 'tighten';
  if (allLaid() && !allTight() && (working || !goal.slack)) {
    const speed = working ? creep(pic.tight / STRETCHES) : pace(3);
    pic.tight = Math.min(STRETCHES, pic.tight + speed * STRETCHES * dt);
  }
  for (let i = before; i < Math.floor(pic.tight); i++) {
    if (slack[i] > 0.3 && !calm.matches) swing[i] = Math.min(3.4, bird.length[i] / 70) * slack[i];
  }
  let moving = false;
  for (let i = 0; i < pic.laid; i++) {
    // Behind the hand that pulls all is tight, before it cords only get looser.
    const to = i < pic.tight ? 0 : Math.max(slack[i], goal.slack);
    if (slack[i] === to) continue;
    slack[i] = approach(slack[i], to, pace(to ? 1.6 : 7) * dt);
    moving = true;
  }
  if (moving) soil('shade', 'cords');
  return moving || (allLaid() && !allTight() && (working || !goal.slack));
}

// The work can take a minute, then the color creeps. Less than half a stretch
// is not worth painting the whole bird again.
let dyedOnBoard = 0;
function soilWhenSeen() {
  const done = pic.dyed === 0 || pic.dyed === STRETCHES;
  if (!done && Math.abs(pic.dyed - dyedOnBoard) < 0.5) return;
  dyedOnBoard = pic.dyed;
  soil('cords', 'main');
}

// A color never fades in. It comes up the free cord to the beak and runs from
// there through the whole bird, and it leaves on the same way.
function dye(dt) {
  if (!allLaid() || goal.laid < 1) return false;
  const palette = goal.palette ?? ownPalette;
  let to = goal.dyed * STRETCHES;
  if (goal.work === 'color') to = STRETCHES;
  if (goal.work === 'bleach') to = 0;

  if (palette !== pic.palette && to > 0) {
    if (pic.below !== palette) {
      // Another color: it runs over the one that is seen now.
      if (pic.dyed > STRETCHES / 2) pic.below = pic.palette;
      Object.assign(pic, { palette, dyed: 0, climbed: 0 });
    } else if (pic.dyed > 0) {
      to = 0; // back to the color from before
    } else {
      Object.assign(pic, { palette, below: UNDYED, dyed: STRETCHES, climbed: 1 });
    }
    soil('cords', 'live', 'main');
  }

  if (pic.dyed > to) {
    const speed = goal.work === 'bleach' ? creep(1 - pic.dyed / STRETCHES) : pace(0.9);
    pic.dyed = Math.max(to, pic.dyed - speed * STRETCHES * dt);
    soilWhenSeen();
    return true;
  }
  let up = 0;
  if (to > 0 || pic.dyed > 0) up = 1;
  else if (goal.knot) up = 0.25;
  else if (isEager() && !goal.unplugged) up = 0.34;
  const ready = allTight() && pic.knot === 0 && freeCord.hooked && freeCord.reach >= 1;
  if (up > pic.climbed && !ready && !goal.knot) return true;
  const climbing = move('climbed', up, 3.2, dt, 'live', 'main');
  if (pic.dyed < to && pic.climbed === 1) {
    const speed = goal.work === 'color' ? creep(pic.dyed / STRETCHES) : pace(1.6);
    pic.dyed = Math.min(to, pic.dyed + speed * STRETCHES * dt);
    soilWhenSeen();
    return true;
  }
  return climbing;
}

function tieKnot(dt) {
  const caught = goal.knot && (pic.climbed >= 0.25 || pic.laid < STRETCHES);
  const to = caught ? (isEager() ? 0.82 : 1) : 0;
  if (to && pic.knot === 0 && freeCord.points && !calm.matches) {
    for (const point of freeCord.points) point.oldX += (Math.random() - 0.5) * 16;
    freeCord.still = 0;
  }
  return move('knot', to, to > pic.knot ? 4.5 : 2.6, dt, 'live');
}

// ---- Pins that are missing ----

const firstStretchAt = LOOSE_PINS.map((pin) => bird.to.indexOf(pin));

function shakeAround(pin) {
  for (let i = 0; i < STRETCHES; i++) {
    const near = distance(pinAt(bird.to[i]), pinAt(pin)) < 60;
    if (near && !loopOf.has(i)) swing[i] = Math.max(swing[i], 3);
  }
}

let hoppedFor = 0; // seconds since the pointer came to "Repair"
function moveLoosePins(dt) {
  let moving = false;
  loosePins.forEach((loose, i) => {
    // The repair comes to them one after the other.
    const mended = goal.work === 'tighten' && pic.tight > firstStretchAt[i];
    const missing = i < goal.lost && !mended && allLaid() && pic.lift === 0;
    const own = loops.filter((loop) => loop.which === i);
    if (missing && loose.back > 0) Object.assign(loose, { out: calm.matches ? 9 : -0.5 - i * 0.25, back: 0 });
    if (missing && loose.out < 2.4) {
      const sprang = loose.out <= 0 && loose.out + dt > 0;
      loose.out += dt;
      if (sprang) {
        shakeAround(loose.pin);
        own.forEach(dropLoop);
      }
      moving = true;
    }
    if (missing) own.forEach((loop) => (loop.grip = 1 - clamp(loose.out / 0.16, 0, 1)));
    const nextInLine = i === 0 || !isAway(loosePins[i - 1]) || loosePins[i - 1].back > 0.5;
    if (!missing && loose.back < 1 && nextInLine) {
      // One that has not sprung yet just stays where it is.
      loose.back = loose.out > 0 ? approach(loose.back, 1, pace(1 / 0.55) * dt) : 1;
      moving = true;
    }
    for (const loop of own) {
      if (!missing && loose.back > 0.9 && loop.grip < 1) {
        loop.grip = approach(loop.grip, 1, pace(2.5) * dt);
        moving = true;
      }
      loop.held = smooth(loop.grip);
      if (loop.held < 1 && !calm.matches) moving = swingLoop(loop, dt) || moving;
      if (calm.matches) loop.angle = loop.rest;
    }
  });
  if (moving) soil('shade', 'cords');
  hoppedFor = goal.lost > 0 && isEager() ? hoppedFor + dt : 0;
  const hopping = hoppedFor > 0 && hoppedFor < 3;
  if (hopping) soil('cords');
  return move('hop', hopping ? 1 : 0, 6, dt, 'cords') || hopping || moving;
}
for (const loop of loops) loop.grip = 1;

// ---- Flight ----

const LEAVES_AFTER = 6.5;
const SHOULDERS = { [LEFT]: bird.leftWing.arm[0], [RIGHT]: bird.rightWing.arm[0] };
const fromShoulder = bird.x.map((_, pin) => {
  const shoulder = SHOULDERS[bird.part[pin]];
  return shoulder === undefined ? 0 : distance(pinAt(pin), pinAt(shoulder)) / 440;
});

function turnAround([cx, cy], [x, y], angle, stretch = 1) {
  const [dx, dy] = [x - cx, y - cy];
  return [
    cx + (dx * Math.cos(angle) - dy * Math.sin(angle)) * stretch,
    cy + (dx * Math.sin(angle) + dy * Math.cos(angle)) * stretch,
  ];
}

function poseBird() {
  const t = pic.airborne;
  const beatRate = TAU * 0.92;
  const lift = smooth(pic.lift);
  const wingDown = (time) => (1 - Math.cos(Math.max(0, time) * beatRate)) / 2;
  const leaving = Math.max(0, t - LEAVES_AFTER);
  const size = 1 + lift * 0.05 + leaving * 0.12;
  const right = Math.sin(t * 0.9) * 8 * lift - 30 * lift + leaving * leaving * 330 + leaving * 40;
  const bob = (wingDown(t - 0.12) - 0.5) * -26 * lift + Math.sin(t * 1.3) * 5 * lift;
  const down = bob - lift * 16 - leaving * leaving * 420 - leaving * 60;
  const root = pinAt(bird.root);
  for (let pin = 0; pin < bird.pins; pin++) {
    let point = pinAt(pin);
    const part = bird.part[pin];
    if (part === LEFT || part === RIGHT) {
      // The tips follow the arm a little later. The right wing beats less, the
      // words are below it.
      const out = fromShoulder[pin];
      const turn = 0.42 * wingDown(t) + out * 0.62 * wingDown(t - out * 0.2);
      const fold = 1 - 0.22 * out * wingDown(t - 0.1) * lift;
      point = turnAround(pinAt(SHOULDERS[part]), point, turn * lift * (part === LEFT ? -1 : 0.74), fold);
    } else if (part === TAIL) {
      const out = distance(point, root) / 260;
      point = turnAround(root, point, lift * Math.sin(t * beatRate - 1.1 - out * 1.2) * 0.13 * out);
    } else if (part === HEAD) {
      point[0] += Math.sin(t * beatRate - 0.6) * 2.5 * lift;
      point[1] += Math.sin(t * beatRate - 0.9) * 4 * lift;
    }
    birdX[pin] = 400 + (point[0] - 400) * size + right;
    birdY[pin] = 300 + (point[1] - 300) * size + down;
  }
}

function fly(dt) {
  const ready = allLaid() && allTight() && pic.dyed >= goal.dyed * STRETCHES && pic.knot === 0;
  const up = goal.flying && ready && !pic.flown && !loosePins.some(isAway);
  if (!up && pic.lift === 0) return false;
  if (calm.matches) {
    // One picture of the bird in the air instead of the flight.
    if (pic.lift === (up ? 1 : 0)) return false;
    pic.airborne = 1.45;
  }
  pic.lift = approach(pic.lift, up ? 1 : 0, pace(up ? 0.9 : 2.2) * dt);
  if (!calm.matches) pic.airborne += dt;
  if (pic.airborne > LEAVES_AFTER + (up ? 1.6 : 0)) {
    Object.assign(pic, { flown: true, lift: 0, laid: 0, resting: 0 });
    freeCord.points = null;
  }
  if (pic.lift === 0) pic.airborne = 0;
  poseBird();
  soil('shade', 'cords', 'live', 'main');
  return true;
}

// ---- The free cord and the card ----

let settledPlace = ''; // without motion the cord hangs where it belongs at once
function moveFreeCord(dt) {
  if (!freeCord.points) return false;
  const hand = handAt();
  const flying = pic.lift > 0;
  // All color goes back to the card before the cord comes off.
  const unplugged = goal.unplugged && pic.dyed === 0 && pic.climbed === 0 && allLaid();
  const how = {
    hooked: !unplugged && !(flying && pic.airborne > 0.25),
    guided: !flying && pic.laid >= GUIDED_FROM && !allLaid(),
    length: flying ? 372 : 322,
    pulled: goal.laid === 0 && isEager() ? 0.955 : 1,
  };
  if (calm.matches) {
    const place = JSON.stringify([hand, how]);
    if (place === settledPlace) return false;
    settledPlace = place;
    settleCord(hand, how);
    soil('live', 'main');
    return false;
  }
  if (!moveCord(dt, hand, how)) return false;
  soil('live');
  if (freeCord.reach < 1) soil('main');
  return true;
}

function windCard(dt) {
  let to = goal.card;
  if (goal.flying || pic.flown) to = 0;
  else if (goal.work === 'color') to = goal.card * (1 - pic.dyed / STRETCHES);
  else if (goal.work === 'tighten' && goal.dyed) to = goal.card * (1 - pic.tight / STRETCHES);
  else if (goal.work === 'bleach') to = 1 - pic.dyed / STRETCHES;
  return move('wound', to, 2, dt, 'main');
}

const hover = { main: 0, tag: 0 };
function raiseButtons(dt) {
  let moving = false;
  for (const name of ['main', 'tag']) {
    const gap = hover[name] - raised[name];
    if (gap === 0) continue;
    raised[name] = Math.abs(gap) < 0.004 ? hover[name] : raised[name] + gap * Math.min(1, pace(20) * dt);
    soil(name);
    moving = true;
  }
  return moving;
}

function endWork() {
  if (!finale || goal.work) return false;
  // Something else has happened in the meantime, there is nothing to celebrate.
  if (goal.knot || goal.lost || !goal.dyed) finale = false;
  if (!finale) return false;
  if (!allTight() || pic.dyed < goal.dyed * STRETCHES || loosePins.some(isAway)) return true;
  finale = false;
  if (!goal.flying) playChord(4, 0.9);
  return true;
}

// ---- The loop, it only runs while something moves ----

const STEPS = [
  prepareBoard,
  fly,
  string,
  bringToRest,
  pullTight,
  dye,
  tieKnot,
  moveLoosePins,
  (dt) => move('brass', goal.brass ? 1 : 0, 3, dt, 'cords', 'live'),
  swingStrings,
  moveFreeCord,
  windCard,
  raiseButtons,
  endWork,
];
let frame = 0;
let lastFrame = 0;

function wake() {
  if (frame) return;
  lastFrame = 0;
  frame = requestAnimationFrame(tick);
}

function tick(now) {
  frame = 0;
  const dt = lastFrame ? Math.min((now - lastFrame) / 1000, 0.05) : 1 / 60;
  lastFrame = now;
  clock += dt;
  let moving = false;
  for (const step of STEPS) moving = step(dt) || moving;
  paintDirty();
  if (moving && !frame) frame = requestAnimationFrame(tick);
}

function show(picture) {
  const before = goal;
  goal = { ...QUIET, ...picture };
  goal.laid ??= pic.laid / STRETCHES;
  if (goal.slack && !before.slack) pic.tight = 0;
  if (before.work && !goal.work) finale = true;
  wake();
}

// The first picture is there at once, only an empty board is prepared before
// the eyes of the person.
function showFirst(picture) {
  show(picture);
  dress();
  pic.drawn = goal.laid > 0 || calm.matches ? 1 : 0;
  pic.chalk = goal.laid < 1 ? 1 : 0;
  pic.laid = goal.laid * STRETCHES;
  pic.resting = Math.floor(pic.laid);
  pic.tight = STRETCHES;
  pic.brass = goal.brass ? 1 : 0;
  pic.wound = goal.card;
  if (goal.laid > 0) {
    settleCord(handAt(), { hooked: true });
    playChord(3, 0.8);
  }
  soil(...EVERYTHING);
}

// ---- The pointer ----

// Every stretch between two points is plucked, like the strings of a harp.
function pluck(from, to) {
  if (calm.matches || pic.lift > 0) return;
  const [dx, dy] = [to[0] - from[0], to[1] - from[1]];
  const way = Math.hypot(dx, dy);
  if (way < 0.4 || way > 260) return;
  let met = brushCord(from, to);
  for (let i = 0; i < pic.resting; i++) {
    if (hangs(i)) continue;
    const [ax, ay] = pinAt(bird.from[i]);
    const [ex, ey] = [bird.x[bird.to[i]] - ax, bird.y[bird.to[i]] - ay];
    const cross = dx * ey - dy * ex;
    if (!cross) continue;
    const onWay = ((ax - from[0]) * ey - (ay - from[1]) * ex) / cross;
    const onStretch = ((ax - from[0]) * dy - (ay - from[1]) * dx) / cross;
    if (onWay < 0 || onWay > 1 || onStretch < 0.02 || onStretch > 0.98) continue;
    const strength =
      Math.min(6.5, 1.2 + way * 0.16) * Math.sin(Math.PI * onStretch) * clamp(bird.length[i] / 150, 0.12, 1);
    if (strength <= swing[i]) continue;
    swing[i] = strength;
    // It starts to the side to which the pointer goes.
    beat[i] = (Math.PI / 2) * (dy * ex - dx * ey > 0 ? 1 : -1) - clock * pitch[i];
    met = true;
  }
  for (const loop of loops) met = brushLoop(loop, from, to) || met;
  if (met) wake();
}

function isOverBird([x, y]) {
  if (pic.lift > 0) return false;
  for (let i = 0; i < pic.resting; i++) {
    const [ax, ay] = pinAt(bird.from[i]);
    const [dx, dy] = [bird.x[bird.to[i]] - ax, bird.y[bird.to[i]] - ay];
    const t = clamp(((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy), 0, 1);
    if (Math.hypot(x - ax - dx * t, y - ay - dy * t) < 9) return true;
  }
  return false;
}

function takeNextPalette() {
  ownPalette = (ownPalette + 1) % BRIGHT_PALETTES;
  wake();
}

// ---- The size ----

function fitWindow() {
  view.width = innerWidth;
  view.height = innerHeight;
  view.dpr = devicePixelRatio || 1;
  view.scale = clamp(Math.min(view.width / STAGE_W, view.height / STAGE_H), 0.45, 1.7);
  view.left = (view.width - STAGE_W * view.scale) / 2;
  view.top = (view.height - STAGE_H * view.scale) / 2;
  for (const { canvas } of [layers.board, layers.shade, layers.cords, layers.live]) {
    // A window can be there before it has a size, and an empty canvas is an
    // error for everything that paints with it.
    canvas.width = Math.max(1, Math.round(view.width * view.dpr));
    canvas.height = Math.max(1, Math.round(view.height * view.dpr));
  }
  soil(...EVERYTHING);
  paintDirty();
  wake();
}

// Every canvas gets an event of its own when it is back, all of them share the
// next frame. The canvases of the tools are not on the page and send none here.
window.addEventListener(
  'contextrestored',
  () => {
    soil(...EVERYTHING);
    wake();
  },
  true,
);
