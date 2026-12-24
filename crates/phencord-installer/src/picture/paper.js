// The things made of paper: the card the cord is wound on, which is the main
// button, the tag that hangs on it, and the sheet that is pinned to the board.
const CARD = { x: 486, y: 514, width: 284, height: 60 };
const TAG = { x: 782, y: 520, width: 62, height: 48 };
// Where the free cord comes to the card.
const HOOK = [CARD.x + 22, CARD.y + 3];

// The windings lie side by side in a waist of the card.
const WINDINGS = 26;
const WINDING_STEP = 2.14;
const WAIST = { left: 13, right: 13 + WINDINGS * WINDING_STEP + 5, deep: 4.6 };

const IVORY = ['#fbf4e4', '#e9dec6'];
const KRAFT = ['#e0bf8c', '#c39a62'];
const SHEET = '#f4ebd8';

// Short fibers and a few specks, a tile for every paper.
let fibers = null;
function makeFibers() {
  const size = 180;
  const canvas = canvasOf(size * 2, size * 2);
  const g = canvas.getContext('2d');
  const random = randomFrom(23);
  g.scale(2, 2);
  for (let i = 0; i < 900; i++) {
    const [x, y, angle] = [random() * size, random() * size, random() * TAU];
    const length = 0.8 + random() * 1.9;
    const dark = random() < 0.5;
    const style = dark
      ? `rgba(122,92,48,${0.04 + random() * 0.09})`
      : `rgba(255,255,255,${0.1 + random() * 0.22})`;
    // Fibers that leave the tile come in again on the other side.
    stroke(g, 0.28 + random() * 0.3, style, () => {
      for (const [dx, dy] of [
        [0, 0],
        [size, 0],
        [0, size],
        [-size, 0],
        [0, -size],
      ]) {
        g.moveTo(x + dx, y + dy);
        g.lineTo(x + dx + Math.cos(angle) * length, y + dy + Math.sin(angle) * length);
      }
    });
  }
  for (let i = 0; i < 60; i++) {
    const [x, y] = [random() * size, random() * size];
    disc(g, x, y, 0.2 + random() * 0.45, `rgba(96,66,28,${0.06 + random() * 0.14})`);
  }
  fibers = canvas;
}

// `trace` puts the outline of the paper into the path of `g`.
function fillPaper(g, trace, style, width, height) {
  g.fillStyle = style;
  g.beginPath();
  trace();
  g.fill();
  g.save();
  g.clip();
  g.scale(0.5, 0.5);
  g.fillStyle = g.createPattern(fibers, 'repeat');
  g.fillRect(0, 0, width * 2, height * 2);
  g.restore();
}

function sheen([light, dark], g, x, y) {
  const gradient = g.createLinearGradient(0, 0, x, y);
  gradient.addColorStop(0, light);
  gradient.addColorStop(1, dark);
  return gradient;
}

// The hole a pin or a cord goes through.
function paintHole(g, x, y, radius, rim) {
  disc(g, x, y, radius, HOLE);
  stroke(g, 0.75, rim, () => g.arc(x, y, radius, 0, TAU));
}

function traceCard(g) {
  const { width: w, height: h } = CARD;
  const { right, deep } = WAIST;
  const left = 9;
  g.moveTo(2.4, 0);
  g.lineTo(left - 1, 0);
  g.quadraticCurveTo(left + 1, 0, left + 1.4, 2);
  g.quadraticCurveTo(left + 2, deep, left + 4, deep);
  g.lineTo(right - 4, deep);
  g.quadraticCurveTo(right - 2, deep, right - 1.4, 2);
  g.quadraticCurveTo(right - 1, 0, right + 1, 0);
  g.lineTo(w - 2.4, 0);
  g.quadraticCurveTo(w, 0, w, 2.4);
  g.lineTo(w, h - 2.4);
  g.quadraticCurveTo(w, h, w - 2.4, h);
  g.lineTo(right + 1, h);
  g.quadraticCurveTo(right - 1, h, right - 1.4, h - 2);
  g.quadraticCurveTo(right - 2, h - deep, right - 4, h - deep);
  g.lineTo(left + 4, h - deep);
  g.quadraticCurveTo(left + 2, h - deep, left + 1.4, h - 2);
  g.quadraticCurveTo(left + 1, h, left - 1, h);
  g.lineTo(2.4, h);
  g.quadraticCurveTo(0, h, 0, h - 2.4);
  g.lineTo(0, 2.4);
  g.quadraticCurveTo(0, 0, 2.4, 0);
  g.closePath();
}

// Where the label may begin, it makes room for the windings.
const labelStart = (wound) => 22 + wound * (WAIST.left + WINDINGS * WINDING_STEP - 17);

// `raised` is 1 under the pointer and below 0 while the button is pressed.
// `color` and `cotton` are the shares of the windings, cotton lies on top.
// `tied` is the color of the cord that ends here, or null.
function paintCard(g, { raised, palette, color, cotton, tied }) {
  const { width: w, height: h } = CARD;
  g.save();
  g.translate(5 + raised * 2.4, 7 + raised * 3.4);
  g.fillStyle = 'rgba(3,22,28,.42)';
  g.beginPath();
  traceCard(g);
  g.fill();
  g.restore();

  g.save();
  g.translate(-raised * 0.8, -raised * 1.2);
  fillPaper(g, () => traceCard(g), sheen(IVORY, g, w * 0.6, h * 2), w, h);
  g.save();
  g.beginPath();
  traceCard(g);
  g.clip();
  g.translate(0.5, 0.5);
  stroke(g, 0.8, 'rgba(255,255,255,.75)', () => traceCard(g));
  g.restore();
  stroke(g, 0.7, 'rgba(120,96,56,.5)', () => traceCard(g));
  paintHole(g, w - 9, h / 2, 2.3, 'rgba(120,96,56,.6)');

  const wound = Math.max(color, cotton) * WINDINGS;
  const eyelet = HOOK[0] - CARD.x;
  if (WAIST.left + wound * WINDING_STEP < eyelet + 7) paintEyelet(g, eyelet, h / 2, tied);
  if (wound > 0.5) paintWindings(g, palette, color * WINDINGS, cotton * WINDINGS);
  g.restore();
}

// Seen when nothing is wound on the card any more: the end of the cord.
function paintEyelet(g, x, y, tied) {
  const circle = () => g.arc(x, y, 4.2, 0, TAU);
  disc(g, x, y, 3.4, HOLE);
  stroke(g, 2.2, '#8a6430', circle);
  stroke(g, 1.1, '#f2cf87', () => g.arc(x - 0.2, y - 0.3, 4.2, 0, TAU));
  if (!tied) return;
  const down = (dx, from, to) => () => (g.moveTo(x + dx, from), g.lineTo(x + dx, to));
  stroke(g, 2.3, 'rgba(50,34,14,.22)', down(1.8, 5, y - 4));
  stroke(g, 3.5, 'rgba(60,40,20,.55)', down(0, 1.4, y - 1), 'butt');
  stroke(g, 2.3, css(tied), down(0, 1.4, y - 1), 'butt');
  stroke(g, 2.3, css(tied), down(0, y - 2, y - 1));
  paintTwist(g, [
    { x, y: 1.4 },
    { x, y: y - 1 },
  ]);
}

function paintWindings(g, palette, color, cotton) {
  const h = CARD.height;
  const count = Math.max(color, cotton);
  g.fillStyle = 'rgba(70,48,20,.28)';
  g.fillRect(WAIST.left + 1, 5, count * WINDING_STEP + 2.6, h - 9.4);
  for (let i = 0; i < Math.ceil(count); i++) {
    const plain = i < cotton - 0.5;
    if (!plain && i >= color - 0.5) continue;
    const dye = plain ? COTTON : colorOf(palette, 1 - (i + 0.5) / WINDINGS);
    const x = WAIST.left + i * WINDING_STEP + 1;
    // Round, because the cord turns around the edges of the card.
    const round = g.createLinearGradient(0, 1, 0, h - 1);
    for (const [at, light] of [
      [0, 0.5],
      [0.1, 0.86],
      [0.3, 1.06],
      [0.72, 0.93],
      [0.92, 0.74],
      [1, 0.42],
    ]) {
      round.addColorStop(at, css(dye, light));
    }
    stroke(g, 2.5, 'rgba(40,24,10,.4)', () => (g.moveTo(x - 0.5, 2.6), g.lineTo(x + 0.5, h - 2.6)));
    stroke(g, 1.85, round, () => (g.moveTo(x - 0.5, 2.4), g.lineTo(x + 0.5, h - 2.4)));
  }
}

function traceTag(g, width = TAG.width, height = TAG.height) {
  g.moveTo(11, 0);
  g.lineTo(width - 2, 0);
  g.quadraticCurveTo(width, 0, width, 2);
  g.lineTo(width, height - 2);
  g.quadraticCurveTo(width, height, width - 2, height);
  g.lineTo(11, height);
  g.lineTo(0, height - 13);
  g.lineTo(0, 13);
  g.closePath();
}

function paintTag(g, raised) {
  const { width: w, height: h } = TAG;
  g.save();
  g.translate(4 + raised * 2, 6 + raised * 3);
  g.fillStyle = 'rgba(3,22,28,.4)';
  g.beginPath();
  traceTag(g);
  g.fill();
  g.restore();

  g.save();
  g.translate(-raised * 0.7, -raised);
  fillPaper(g, () => traceTag(g), sheen(KRAFT, g, w, h * 1.6), w, h);
  stroke(g, 0.7, 'rgba(92,62,24,.55)', () => traceTag(g));
  paintHole(g, 9, h / 2, 2.6, 'rgba(92,62,24,.8)');
  // A loop of cord goes through this hole and through the one in the card.
  const [x, y] = [CARD.x + CARD.width - 9 - TAG.x + raised * 0.7, h / 2 + raised];
  const loop = (d) => () => {
    g.moveTo(x + d, y + d);
    g.bezierCurveTo(x + 8 + d, y + 9 + d, 1 + d, h / 2 + 8 + d, 9 + d, h / 2 + d);
    g.moveTo(x + d, y + d);
    g.bezierCurveTo(x + 9 + d, y - 7 + d, d, h / 2 - 6 + d, 9 + d, h / 2 + d);
  };
  stroke(g, 1.6, 'rgba(3,22,28,.3)', loop(2.4));
  stroke(g, 2.7, 'rgba(50,34,14,.6)', loop(0));
  stroke(g, 1.6, css(COTTON), loop(0));
  g.restore();
}

// A sheet with a pin in each of its upper corners.
function paintSheet(g, width, height) {
  g.fillStyle = 'rgba(4,26,32,.4)';
  g.fillRect(8, 11, width, height);
  fillPaper(g, () => g.rect(0, 0, width, height), SHEET, width, height);
  for (const x of [12, width - 16]) paintPinOnPaper(g, x, 12);
}

function paintPinOnPaper(g, x, y) {
  const shade = 'rgba(20,37,43,.34)';
  stroke(g, 1.5, shade, () => (g.moveTo(x + 1, y + 1.4), g.lineTo(x + 4.4, y + 6)));
  disc(g, x + 5, y + 6.8, 2.4, shade);
  stampPin(g, PINS.brass, x, y);
}
