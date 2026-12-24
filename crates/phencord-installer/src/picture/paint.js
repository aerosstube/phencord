// What things are made of: colors, the board, pins, cord, chalk. Everything here
// paints what it is told and remembers nothing.
//
// Colors are [red, green, blue].
const mix = (a, b, t) => [lerp(a[0], b[0], t), lerp(a[1], b[1], t), lerp(a[2], b[2], t)];
const css = (color, light = 1) => `rgb(${color.map((part) => Math.min(255, part * light) | 0).join(',')})`;

const COTTON = [241, 233, 215];
const RED = [255, 98, 78];
const SHADOW = '#03161c';
const HOLE = '#0f3b45';

// A palette dyes the bird from the top of the stage to the bottom, `cord` is the
// color of the free cord. The first one is the palette of the program's icon.
const PALETTES = [
  {
    cord: [255, 205, 104],
    stops: [
      [0, [255, 228, 122]],
      [0.22, [255, 166, 62]],
      [0.45, [255, 94, 80]],
      [0.66, [235, 78, 150]],
      [0.84, [160, 108, 255]],
      [1, [128, 136, 255]],
    ],
  },
  {
    cord: [214, 248, 255],
    stops: [
      [0, [240, 252, 255]],
      [0.25, [150, 232, 255]],
      [0.5, [84, 186, 255]],
      [0.72, [120, 150, 255]],
      [1, [214, 170, 255]],
    ],
  },
  {
    cord: [255, 226, 160],
    stops: [
      [0, [255, 246, 196]],
      [0.28, [226, 238, 110]],
      [0.52, [140, 224, 120]],
      [0.76, [104, 224, 178]],
      [1, [190, 250, 236]],
    ],
  },
  {
    cord: [255, 214, 220],
    stops: [
      [0, [255, 236, 214]],
      [0.28, [255, 190, 170]],
      [0.52, [255, 138, 176]],
      [0.76, [240, 116, 214]],
      [1, [255, 206, 122]],
    ],
  },
];
const BRIGHT_PALETTES = PALETTES.length;
// An older Phencord: the first palette after some years in the sun.
const FADED = PALETTES.length;
PALETTES.push({
  cord: mix(PALETTES[0].cord, [222, 212, 190], 0.6),
  stops: PALETTES[0].stops.map(([at, color]) => [at, mix(color, [222, 212, 190], 0.56)]),
});
// Cotton without any dye.
const UNDYED = -1;

function colorOf(palette, share) {
  const { stops } = PALETTES[palette];
  const at = clamp(share, 0, 1);
  const next = Math.max(
    1,
    stops.findIndex(([stop]) => at <= stop),
  );
  const [low, high] = [stops[next - 1], stops[next]];
  return mix(low[1], high[1], (at - low[0]) / (high[0] - low[0]));
}
const colorAt = (palette, y) => (palette === UNDYED ? COTTON : colorOf(palette, (y - 30) / 545));
const cordColor = (palette) => (palette === UNDYED ? COTTON : PALETTES[palette].cord);

// ---- Lines ----

function stroke(g, width, style, trace, cap = 'round') {
  g.lineCap = cap;
  g.lineWidth = width;
  g.strokeStyle = style;
  g.beginPath();
  trace();
  g.stroke();
}

function disc(g, x, y, radius, style) {
  g.fillStyle = style;
  g.beginPath();
  g.arc(x, y, radius, 0, TAU);
  g.fill();
}

function canvasOf(width, height) {
  const canvas = document.createElement('canvas');
  canvas.width = width;
  canvas.height = height;
  return canvas;
}

// ---- The board ----

// Black and white grains, `strength` says how much of them is seen.
function noise(width, height, random, strength) {
  const canvas = canvasOf(width, height);
  const g = canvas.getContext('2d');
  const image = g.createImageData(width, height);
  for (let i = 0; i < image.data.length; i += 4) {
    image.data.fill(random() < 0.5 ? 0 : 255, i, i + 3);
    image.data[i + 3] = random() * 255 * strength;
  }
  g.putImageData(image, 0, 0);
  return canvas;
}

// Wood with matt paint on it. `width` and `height` are pixels of the canvas.
function paintBoard(g, width, height) {
  const random = randomFrom(7);
  g.setTransform(1, 0, 0, 1, 0, 0);
  g.fillStyle = '#12505c';
  g.fillRect(0, 0, width, height);
  // The paint is hardly uneven, on top of it lies the fine tooth of the roller.
  g.imageSmoothingQuality = 'high';
  for (const [cells, strength] of [
    [5, 0.05],
    [140, 0.014],
  ]) {
    const rows = Math.max(2, Math.round((cells * height) / width));
    g.drawImage(noise(cells, rows, random, strength), 0, 0, width, height);
  }
  g.fillStyle = g.createPattern(noise(240, 240, random, 0.067), 'repeat');
  g.fillRect(0, 0, width, height);
  // The light comes from the top left, and so do all shadows.
  const [x, y] = [width * 0.3, height * 0.12];
  const light = g.createRadialGradient(x, y, 0, x, y, Math.hypot(width, height) * 0.92);
  light.addColorStop(0, 'rgba(96,206,212,.13)');
  light.addColorStop(0.35, 'rgba(40,140,152,.03)');
  light.addColorStop(1, 'rgba(0,18,28,.42)');
  g.fillStyle = light;
  g.fillRect(0, 0, width, height);
}

// ---- Pins ----

function paintBall(g, radius, colors) {
  const shine = g.createRadialGradient(-radius * 0.36, -radius * 0.42, radius * 0.05, 0, 0, radius);
  [0, 0.38, 0.82, 1].forEach((at, i) => shine.addColorStop(at, colors[i]));
  disc(g, 0, 0, radius, shine);
}

const PINS = {
  steel: { radius: 2.75, paint: (g) => paintBall(g, 2.75, ['#ffffff', '#cfd8d8', '#8b9a9c', '#54656a']) },
  brass: { radius: 2.75, paint: (g) => paintBall(g, 2.75, ['#fffbe6', '#eec677', '#b07f34', '#6b4617']) },
  eye: {
    radius: 5.2,
    paint(g) {
      paintBall(g, 5.2, ['#5a6468', '#15191c', '#050708', '#000']);
      disc(g, -1.7, -1.9, 1.3, '#fff');
    },
  },
};

// Pins are painted once for a scale and then stamped, there are too many of them
// to paint each one in every frame.
function makePins(scale) {
  for (const pin of Object.values(PINS)) {
    const pixels = Math.ceil((pin.radius + 1) * 2 * scale);
    pin.image = canvasOf(pixels, pixels);
    pin.size = pixels / scale;
    const g = pin.image.getContext('2d');
    g.setTransform(scale, 0, 0, scale, pixels / 2, pixels / 2);
    pin.paint(g);
  }
}

function stampPin(g, pin, x, y, alpha = 1, grown = 1) {
  if (alpha <= 0) return;
  const size = pin.size * grown;
  g.globalAlpha = alpha;
  g.drawImage(pin.image, x - size / 2, y - size / 2, size, size);
  g.globalAlpha = 1;
}

// A pin that has fallen out, seen from the side.
function paintFallenPin(g, x, y, angle, size) {
  const line = (width, style, x1, y1, x2, y2, cap) =>
    stroke(g, width, style, () => (g.moveTo(x1, y1), g.lineTo(x2, y2)), cap);
  g.save();
  g.translate(x, y);
  g.scale(size * 1.12, size * 1.12);
  g.save();
  g.translate(3, 3.4);
  g.rotate(angle);
  line(2, 'rgba(3,22,28,.4)', -11, 0, 9, 0);
  line(3, 'rgba(3,22,28,.4)', -11, -3, -11, 3);
  g.restore();
  g.rotate(angle);
  line(2, '#8d6a33', -10, 0, 8, 0);
  line(0.8, '#f3d493', -10, -0.5, 8, -0.5);
  g.fillStyle = '#b78a40';
  g.beginPath();
  g.moveTo(8, -1);
  g.lineTo(11.5, 0);
  g.lineTo(8, 1);
  g.fill();
  line(2.6, '#7a5522', -11, -2.7, -11, 2.7);
  line(1.4, '#f7dda0', -11.3, -2.5, -11.3, 1.6);
  g.restore();
}

// ---- Chalk ----

// Chalk is grains and not a line. `firm` is the pressure of the hand, `share`
// how much of the line is drawn already.
function paintChalk(g, points, { alpha, width, seed, firm = 0, share = 1 }) {
  if (alpha <= 0 || share <= 0) return;
  const random = randomFrom((seed + 3) * 7919);
  let left = Infinity;
  if (share < 1) {
    left = 0;
    for (let i = 1; i < points.length; i++) {
      left += Math.hypot(points[i][0] - points[i - 1][0], points[i][1] - points[i - 1][1]);
    }
    left *= share;
  }
  g.fillStyle = '#eef3ea';
  for (let i = 0; i < points.length - 1 && left > 0; i++) {
    const [x, y] = points[i];
    const length = Math.hypot(points[i + 1][0] - x, points[i + 1][1] - y) || 1;
    const dx = (points[i + 1][0] - x) / length;
    const dy = (points[i + 1][1] - y) / length;
    for (let s = 0; s < Math.min(length, left); s += 0.55 - firm * 0.37) {
      const pressure = lerp(0.68 + 0.32 * Math.sin((i * 3 + s) * 0.11 + seed), 1, firm * 0.8);
      const aside = (random() + random() - 1) * width;
      const grain = 0.45 + random() * 0.7;
      g.globalAlpha = alpha * clamp(pressure * (0.25 + random() * 0.75), 0, 1);
      g.fillRect(x + dx * s - dy * aside - grain / 2, y + dy * s + dx * aside - grain / 2, grain, grain);
    }
    left -= length;
  }
  g.globalAlpha = 1;
}

// A ring around an empty hole, drawn by hand and a bit more than once around.
function paintChalkRing(g, x, y, seed, alpha, share) {
  const ring = Array.from({ length: 41 }, (_, i) => {
    const angle = -2.2 + seed + (i / 40) * TAU * 1.16;
    const radius = 9.6 + i * 0.05 + Math.sin(angle * 2 + seed) * 0.9;
    return [x + Math.cos(angle) * radius, y + Math.sin(angle) * radius * 0.94];
  });
  paintChalk(g, ring, { alpha, width: 1.15, seed, firm: 1, share });
}

// ---- The free cord ----

function traceSoft(g, points, dx = 0, dy = 0) {
  const last = points.length - 1;
  g.moveTo(points[0].x + dx, points[0].y + dy);
  for (let i = 1; i < last; i++) {
    const [p, q] = [points[i], points[i + 1]];
    g.quadraticCurveTo(p.x + dx, p.y + dy, (p.x + q.x) / 2 + dx, (p.y + q.y) / 2 + dy);
  }
  g.lineTo(points[last].x + dx, points[last].y + dy);
}

// Two plies, seen as short slanted strokes along the cord.
function paintTwist(g, points) {
  stroke(g, 0.7, 'rgba(60,40,20,.3)', () => {
    let start = 0;
    for (let i = 0; i < points.length - 1; i++) {
      const [p, q] = [points[i], points[i + 1]];
      const length = Math.hypot(q.x - p.x, q.y - p.y) || 1;
      const ux = (q.x - p.x) / length;
      const uy = (q.y - p.y) / length;
      let s = start;
      for (; s < length; s += 3) {
        const [x, y] = [p.x + ux * s, p.y + uy * s];
        g.moveTo(x - ux * 1.1 - uy * 1.05, y - uy * 1.1 + ux * 1.05);
        g.lineTo(x + ux * 1.1 + uy * 1.05, y + uy * 1.1 - ux * 1.05);
      }
      start = s - length;
    }
  });
}

// The color climbs up from the last point, `climbed` says how far it is.
function paintFreeCord(g, points, { color, below, climbed, frayed }) {
  const last = points.length - 1;
  stroke(g, 2.3, 'rgba(3,22,28,.34)', () => traceSoft(g, points, 6, 8.5));
  if (frayed) paintFrayedEnd(g, points, climbed > 0 ? color : below);
  stroke(g, 3.5, 'rgba(5,24,30,.55)', () => traceSoft(g, points));
  stroke(g, 2.3, css(below), () => traceSoft(g, points));
  if (climbed > 0) {
    const from = last * (1 - climbed);
    const whole = Math.floor(from);
    stroke(g, 2.3, css(color), () => {
      g.moveTo(points[last].x, points[last].y);
      for (let i = last - 1; i > whole; i--) g.lineTo(points[i].x, points[i].y);
      if (whole < last) {
        const [p, q] = [points[whole], points[whole + 1]];
        g.lineTo(lerp(p.x, q.x, from - whole), lerp(p.y, q.y, from - whole));
      }
    });
  }
  paintTwist(g, points);
}

function paintFrayedEnd(g, points, color) {
  const { x, y } = points[points.length - 1];
  const before = points[points.length - 3];
  const down = Math.atan2(y - before.y, x - before.x);
  for (const [spread, length] of [
    [-0.5, 7],
    [-0.16, 10],
    [0.2, 8.5],
    [0.55, 6.5],
  ]) {
    const hair = () => {
      g.moveTo(x - Math.cos(down) * 2, y - Math.sin(down) * 2);
      const [cx, cy] = [x + Math.cos(down) * length * 0.55, y + Math.sin(down) * length * 0.55];
      g.quadraticCurveTo(cx, cy, x + Math.cos(down + spread) * length, y + Math.sin(down + spread) * length);
    };
    stroke(g, 1.9, 'rgba(5,24,30,.5)', hair);
    stroke(g, 0.9, css(color), hair);
  }
}

// A tangle is one closed run of cord that crosses itself again and again.
const TANGLE = Array.from({ length: 281 }, (_, i) => {
  const t = (i / 280) * TAU;
  return [
    13 * Math.sin(3 * t + 0.4) + 8.5 * Math.sin(7 * t + 2.1) + 4.5 * Math.sin(11 * t + 0.3),
    9.5 * Math.cos(4 * t + 1.1) + 7 * Math.sin(9 * t + 0.6) + 3.4 * Math.cos(13 * t + 2),
  ];
});

function paintTangle(g, x, y, size, color) {
  const last = TANGLE.length - 1;
  const run = (from, to, dx, dy) => {
    for (let i = from; i <= to; i++) {
      const point = [x + dx + TANGLE[i][0] * size, y + dy + TANGLE[i][1] * size];
      if (i === from) g.moveTo(...point);
      else g.lineTo(...point);
    }
  };
  stroke(g, 2.2, 'rgba(3,22,28,.32)', () => run(0, last, 5, 7));
  // Short pieces one after the other, so that each piece lies on the ones before.
  for (let i = 0; i < last; i += 14) {
    const end = Math.min(last, i + 14);
    const heat = 0.5 - 0.5 * Math.cos((i / last) * TAU);
    stroke(g, 3.5, 'rgba(5,24,30,.62)', () => run(i, end, 0, 0), 'butt');
    stroke(g, 2.1, css(mix(color, RED, heat)), () => run(i, end, 0, 0));
  }
}

// The brass ring that leads the cord around the pins.
function paintRing(g, x, y) {
  const circle = (dx, dy) => () => g.arc(x + dx, y + dy, 5, 0, TAU);
  stroke(g, 2.4, 'rgba(3,22,28,.4)', circle(5, 7));
  stroke(g, 3, '#7a5522', circle(0, 0));
  stroke(g, 1.7, '#f0ca7e', circle(-0.3, -0.4));
}
