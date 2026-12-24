// What the board shows right now, and how its layers are painted. motion.js
// changes `pic`, this file only looks at it.
const $ = (id) => document.getElementById(id);

const pic = {
  drawn: 0, // the plan in chalk and the pins, 0 to 1
  chalk: 1, // how well the chalk is seen
  laid: 0, // stretches that lie on their pins, counted from the tail
  resting: 0, // the ones among them that have been painted into the layer `cords`
  tight: 0, // stretches that have been pulled tight, counted from the tail
  dyed: 0, // stretches that have their color, counted from the beak
  palette: 0,
  below: UNDYED, // the palette under the new color
  climbed: 0, // how far the color is up the free cord, 0 to 1
  knot: 0,
  brass: 0, // pins are steel until Phencord has been here
  wound: 1, // color that is on the card, 0 to 1
  lift: 0, // the bird is in the air, 0 to 1
  airborne: 0, // seconds since it took off
  flown: false, // it has left the window, only its pins are here
  hop: 0, // pins on the floor jump when the pointer is on "Repair"
};

// No two stretches are alike, else a wing would look like a hatched surface.
const random = randomFrom(7);
const perStretch = (value) => Float64Array.from({ length: STRETCHES }, value);
const tint = perStretch(() => 0.9 + random() * 0.13);
const unevenness = perStretch(() => 0.55 + random() * 0.9);
const beat = perStretch(() => random() * TAU);
const lean = Array.from({ length: bird.pins }, () => [(random() - 0.5) * 1.7, (random() - 0.5) * 2]);

const slack = perStretch(() => 0); // 0 is tight, 1 hangs
const swing = perStretch(() => 0); // how far a plucked stretch moves to each side
const pitch = perStretch((_, i) => clamp(2300 / bird.length[i], 7, 15) * TAU);
const laidAt = perStretch(() => 0);
let clock = 0;

// The bird is on its pins except in the air.
const birdX = Float64Array.from(bird.x);
const birdY = Float64Array.from(bird.y);

// A pin that falls out: `out` seconds after it sprang, or `back` from 0 to 1 on
// its way home.
const loosePins = LOOSE_PINS.map((pin) => ({ pin, out: 0, back: 1 }));
const looseAt = new Map(loosePins.map((loose) => [loose.pin, loose]));
const isAway = (loose) => loose.out > 0 && loose.back < 1;

const layers = {
  board: $('board').getContext('2d'),
  shade: $('shade').getContext('2d'),
  cords: $('cords').getContext('2d'),
  live: $('live').getContext('2d'),
  main: $('mainPaper').getContext('2d'),
  tag: $('tagPaper').getContext('2d'),
  sheet: $('sheetPaper').getContext('2d'),
};
const dirty = new Set();

// The stage keeps its shape in the middle of the window, the board fills the rest.
const view = { scale: 1, left: 0, top: 0, width: STAGE_W, height: STAGE_H, dpr: 1 };
const toStage = (x, y) => [(x - view.left) / view.scale, (y - view.top) / view.scale];

function clearLayer(g) {
  const scale = view.scale * view.dpr;
  g.setTransform(1, 0, 0, 1, 0, 0);
  g.clearRect(0, 0, g.canvas.width, g.canvas.height);
  g.setTransform(scale, 0, 0, scale, view.left * view.dpr, view.top * view.dpr);
  g.lineJoin = 'round';
}

// ---- Stretches ----

const THICK = 1.3;
const OUTLINE = 'rgba(5,24,30,.42)';

// `aside` is the distance of the middle from the straight line.
function traceStretch(g, i, aside, dx = 0, dy = 0) {
  const [a, b] = [bird.from[i], bird.to[i]];
  const [ax, ay, bx, by] = [birdX[a] + dx, birdY[a] + dy, birdX[b] + dx, birdY[b] + dy];
  const sag = slack[i] * (bird.length[i] * 0.02 + 1) * unevenness[i];
  g.moveTo(ax, ay);
  if (sag < 0.05 && Math.abs(aside) < 0.05) {
    g.lineTo(bx, by);
    return;
  }
  const out = (aside * 2) / (bird.length[i] || 1);
  g.quadraticCurveTo((ax + bx) / 2 - (by - ay) * out, (ay + by) / 2 + (bx - ax) * out + sag * 2, bx, by);
}

const bendOf = (i) => (swing[i] ? swing[i] * Math.sin(beat[i] + clock * pitch[i]) : 0);

const inks = new Map();
function inkOf(g, i, palette) {
  if (palette === UNDYED) return css(COTTON, tint[i]);
  if (!inks.has(palette)) inks.set(palette, new Array(STRETCHES));
  const ofPalette = inks.get(palette);
  if (!ofPalette[i]) {
    const [[ax, ay], [bx, by]] = [pinAt(bird.from[i]), pinAt(bird.to[i])];
    const gradient = g.createLinearGradient(ax, ay, bx, by);
    for (let at = 0; at <= 1; at += 0.25) {
      gradient.addColorStop(at, css(colorAt(palette, lerp(ay, by, at)), tint[i]));
    }
    ofPalette[i] = gradient;
  }
  return ofPalette[i];
}

function paintStretch(g, i) {
  const aside = bendOf(i);
  const line = () => traceStretch(g, i, aside);
  const dyed = clamp(pic.dyed - (STRETCHES - 1 - i), 0, 1);
  const ink = inkOf(g, i, dyed >= 1 ? pic.palette : pic.below);
  // The dark outline lets it lie on the stretches below.
  stroke(g, THICK + 0.95, OUTLINE, line);
  if (swing[i] > 0.5) {
    // A string that moves is a blur between its two ends.
    g.globalAlpha = 0.3;
    stroke(g, THICK, ink, () => {
      traceStretch(g, i, swing[i]);
      traceStretch(g, i, -swing[i]);
    });
    g.globalAlpha = 1;
  }
  stroke(g, THICK, ink, line);
  if (dyed > 0 && dyed < 1) {
    // The color is just running through this one.
    const [[ax, ay], [bx, by]] = [pinAt(bird.from[i]), pinAt(bird.to[i])];
    stroke(g, THICK, inkOf(g, i, pic.palette), () => {
      g.moveTo(bx, by);
      g.lineTo(lerp(bx, ax, dyed), lerp(by, ay, dyed));
    });
  }
}

// In the air everything moves in every frame. A few stretches at a time share
// one color there, without a graphics card this is twice as fast.
function paintFlyingBird(g) {
  const together = 8;
  for (let i = 0; i < STRETCHES; i += together) {
    const end = Math.min(STRETCHES, i + together);
    const lines = () => {
      for (let k = i; k < end; k++) traceStretch(g, k, 0);
    };
    const middle = (i + end) >> 1;
    const height = (bird.y[bird.from[middle]] + bird.y[bird.to[middle]]) / 2;
    const dyed = pic.dyed > STRETCHES - 1 - middle;
    stroke(g, THICK + 0.95, OUTLINE, lines);
    stroke(g, THICK, css(colorAt(dyed ? pic.palette : pic.below, height), tint[middle]), lines);
  }
  stampPin(g, PINS.eye, birdX[bird.eye], birdY[bird.eye]);
}

const tracePoints = (g, points, from, to, dx = 0, dy = 0) => {
  g.moveTo(points[from][0] + dx, points[from][1] + dy);
  for (let i = from + 1; i <= to; i++) g.lineTo(points[i][0] + dx, points[i][1] + dy);
};

function paintLoop(g, loop) {
  const { left, right, phase } = strandsOf(loop);
  const height = (bird.y[loop.a] + bird.y[loop.pin]) / 2;
  const ink = css(colorAt(pic.dyed > 0 ? pic.palette : pic.below, height), tint[loop.stretch]);
  const halfTurn = (i) => Math.floor(phase[i] / Math.PI);
  for (let from = 0, turn = 0; from < 60; turn++) {
    let to = from + 1;
    while (to < 60 && halfTurn(to) === halfTurn(from)) to++;
    for (const strand of turn % 2 ? [left, right] : [right, left]) {
      const line = () => tracePoints(g, strand, from, to);
      stroke(g, THICK + 1.1, 'rgba(5,24,30,.5)', line, 'butt');
      stroke(g, THICK, ink, line);
    }
    from = to;
  }
}

const hangs = (i) => loopOf.has(i) && loopOf.get(i).held < 1;

// ---- Pins ----

// While the board is being prepared the pins come one after the other, in the
// order in which the cord will meet them.
const pinIsIn = (pin) =>
  pic.drawn >= 1 ? 1 : clamp((pic.drawn * 1.5 - 0.42 - pinOrder[pin] * 0.96) / 0.1, 0, 1);
const isOut = (pin) => looseAt.has(pin) && isAway(looseAt.get(pin));

function paintPins(g) {
  for (let pin = 0; pin < bird.pins; pin++) {
    const isEye = pin === bird.eye;
    if (isOut(pin) || (isEye && pic.lift > 0)) continue;
    const [x, y] = pinAt(pin);
    const metal = isEye ? PINS.eye : PINS.steel;
    const there = pinIsIn(pin);
    if (there < 1) {
      stampPin(g, metal, x, y - 5 * (1 - there), there, 2.4 - 1.4 * there);
      continue;
    }
    // A pin turns to brass when the color reaches it.
    const brass = isEye ? 0 : Math.max(pic.brass, clamp((pic.dyed - colorReaches[pin]) / 3, 0, 1));
    if (brass < 1) stampPin(g, metal, x, y);
    stampPin(g, PINS.brass, x, y, brass);
  }
}

// Fallen pins lie at the lower edge of the window: x, height, angle.
const FLOOR = [
  [356, 9.5, -0.32],
  [398, 8, 0.16],
  [433, 9, 2.78],
];
const floorHeight = () => (view.height - view.top) / view.scale;

// Where a pin is some seconds after it sprang out: a jump, a fall, two bounces.
function fallenPin(loose, index) {
  const [x0, y0] = pinAt(loose.pin);
  const [x1, above, lies] = FLOOR[index];
  const ground = floorHeight() - above;
  const [jump, gravity] = [300, 1500];
  const landing = (jump + Math.sqrt(jump * jump + 2 * gravity * Math.max(0, ground - y0))) / gravity;
  const after = loose.out - landing;
  let y = ground;
  if (after < 0) y = y0 - jump * loose.out + (gravity * loose.out * loose.out) / 2;
  else if (after < 0.26) y -= 17 * Math.sin((Math.PI * after) / 0.26);
  else if (after < 0.42) y -= 5 * Math.sin((Math.PI * (after - 0.26)) / 0.16);
  y -= Math.abs(Math.sin(clock * 9 + index * 1.3)) * pic.hop * 7;
  const roll = after < 0 ? (0.88 * loose.out) / landing : 0.88 + 0.12 * smooth(clamp(after / 0.42, 0, 1));
  return {
    x: lerp(x0, x1, roll),
    y,
    angle: lies - 11 * (1 - clamp(loose.out / (landing + 0.42), 0, 1)),
    size: lerp(0.55, 1, clamp(loose.out / 0.3, 0, 1)),
  };
}

function paintLoosePins(g) {
  loosePins.forEach((loose, i) => {
    if (!isAway(loose)) return;
    const [x, y] = pinAt(loose.pin);
    disc(g, x, y, 1.5, SHADOW);
    paintChalkRing(g, x, y, i, 1 - loose.back, clamp((loose.out - 0.75) / 0.45, 0, 1));
    const fallen = fallenPin(loose, i);
    const way = smooth(loose.back);
    const arc = Math.sin(way * Math.PI);
    paintFallenPin(
      g,
      lerp(fallen.x, x, way) - arc * 60,
      lerp(fallen.y, y, way) - arc * 40,
      fallen.angle + way * 5,
      fallen.size * (1 - way * 0.5),
    );
  });
}

// ---- Whole layers ----

// The higher the bird is, the further away is its shadow.
function shadowOffset() {
  const up = smooth(pic.lift);
  return [8 + up * 30, 11 + up * 42];
}

function paintShade() {
  const g = layers.shade;
  clearLayer(g);
  const [dx, dy] = shadowOffset();
  stroke(g, THICK + 0.25, SHADOW, () => {
    for (let i = 0; i < pic.resting; i++) if (!hangs(i)) traceStretch(g, i, bendOf(i), dx, dy);
    for (const loop of loops) {
      if (loop.held >= 1 || pic.laid < STRETCHES) continue;
      const { left, right } = strandsOf(loop);
      tracePoints(g, left, 0, 60, dx, dy);
      tracePoints(g, right, 0, 60, dx, dy);
    }
  });
  // Every pin is a small post.
  const standing = [...bird.x.keys()].filter((pin) => !isOut(pin) && pinIsIn(pin) >= 1);
  stroke(g, 1.5, SHADOW, () => {
    for (const pin of standing) {
      if (pin === bird.eye) continue;
      g.moveTo(bird.x[pin] + 1, bird.y[pin] + 1.4);
      g.lineTo(bird.x[pin] + 7.4 + lean[pin][0], bird.y[pin] + 10.2 + lean[pin][1]);
    }
  });
  g.fillStyle = SHADOW;
  g.beginPath();
  for (const pin of standing) {
    const radius = pin === bird.eye ? 4.8 : 2.4;
    const [x, y] = [bird.x[pin] + 8.4 + lean[pin][0], bird.y[pin] + 11.6 + lean[pin][1]];
    g.moveTo(x + radius, y);
    g.arc(x, y, radius, 0, TAU);
  }
  g.fill();
}

function paintPlan(g) {
  plan.forEach(({ from, points }, i) => {
    const covered = clamp((pic.laid - from) / 24, 0, 1);
    paintChalk(g, points, {
      alpha: 0.5 * pic.chalk * (1 - covered),
      width: 0.8,
      seed: i,
      share: clamp((pic.drawn * 1.5 - (i / plan.length) * 0.75) / 0.4, 0, 1),
    });
  });
}

function paintCords() {
  const g = layers.cords;
  clearLayer(g);
  if (pic.laid < STRETCHES && pic.chalk > 0) paintPlan(g);
  if (pic.lift > 0) {
    paintPins(g);
    paintFlyingBird(g);
    return;
  }
  for (let i = 0; i < pic.resting; i++) if (!hangs(i)) paintStretch(g, i);
  for (const loop of loops) if (loop.held < 1 && pic.laid >= STRETCHES) paintLoop(g, loop);
  paintPins(g);
  paintLoosePins(g);
}

// Some more stretches have come to rest. The others lie still, there is no need
// to paint them again.
function paintNewStretches(from, to) {
  if (!dirty.has('shade')) {
    const [dx, dy] = shadowOffset();
    stroke(layers.shade, THICK + 0.25, SHADOW, () => {
      for (let i = from; i < to; i++) traceStretch(layers.shade, i, 0, dx, dy);
    });
  }
  if (!dirty.has('cords')) {
    for (let i = from; i < to; i++) paintStretch(layers.cords, i);
    paintPins(layers.cords);
  }
}

// Where the free cord begins: at the ring that leads it, later in the beak.
function handAt() {
  if (pic.lift > 0) return [birdX[bird.beak], birdY[bird.beak]];
  if (pic.laid <= 0) return pinAt(bird.root);
  if (pic.laid >= STRETCHES) return BEAK;
  const i = Math.floor(pic.laid);
  const t = smooth(pic.laid - i);
  const [[ax, ay], [bx, by]] = [pinAt(bird.from[i]), pinAt(bird.to[i])];
  return [lerp(ax, bx, t), lerp(ay, by, t)];
}

// The free cord and everything that still moves while the bird is being strung.
function paintLive() {
  const g = layers.live;
  clearLayer(g);
  for (let i = pic.resting; i < Math.floor(pic.laid); i++) paintStretch(g, i);
  const hand = handAt();
  const stringing = pic.lift <= 0 && pic.laid > 0 && pic.laid < STRETCHES;
  if (stringing) {
    const i = Math.floor(pic.laid);
    const start = pinAt(bird.from[i]);
    const line = () => (g.moveTo(...start), g.lineTo(...hand));
    stroke(g, THICK + 0.95, OUTLINE, line);
    stroke(g, THICK, inkOf(g, i, pic.dyed > STRETCHES - 1 - i ? pic.palette : pic.below), line);
    stampPin(g, PINS.steel, ...start);
  }
  if (!freeCord.points) return;
  const color = cordColor(pic.palette);
  paintFreeCord(g, freeCord.points, {
    color,
    below: cordColor(pic.below),
    climbed: pic.climbed,
    frayed: !freeCord.hooked,
  });
  if (pic.knot > 0) {
    // Beside the words where the cord hangs plumb, else in its middle.
    const heights = freeCord.points.map((point) => Math.abs(point.y - 424));
    const plumb = freeCord.guide || pic.laid >= STRETCHES;
    const { x, y } = freeCord.points[plumb ? heights.indexOf(Math.min(...heights)) : LINKS >> 1];
    const size = smooth(pic.knot);
    paintTangle(g, x - 11 * size, y, size, color);
  }
  if (stringing) paintRing(g, ...hand);
  else if (pic.lift <= 0 && pic.laid > 0)
    stampPin(g, pic.brass || pic.dyed > 1 ? PINS.brass : PINS.steel, ...hand);
  else if (pic.lift <= 0)
    for (const pin of [bird.root, bird.edges[1][0]]) stampPin(g, PINS.steel, ...pinAt(pin));
}

// ---- Buttons ----

const raised = { main: 0, tag: 0 }; // 1 under the pointer, below 0 while pressed

// The canvas of a button is a little larger than the button, for the shadow.
function clearButton(g, width, height, dx, dy) {
  const scale = view.scale * view.dpr;
  const { canvas } = g;
  const [w, h] = [Math.round(width * scale), Math.round(height * scale)];
  if (canvas.width !== w || canvas.height !== h) [canvas.width, canvas.height] = [w, h];
  g.setTransform(1, 0, 0, 1, 0, 0);
  g.clearRect(0, 0, w, h);
  g.setTransform(scale, 0, 0, scale, dx * scale, dy * scale);
  g.lineJoin = 'round';
}

// What is not on the bird is on the card.
const cottonOnCard = () => (pic.flown ? 0 : 0.54 * (1 - pic.laid / STRETCHES));
const labelLeft = () => labelStart(Math.max(pic.wound, cottonOnCard()));

function paintMain() {
  const g = layers.main;
  clearButton(g, CARD.width + 30, CARD.height + 30, 10, 10);
  const tied = freeCord.points && freeCord.hooked && freeCord.reach >= 1;
  paintCard(g, {
    raised: raised.main,
    palette: pic.palette === FADED ? ownPalette : pic.palette,
    color: pic.wound,
    cotton: cottonOnCard(),
    tied: tied ? cordColor(pic.climbed > 0 ? pic.palette : pic.below) : null,
  });
  // The label is part of the page, so it can be read aloud. It lies on the paper.
  const label = $('mainLabel').style;
  label.left = `${labelLeft() * view.scale}px`;
  label.transform = `translate(${-raised.main * 0.8 * view.scale}px, ${-raised.main * 1.2 * view.scale}px)`;
}

function paintTagButton() {
  const g = layers.tag;
  clearButton(g, TAG.width + 40, TAG.height + 28, 28, 10);
  paintTag(g, raised.tag);
  $('tagLabel').style.transform =
    `translate(${-raised.tag * 0.7 * view.scale}px, ${-raised.tag * view.scale}px)`;
}

// The paper is as large as the words on it.
function paintSheetPaper() {
  const node = $('sheet');
  if (node.hidden) return;
  const g = layers.sheet;
  const [width, height] = [node.offsetWidth / view.scale, node.offsetHeight / view.scale];
  // With room for the shadow.
  g.canvas.style.width = `${(width + 10) * view.scale}px`;
  g.canvas.style.height = `${(height + 13) * view.scale}px`;
  clearButton(g, width + 10, height + 13, 0, 0);
  paintSheet(g, width, height);
}

// ---- All layers ----

// In this order: the others use what `tools` makes.
const PAINTERS = {
  tools() {
    makePins(view.scale * view.dpr);
    makeFibers();
  },
  board: () => paintBoard(layers.board, layers.board.canvas.width, layers.board.canvas.height),
  shade: paintShade,
  cords: paintCords,
  live: paintLive,
  main: paintMain,
  tag: paintTagButton,
  sheet: paintSheetPaper,
};
const EVERYTHING = Object.keys(PAINTERS);

// When the process of the graphics card starts anew, the browser takes away what
// is on a canvas and gives it back empty after a moment. Until then nothing can
// be painted, and the layer stays dirty.
const isLost = (g) => !!g && !!g.isContextLost && g.isContextLost();

function paintDirty() {
  for (const name of EVERYTHING) {
    if (!dirty.has(name) || isLost(layers[name])) continue;
    PAINTERS[name]();
    dirty.delete(name);
  }
}
