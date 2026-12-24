// The bird: one cord that runs around 140 pins. Only its geometry, nothing is
// painted here.
//
// The stage is 860 x 620 and the window scales it. The cord starts at the tail
// and ends in the beak, so a share of the way is a share of the bird.
const STAGE_W = 860;
const STAGE_H = 620;
const TAU = Math.PI * 2;

const lerp = (a, b, t) => a + (b - a) * t;
const clamp = (value, low, high) => Math.max(low, Math.min(high, value));
const smooth = (t) => t * t * (3 - 2 * t);

// The same numbers every time, so the picture is the same in every window.
function randomFrom(seed) {
  let state = seed;
  return () => {
    state = (state * 16807) % 2147483647;
    return state / 2147483647;
  };
}

// `count` points with equal distances on a smooth line through `points`.
function curve(points, count, ease = (t) => t) {
  const last = points[points.length - 1];
  const around = [points[0], ...points, last];
  const fine = [];
  for (let i = 1; i < around.length - 2; i++) {
    const [a, b, c, d] = around.slice(i - 1, i + 3);
    const at = (t, k) =>
      0.5 *
      (2 * b[k] +
        (c[k] - a[k]) * t +
        (2 * a[k] - 5 * b[k] + 4 * c[k] - d[k]) * t * t +
        (3 * b[k] - a[k] - 3 * c[k] + d[k]) * t * t * t);
    for (let t = 0; t < 1; t += 0.02) fine.push([at(t, 0), at(t, 1)]);
  }
  fine.push(last);

  const way = [0];
  for (let i = 1; i < fine.length; i++) {
    way.push(way[i - 1] + Math.hypot(fine[i][0] - fine[i - 1][0], fine[i][1] - fine[i - 1][1]));
  }
  const total = way[way.length - 1];
  let j = 0;
  return Array.from({ length: count }, (_, i) => {
    const goal = total * ease(i / (count - 1));
    while (j < way.length - 2 && way[j + 1] < goal) j++;
    const t = (goal - way[j]) / (way[j + 1] - way[j] || 1);
    return [lerp(fine[j][0], fine[j + 1][0], t), lerp(fine[j][1], fine[j + 1][1], t)];
  });
}

const TAIL = 0;
const BODY = 1;
const LEFT = 2;
const RIGHT = 3;
const HEAD = 4;

const bird = (() => {
  const x = [];
  const y = [];
  const part = [];
  const path = [];

  // Pins are set by hand, none of them stands exactly where the ruler says.
  const random = randomFrom(11);
  const addPins = (where, slip, points) =>
    points.map(([px, py]) => {
      x.push(px + (random() - 0.5) * slip);
      y.push(py + (random() - 0.5) * slip);
      part.push(where);
      return x.length - 1;
    });
  const go = (...pins) => {
    for (const pin of pins) if (path[path.length - 1] !== pin) path.push(pin);
  };

  // The body and the neck are two edges, laced with a shift of four pins.
  const spine = curve(
    [
      [278, 448],
      [310, 396],
      [350, 332],
      [382, 274],
      [407, 226],
      [428, 188],
    ],
    10,
  );
  const halfWidth = [4, 17, 29, 37, 38, 31, 22, 15, 12, 12];
  const edge = (side) =>
    spine.map(([px, py], i) => {
      const [ax, ay] = spine[Math.max(0, i - 1)];
      const [bx, by] = spine[Math.min(spine.length - 1, i + 1)];
      const reach = (side * halfWidth[i]) / Math.hypot(bx - ax, by - ay);
      return [px + (by - ay) * reach, py - (bx - ax) * reach];
    });
  const back = addPins(BODY, 1.8, edge(1));
  const belly = addPins(BODY, 1.8, edge(-1));

  // The head is drawn in its own frame, a little larger and tilted.
  const tiltX = Math.cos(-0.14) * 1.28;
  const tiltY = Math.sin(-0.14) * 1.28;
  const inHead = (u, v) => [447.6 + u * tiltX - v * tiltY, 144 + u * tiltY + v * tiltX];
  const [nape, throat] = addPins(HEAD, 0.5, [inHead(-22, -4), inHead(6, 17)]);
  back.push(nape);
  belly.push(throat);
  const rungs = back.length;

  // The tail has three eyes, each of them is a star of thirteen pins.
  const eyes = [];
  for (const [cx, cy, rx, ry, extra] of [
    [214, 570, 33, 27, 3],
    [102, 549, 40, 31, 3],
    [58, 452, 34, 26, 2],
  ]) {
    const turn = Math.atan2(448 - cy, 278 - cx) + Math.PI;
    const ring = Array.from({ length: 13 }, (_, i) => {
      const angle = Math.PI + (i / 13) * TAU;
      const u = Math.cos(angle) * rx;
      const v = Math.sin(angle) * ry;
      return [cx + u * Math.cos(turn) - v * Math.sin(turn), cy + u * Math.sin(turn) + v * Math.cos(turn)];
    });
    const eye = addPins(TAIL, 1.8, ring);
    eyes.push(eye);
    for (const near of [0, 1, 12, 2, 11]) go(back[0], eye[near], belly[0]);
    go(eye[0]);
    let at = 0;
    for (let i = 0; i < 13; i++) go(eye[(at = (at + 6) % 13)]);
    for (let i = 0; i < extra; i++) go(eye[(at = (at + 5) % 13)]);
  }

  go(back[0]);
  for (let i = 0; i < rungs; i++) go(back[i], belly[Math.min(rungs - 1, i + 4)]);
  for (let i = rungs - 1; i >= 0; i--) go(belly[i], back[Math.min(rungs - 1, i + 4)]);
  for (let i = 0; i < 5; i++) go(back[i]);

  // Three rounds between the arm of a wing and its tips, each round starts at
  // other pins of the arm.
  const wing = (where, shoulder, armLine, tipLine, count) => {
    const start = [x[shoulder], y[shoulder]];
    const arm = [shoulder, ...addPins(where, 2.6, curve([start, ...armLine], 8).slice(1))];
    const tips = addPins(
      where,
      2.6,
      curve(tipLine, count, (t) => t ** 1.05),
    );
    [0, -3, 3].forEach((shift, round) => {
      for (let k = 0; k < count; k++) {
        const i = round % 2 ? count - 1 - k : k;
        go(arm[clamp(Math.round((i * 7) / (count - 1)) + shift, 0, 7)], tips[i]);
      }
    });
    for (let i = 7; i >= 0; i--) go(arm[i]);
    return { arm, tips };
  };
  const leftWing = wing(
    LEFT,
    back[4],
    [
      [320, 274],
      [296, 232],
      [260, 196],
    ],
    [
      [268, 398],
      [186, 376],
      [110, 322],
      [54, 242],
      [24, 150],
      [30, 46],
    ],
    25,
  );
  go(belly[8], belly[7], belly[6]);
  const rightWing = wing(
    RIGHT,
    belly[5],
    [
      [416, 270],
      [454, 236],
      [504, 210],
    ],
    [
      [486, 358],
      [590, 330],
      [690, 277],
      [772, 200],
      [822, 112],
      [840, 16],
    ],
    27,
  );
  for (let i = 6; i < rungs; i++) go(belly[i]);

  const face = [
    [-9, -20],
    [9, -18],
    [20, -8],
    [47, 6],
    [20, 7],
  ].map(([u, v]) => inHead(u, v));
  const [crown, brow, bill, beak, chin] = addPins(HEAD, 0.5, face);
  const feathers = [
    [-74, -6],
    [-75, -26],
    [-68, -45],
    [-56, -61],
    [-40, -73],
    [-22, -80],
    [-3, -82],
  ];
  const crest = addPins(
    HEAD,
    0.5,
    feathers.map(([u, v]) => inHead(u, v)),
  );
  go(nape, crown, throat, brow, nape, bill, throat, chin, brow, crown, chin);
  const there = [nape, nape, nape, crown, crown, crown, brow];
  const andBack = [nape, nape, crown, crown, crown, brow, brow];
  crest.forEach((feather, i) => go(there[i], feather, andBack[i]));
  go(bill, beak, chin, bill, beak);
  const [eye] = addPins(HEAD, 0.5, [inHead(5, -5)]);

  const from = path.slice(0, -1);
  const to = path.slice(1);
  return {
    x, // of every pin
    y,
    part,
    from, // the pins of every stretch of cord
    to,
    length: from.map((a, i) => Math.hypot(x[a] - x[to[i]], y[a] - y[to[i]])),
    pins: x.length,
    root: back[0],
    beak,
    eye,
    eyes,
    crest,
    leftWing,
    rightWing,
    edges: [back, belly],
    face: [nape, crown, brow, bill, beak, chin, throat],
  };
})();

// A stretch is the piece of cord between two pins.
const STRETCHES = bird.from.length;
const pinAt = (pin) => [bird.x[pin], bird.y[pin]];
const firstStretchOf = (part) => bird.from.findIndex((pin) => bird.part[pin] === part);

// How far the color has to run from the beak until it reaches a pin.
const colorReaches = new Float64Array(bird.pins).fill(Infinity);
// When the cord comes to a pin for the first time, from 0 to 1.
const pinOrder = new Float64Array(bird.pins).fill(1);
(() => {
  let met = 0;
  for (let i = 0; i < STRETCHES; i++) {
    for (const pin of [bird.from[i], bird.to[i]]) {
      colorReaches[pin] = STRETCHES - 1 - i;
      if (pinOrder[pin] === 1) pinOrder[pin] = (met++ / bird.pins) * 0.999;
    }
  }
})();

// The pins that can fall out are three tips of the left wing. Two stretches
// that lose their pin hang down as one loop.
const LOOSE_PINS = [bird.leftWing.tips[16], bird.leftWing.tips[10], bird.leftWing.tips[5]];
const loops = [];
const loopOf = new Map();
for (let i = 0; i < STRETCHES - 1; i++) {
  const which = LOOSE_PINS.indexOf(bird.to[i]);
  if (which < 0) continue;
  const loop = { stretch: i, which, a: bird.from[i], b: bird.to[i + 1], pin: bird.to[i] };
  loops.push(loop);
  loopOf.set(i, loop);
  loopOf.set(i + 1, loop);
}

// The plan of the bird in chalk. Each line is covered once the cord has come to
// the stretch `from`.
const plan = (() => {
  const lines = [];
  const add = (from, ...points) => points.forEach((line) => lines.push({ from, points: line }));
  const line = (...pins) => pins.map(pinAt);
  bird.eyes.forEach((eye, i) => {
    add(i * 38, curve(line(...eye, eye[0]), 60), line(bird.root, eye[2]), line(bird.root, eye[11]));
  });
  add(firstStretchOf(BODY), ...bird.edges.map((edge) => curve(line(...edge), 40)));
  for (const [wing, from] of [
    [bird.leftWing, firstStretchOf(LEFT) + 10],
    [bird.rightWing, firstStretchOf(RIGHT)],
  ]) {
    const { arm, tips } = wing;
    add(from, curve(line(...tips), 60), curve(line(...arm), 20));
    for (const [a, share] of [
      [7, 1],
      [0, 0],
      [2, 0.3],
      [4, 0.56],
      [6, 0.8],
    ]) {
      add(from, line(arm[a], tips[Math.round((tips.length - 1) * share)]));
    }
  }
  const roots = [0, 0, 0, 1, 1, 1, 2];
  add(STRETCHES - 32, line(...bird.face), ...bird.crest.map((pin, i) => line(bird.face[roots[i]], pin)));
  return lines;
})();
