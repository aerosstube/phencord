// New Year on the site, loaded from December 15 to January 25 only. It winds a spool for the New Year theme, lays snow on the upper
// edges of things and hangs flakes in the air. Without snow.js all of it stands still. With it this file only says where snow lies
// and what it looks like, in the attributes that snow.js reads.

// Where snow lies: a selector, the part of the upper edge from its left end, and how far the snow stays away from round corners.
// Cards are covered as far as their cord, the one of the first screen has it at the left end on small screens.
const small = matchMedia('(max-width: 60rem)').matches;
const PLACES = [
  ['.pinned', 0, 1, 0],
  ['.window', 0, 1, 7],
  ['.sheet', 0, 1, 0],
  ['.hero .card', small ? 82 / 336 : 0, small ? 1 : 252 / 336, 0],
  ['.card', 0, 252 / 336, 0],
];
// The strip has a left end of 63 points, two parts of 160 that fit to each other in any order, and a right end of 63. The edge
// lies 17 points below its upper border, and 3 points stick out on both sides. The file has two pixels for a point.
const [END, PART, HIGH, EDGE, OUT] = [126, 320, 62, 17, 3];
// Words lie right on the wool here, so there are fewer flakes than in Discord.
const CROWD = 0.65;

// snow.js comes after this file, so that it finds the button and does not make one of its own.
const LIVE = !!document.querySelector('script[src*="snow.js"]');

const random = (seed) => () => ((seed = (seed * 16807) % 2147483647) / 2147483647);

function drift(strip, width, next) {
  const canvas = document.createElement('canvas');
  [canvas.className, canvas.width, canvas.height] = ['snow', 2 * width + 4 * OUT, HIGH];
  const pen = canvas.getContext('2d');
  const parts = Math.max(1, Math.round((width - 120) / 160));
  const at = (i) => END + Math.round((i * (canvas.width - 2 * END)) / parts);
  pen.drawImage(strip, 0, 0, END, HIGH, 0, 0, END, HIGH);
  for (let i = 0; i < parts; i++) pen.drawImage(strip, END + (next() < 0.5 ? 0 : PART), 0, PART, HIGH, at(i), 0, at(i + 1) - at(i), HIGH);
  pen.drawImage(strip, END + 2 * PART, 0, END, HIGH, canvas.width - END, 0, END, HIGH);
  return canvas;
}

function lie(strip) {
  const done = new Set();
  for (const [place, from, to, away] of PLACES) {
    for (const thing of document.querySelectorAll(place)) {
      const [left, right] = [thing.offsetWidth * from + away, thing.offsetWidth * (1 - to) + away];
      const width = Math.round(thing.offsetWidth - left - right);
      if (done.has(thing) || width < 150) continue;
      done.add(thing);
      const canvas = drift(strip, width, random(done.size * 7 + 3));
      if (LIVE) {
        const say = { snow: canvas.toDataURL(), snowHeight: HIGH / 2, snowEdge: EDGE, snowLeft: left - OUT, snowRight: right - OUT, snowZ: 1, snowSeed: done.size };
        Object.assign(thing.dataset, say);
      } else {
        canvas.style.left = `${left - OUT}px`;
        canvas.style.width = `${width + 2 * OUT}px`;
        thing.append(canvas);
      }
    }
  }
  window.PhencordSnow?.instance?.refresh();
}

// The four kinds of crates/phencord-backdrop/src/snow.rs: how many hang over 1000 by 1000 points, radius, opacity, blur, a star or a dot.
const KINDS = [
  [110, [0.8, 1.7], [0.6, 0.95], 0.5, false],
  [52, [1.8, 3.1], [0.8, 1], 0.35, false],
  [34, [3.4, 6.2], [0.85, 1], 0, true],
  [4.5, [10, 15], [0.5, 0.75], 0.36, true],
];

function hang() {
  const canvas = document.createElement('canvas');
  const [width, height, sharp] = [innerWidth, innerHeight, Math.min(devicePixelRatio, 2)];
  [canvas.className, canvas.width, canvas.height] = ['falling', width * sharp, height * sharp];
  const pen = canvas.getContext('2d');
  const next = random(11);
  pen.scale(sharp, sharp);
  pen.lineCap = 'round';
  pen.strokeStyle = pen.fillStyle = 'rgb(240 246 255)';
  for (const [crowd, radius, alpha, blur, star] of KINDS) {
    for (let left = Math.round((CROWD * crowd * width * height) / 1e6); left > 0; left--) {
      const [near, x, y, turn] = [next(), next() * width, next() * height, next() * Math.PI];
      const r = radius[0] + (radius[1] - radius[0]) * near;
      pen.globalAlpha = alpha[0] + (alpha[1] - alpha[0]) * next();
      pen.filter = blur && star ? `blur(${(r * blur) / 3}px)` : 'none';
      pen.beginPath();
      if (star) {
        pen.lineWidth = r * 0.34;
        for (let arm = 0; arm < 3; arm++) {
          const [dx, dy] = [Math.cos(turn + (arm * Math.PI) / 3) * r * 0.83, Math.sin(turn + (arm * Math.PI) / 3) * r * 0.83];
          pen.moveTo(x - dx, y - dy);
          pen.lineTo(x + dx, y + dy);
        }
        pen.stroke();
      } else {
        pen.arc(x, y, r * (1 - blur / 3), 0, 7);
        pen.fill();
      }
    }
  }
  document.querySelector('.skip').before(canvas);
}

// The button at the foot has words. snow.js finds it by its attribute, makes it work and changes the words. The flake at the end of
// the menu presses it and says the same to people who cannot see it.
function buttons() {
  const [words, flake] = ['words', 'flake'].map((name) => {
    const button = document.createElement('button');
    [button.type, button.className] = ['button', `calm ${name}`];
    return button;
  });
  words.dataset.snowToggle = '';
  words.textContent = 'Stop the snow';
  flake.innerHTML = '<svg viewBox="-12 -12 24 24" aria-hidden="true"><path d="M0-9V9M-7.8-4.5 7.8 4.5M-7.8 4.5 7.8-4.5"/></svg>';
  const show = () => {
    flake.title = words.textContent;
    flake.setAttribute('aria-label', words.textContent);
    document.documentElement.toggleAttribute('data-no-snow', words.textContent.startsWith('Start'));
  };
  new MutationObserver(show).observe(words, { childList: true, characterData: true, subtree: true });
  words.addEventListener('click', () => {
    if (!LIVE) words.textContent = words.textContent.startsWith('Stop') ? 'Start the snow' : 'Stop the snow';
  });
  flake.addEventListener('click', () => words.click());
  show();
  document.querySelector('.top nav').append(flake);
  document.querySelector('.foot nav').append(words);
}

// The New Year theme of Phencord gets a spool in front of the others. site.js runs after this file and finds it there. On the first
// page it is the one that is shown, on the page of the themes another picture is on its way already.
function wind() {
  const choice = document.querySelector('.choice:has([name=theme])');
  if (!choice) return;
  const label = choice.querySelector('label').cloneNode(true);
  const picture = choice.querySelector('.stack img').cloneNode();
  const yarn = ['#b83a30', '#f0e7d4', '#2c7a5a', '#eeb042', '#1c5a66'];
  label.querySelector('span').textContent = 'New Year';
  label.querySelectorAll('g > g ~ path').forEach((turn, i, all) => turn.setAttribute('stroke', yarn[Math.floor((i * yarn.length) / all.length)]));
  picture.alt = 'Discord Phoenix with the New Year theme, a knitted sweater with firs and snow on the edges';
  picture.loading = 'lazy';
  picture.removeAttribute('fetchpriority');
  picture.srcset = [800, 1600].map((width) => `${file(`theme-${width}.webp`)} ${width}w`).join(', ');
  picture.src = file('theme-1600.webp');
  choice.querySelector('.spools').prepend(label);
  choice.querySelector('.stack').prepend(picture);
  const [mine, before] = choice.querySelectorAll('input');
  mine.checked = !!document.querySelector('.hero');
  before.checked = !mine.checked;
}

const home = document.querySelector('link[href$="new-year.css"]').href;
const file = (name) => new URL(`media/new-year/${name}`, home).href;
wind();
buttons();
if (!LIVE) hang();
const strip = new Image();
strip.src = file('snow.webp');
strip.decode().then(() => lie(strip));
