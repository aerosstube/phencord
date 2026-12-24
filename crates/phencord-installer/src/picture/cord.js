// How cord hangs when no pins hold it: the free cord between the bird and the
// card, and the loops that lost their pin.

// ---- The free cord ----

const LINKS = 25;
const BEAK = pinAt(bird.beak);
// On the way to the right wing the free cord would cross the words. There it
// runs over the pin of the beak first, which stands right above the card.
const GUIDED_LINK = 14;
const GUIDED_FROM = bird.to.findIndex((pin) => bird.part[pin] === RIGHT) - 2;

const freeCord = {
  points: null, // no cord as long as this is null
  length: 0,
  guide: null,
  hooked: true, // to the card
  reach: 1, // how far the end has come back to the card, 0 to 1
  reachFrom: HOOK,
  still: 0, // steps without a movement
  time: 0, // that has gone by since the last step
};

const distance = ([ax, ay], [bx, by]) => Math.hypot(ax - bx, ay - by);

// Straight when it hangs plumb, with some slack when it goes aside.
function hookedLength(hand) {
  const straight = distance(hand, HOOK);
  const aside = Math.max(0, Math.abs(hand[0] - HOOK[0]) - 6) / (straight || 1);
  return straight * (0.984 + 0.15 * Math.min(1, aside));
}

function guideTo(hand, progress, from) {
  const t = smooth(progress);
  return {
    progress,
    from,
    at: [lerp(from[0], BEAK[0], t), lerp(from[1], BEAK[1], t)],
    before: distance(hand, BEAK) * 1.05 + 2,
    after: distance(BEAK, HOOK) * 0.99,
  };
}

function hangCord(hand) {
  const point = (i) => [lerp(hand[0], HOOK[0], i / LINKS), lerp(hand[1], HOOK[1], i / LINKS)];
  freeCord.points = Array.from({ length: LINKS + 1 }, (_, i) => {
    const [x, y] = point(i);
    return { x, y, oldX: x, oldY: y };
  });
  Object.assign(freeCord, { length: hookedLength(hand), guide: null, hooked: true, reach: 1, still: 0 });
}

// All steps have the same length. With the length of the frames, which is never
// the same, the cord would tremble forever.
const STEP = 1 / 120;

// One step of the simulation, returns the longest way a point has gone.
function relaxCord(dt, hand, end, damping, rounds) {
  const { points, guide } = freeCord;
  const put = (point, [x, y]) => Object.assign(point, { x, y });
  const hold = () => {
    put(points[0], hand);
    if (end) put(points[LINKS], end);
    if (guide) put(points[GUIDED_LINK], guide.at);
  };
  for (const p of points) {
    const [dx, dy] = [(p.x - p.oldX) * damping, (p.y - p.oldY) * damping];
    [p.oldX, p.oldY] = [p.x, p.y];
    p.x += dx;
    p.y += dy + 1500 * dt * dt;
  }
  for (let round = 0; round < rounds; round++) {
    hold();
    for (let i = 0; i < LINKS; i++) {
      let link = freeCord.length / LINKS;
      if (guide) link = i < GUIDED_LINK ? guide.before / GUIDED_LINK : guide.after / (LINKS - GUIDED_LINK);
      const [p, q] = [points[i], points[i + 1]];
      const [dx, dy] = [q.x - p.x, q.y - p.y];
      const long = Math.hypot(dx, dy) || 1e-6;
      const pull = (long - link) / long / 2;
      p.x += dx * pull;
      p.y += dy * pull;
      q.x -= dx * pull;
      q.y -= dy * pull;
    }
  }
  // Cord does not like sharp bends. A free end is softer, else it looks like wire.
  const stiff = end ? 0.16 : 0.035;
  for (let i = 1; i < LINKS; i++) {
    const [a, p, b] = [points[i - 1], points[i], points[i + 1]];
    p.x += ((a.x + b.x) / 2 - p.x) * stiff;
    p.y += ((a.y + b.y) / 2 - p.y) * stiff;
  }
  hold();
  return Math.max(...points.map((p) => Math.abs(p.x - p.oldX) + Math.abs(p.y - p.oldY)));
}

// Moves the free cord on, returns false when it hangs still. `hand` is the
// place on the bird where it begins, `length` the length of a cord that is not
// hooked to the card, and `pulled` makes a hooked one tighter.
function moveCord(dt, hand, { hooked, guided, length, pulled = 1 }) {
  const cord = freeCord;
  if (hooked !== cord.hooked) {
    cord.hooked = hooked;
    cord.reach = 0;
    cord.reachFrom = [cord.points[LINKS].x, cord.points[LINKS].y];
    cord.still = 0;
  }
  guideCord(dt, hand, guided);

  let end = null;
  if (hooked) {
    cord.reach = Math.min(1, cord.reach + dt / 0.3);
    const t = smooth(cord.reach);
    end = [lerp(cord.reachFrom[0], HOOK[0], t), lerp(cord.reachFrom[1], HOOK[1], t)];
  }
  const goal = hooked ? hookedLength(hand) * pulled : length;
  const begin = cord.points[0];
  if (Math.abs(goal - cord.length) > 0.02 || distance(hand, [begin.x, begin.y]) > 0.02) cord.still = 0;
  if (cord.still > 60) return false;
  cord.length += (goal - cord.length) * Math.min(1, dt * 14);
  const damping = hooked ? 0.975 : 0.988;
  const onItsWay = hooked && cord.reach < 1;
  for (cord.time += dt; cord.time >= STEP; cord.time -= STEP) {
    const way = relaxCord(STEP, hand, end, damping, 14);
    cord.still = way < 0.02 && !onItsWay ? cord.still + 1 : 0;
  }
  return true;
}

function guideCord(dt, hand, guided) {
  const cord = freeCord;
  if (guided && !cord.guide) {
    // Takes over the cord where it hangs and leads it to the pin.
    const gaps = cord.points
      .slice(1)
      .map((p, i) => Math.hypot(p.x - cord.points[i].x, p.y - cord.points[i].y));
    const sum = (list) => list.reduce((a, b) => a + b, 0);
    const { x, y } = cord.points[GUIDED_LINK];
    cord.guide = guideTo(hand, 0, [x, y]);
    cord.guide.before = sum(gaps.slice(0, GUIDED_LINK));
    cord.guide.after = sum(gaps.slice(GUIDED_LINK));
    cord.still = 0;
  } else if (!guided && cord.guide) {
    cord.length = cord.guide.before + cord.guide.after;
    cord.guide = null;
    cord.still = 0;
    // The hand has come to the beak itself, nothing is left to swing.
    if (distance(hand, BEAK) < 1) settleCord(hand, { hooked: true });
  }
  if (!cord.guide) return;
  const { before, after, progress, from } = cord.guide;
  const next = guideTo(hand, Math.min(1, progress + dt / 0.3), from);
  const share = Math.min(1, dt * 14);
  cord.guide = { ...next, before: lerp(before, next.before, share), after: lerp(after, next.after, share) };
}

// The cord as it hangs in the end, without the way there.
function settleCord(hand, { hooked, guided = false, length = 0 }) {
  hangCord(hand);
  if (guided) freeCord.guide = guideTo(hand, 1, BEAK);
  freeCord.hooked = hooked;
  if (!hooked) freeCord.length = length;
  for (let i = 0; i < 420; i++) relaxCord(1 / 60, hand, hooked ? HOOK : null, 0.94, 24);
  for (const p of freeCord.points) [p.oldX, p.oldY] = [p.x, p.y];
  freeCord.still = 99;
}

// The pointer runs from `a` to `b` and takes the cord along where it meets it.
function brushCord([ax, ay], [bx, by]) {
  const [dx, dy] = [bx - ax, by - ay];
  let met = false;
  for (const p of (freeCord.points || []).slice(1, LINKS)) {
    const t = clamp(((p.x - ax) * dx + (p.y - ay) * dy) / (dx * dx + dy * dy), 0, 1);
    const gap = Math.hypot(p.x - ax - dx * t, p.y - ay - dy * t);
    if (gap >= 9) continue;
    p.oldX -= clamp(dx, -14, 14) * 0.32 * (1 - gap / 9);
    p.oldY -= clamp(dy, -14, 14) * 0.32 * (1 - gap / 9);
    freeCord.still = 0;
    met = true;
  }
  return met;
}

// ---- Loops that lost their pin ----

// A loop is a pendulum that twists on itself. `held` is 1 while it lies on its
// pin and 0 when it hangs.
loops.forEach((loop, i) => {
  loop.rest = Math.sin(i * 2.4) * 0.05;
  loop.angle = loop.rest;
  loop.speed = 0;
  loop.held = 1;
  loop.top = [(bird.x[loop.a] + bird.x[loop.b]) / 2, (bird.y[loop.a] + bird.y[loop.b]) / 2];
  loop.half = (bird.length[loop.stretch] + bird.length[loop.stretch + 1]) / 2;
});

// Starts to fall from the direction in which the pin was.
function dropLoop(loop) {
  loop.angle = Math.atan2(bird.x[loop.pin] - loop.top[0], bird.y[loop.pin] - loop.top[1]);
  loop.speed = 0;
}

function swingLoop(loop, dt) {
  if (Math.abs(loop.speed) < 0.004 && Math.abs(loop.angle - loop.rest) < 0.002) return false;
  // More drag on the right side, else a loop would swing up into the words.
  const drag = loop.angle > 0 ? 6.5 : 3;
  loop.speed += ((loop.rest - loop.angle) * 30 - loop.speed * drag) * dt;
  loop.angle += loop.speed * dt;
  return true;
}

function brushLoop(loop, from, to) {
  const down = (to[1] - loop.top[1]) / (loop.half * 0.88);
  if (loop.held > 0 || down < 0.1 || down > 1.03) return false;
  const side = ([x, y]) => x - loop.top[0] - Math.sin(loop.angle) * (y - loop.top[1]);
  if (side(from) * side(to) > 0) return false;
  const push = (clamp(to[0] - from[0], -30, 30) * 0.035) / down;
  loop.speed = clamp(loop.speed + push, -2.4, 2.4);
  return true;
}

// The two strands of a loop from their pins down to a small eye. `phase` counts
// the half turns, at each of them the other strand comes to the front.
function strandsOf(loop) {
  const [a, b, pin] = [loop.a, loop.b, loop.pin].map(pinAt);
  const [cx, cy] = loop.top;
  const deep = loop.half * (0.84 + 0.1 * unevenness[loop.stretch]);
  const turns = 2 * Math.round(deep / 80) + 1;
  const eye = 12 / deep;
  const strands = { left: [], right: [], phase: [] };
  for (let i = 0; i <= 60; i++) {
    // More points in the eye, it is the only sharp bend.
    const down = i < 44 ? (i / 44) * (1 - eye) : 1 - eye + eye * Math.sin((((i - 44) / 16) * Math.PI) / 2);
    const joined = smooth(clamp(down / 0.3, 0, 1));
    const phase = smooth(clamp((down - 0.08) / (0.9 - eye), 0, 1)) * Math.PI * turns;
    const inEye = clamp((down - 1 + eye) / eye, 0, 1);
    const angle = loop.angle * (0.3 + 0.7 * down) + Math.sin(down * 5 + loop.stretch) * 0.022 * down;
    const [x, y] = [cx + Math.sin(angle) * deep * down, cy + Math.cos(angle) * deep * down];
    let width = 2.6;
    if (inEye > 0) {
      const round = Math.sqrt(Math.max(0, 1 - clamp(inEye * 1.8 - 0.8, 0, 1) ** 2));
      width = lerp(2.6, 5.4, smooth(clamp(inEye * 2.2, 0, 1))) * round;
    }
    const gap = Math.cos(phase) * width * joined;
    // While the pin comes back the strands go from hanging to lying on it.
    const lay = ([px, py], side) => [
      lerp(x + (px - cx) * (1 - joined) + gap * side, lerp(px, pin[0], down), loop.held),
      lerp(y + (py - cy) * (1 - joined), lerp(py, pin[1], down), loop.held),
    ];
    strands.left.push(lay(a, 1));
    strands.right.push(lay(b, -1));
    strands.phase.push(phase);
  }
  return strands;
}
