// The conversation with the program. It answers with events
// (`window.__phencordEvent`), the page sends commands. What is installed is
// always read from the last snapshot, so the one main button can do the next
// thing that is needed.

let snapshot = null;
let chosen = '';
let running = null; // the command that runs right now
let work = {}; // what the program says about it
let progress = []; // the last seconds of a download
let secondsLeft = Infinity; // as long as nobody can know
let asking = ''; // '', 'uninstall' or 'choose'
let failure = null;
let news = ''; // 'removed' or 'started'
let startedSafe = false;
let unknown = null; // findings about a Discord that this Phencord does not know
let refused = false; // the system does not start this Discord
let update = null;
let hasDyed = false; // the bird has had other colors
let wantsFocus = false; // the main button had the focus when it was switched off
let now = {}; // the screen that is shown

function send(command) {
  window.ipc.postMessage(JSON.stringify(command));
}

function el(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text) node.textContent = text;
  return node;
}

function target() {
  return (snapshot && snapshot.installs.find((i) => i.path === chosen)) || null;
}

// ---- What can be done ----

function run(command) {
  if (running) return;
  const t = target();
  const was = t && command.action !== 'setup' ? t.phencord : 'none';
  running = { ...command, was, picture: snapshot ? idleScreen().picture : {} };
  work = { label: 'One moment' };
  progress = [];
  secondsLeft = Infinity;
  asking = '';
  failure = null;
  news = '';
  startedSafe = !!command.safe;
  render();
  send(command);
}

function setup() {
  run({ action: 'setup' });
}
function install() {
  run({ action: 'install', path: chosen, repair: false });
}
function repair() {
  run({ action: 'install', path: chosen, repair: true });
}
function start() {
  run({ action: 'launch', path: chosen, safe: false });
}
function startSafe() {
  run({ action: 'launch', path: chosen, safe: true });
}
function uninstall() {
  run({ action: 'uninstall', path: chosen });
}
function ask(what) {
  return () => {
    asking = what;
    failure = null;
    if (what === 'choose') fillChooser();
    render();
  };
}
function getUpdate() {
  if (update.can_self_update) {
    run({ action: 'self_update' });
    return;
  }
  send({ action: 'open_url', url: update.url });
  $('dyeBtn').hidden = true;
  $('note').hidden = false;
  setText('note', 'It opens in your browser');
}
const ACTION_OF = new Map([
  [setup, 'setup'],
  [install, 'install'],
  [repair, 'install'],
  [start, 'launch'],
  [getUpdate, 'self_update'],
]);

// ---- The words and the buttons ----

function setText(id, text) {
  const node = $(id);
  if (node.textContent === text) return false;
  node.textContent = text;
  return true;
}

// A window that nobody sees stands still, its words would stay invisible.
const mayMove = () => !calm.matches && !document.hidden;

function fadeIn(...ids) {
  if (!mayMove()) return;
  for (const id of ids) {
    $(id).animate([{ opacity: 0 }, { opacity: 1 }], { duration: 260, easing: 'ease-out' });
  }
}

function render() {
  if (!snapshot) {
    // Even the first answer can be an error, then there is nothing else to show.
    if (failure) {
      setText('title', failure.title);
      setText('text', failure.text);
    }
    return;
  }
  const first = document.body.classList.contains('waiting');
  now = currentScreen();

  const changed = setText('title', now.title);
  setText('text', now.text || '');
  // The bird is for the mouse, its note does the same for the keyboard.
  $('note').hidden = !!now.dyeable;
  $('dyeBtn').hidden = !now.dyeable;
  setText(now.dyeable ? 'dyeBtn' : 'note', now.note || '');
  setText('version', `v${snapshot.version}`);
  if (changed) fadeIn('words', 'mainLabel');

  const main = $('mainBtn');
  const hadFocus = document.activeElement === main;
  setText('mainLabel', now.main ? now.main.label : now.busy);
  main.disabled = !now.main;
  hover.main = now.main && main.matches(':hover') ? 1 : 0;
  // A button that is switched off loses the focus, it gets it back afterwards.
  if (hadFocus && main.disabled) wantsFocus = true;
  if (wantsFocus && !main.disabled) {
    main.focus({ preventScroll: true });
    wantsFocus = false;
  }

  const newer = !!update && update.has_update && !running;
  $('updateBtn').hidden = !newer;
  $('version').hidden = newer;
  if (newer) setText('updateBtn', `Get v${update.latest}`);

  renderSheet();
  (first ? showFirst : show)(now.picture);
  document.body.classList.remove('waiting');
  fitWords();
}

// Between the wing and the card, in units of the stage.
const ROOM_FOR_WORDS = 138;

// Not every system has a narrow font. Long words get smaller letters, so that a
// title stays below the wing and a label stays on its paper.
function fitWords() {
  const title = $('title');
  for (let size = 2.7; size >= 1.9; size -= 0.2) {
    title.style.fontSize = `${size}em`;
    if ($('words').offsetHeight <= ROOM_FOR_WORDS * view.scale) break;
  }
  const wound = Math.max(goal.card, 0.54 * (1 - goal.laid));
  const room = { mainLabel: CARD.width - labelStart(wound) - 26, tagLabel: 45 };
  for (const [id, width] of Object.entries(room)) {
    const label = $(id);
    label.style.fontSize = '';
    const range = document.createRange();
    range.selectNodeContents(label);
    const share = (width * view.scale) / range.getBoundingClientRect().width;
    if (share < 1) label.style.fontSize = `${parseFloat(getComputedStyle(label).fontSize) * share}px`;
  }
}

// ---- The sheet: more to do, the technical text, or the choice of a Discord ----

let sheet = ''; // '', 'more', 'details' or 'chooser'

function rowsOfSheet() {
  if (now.busy) return [];
  const details = {
    label: 'Technical text',
    hint: 'For a question or a report',
    run: () => openSheet('details'),
  };
  return [...(now.detail ? [details] : []), ...now.more];
}

function renderSheet() {
  const rows = rowsOfSheet();
  if (asking === 'choose' && !running) sheet = 'chooser';
  else if (sheet === 'chooser' || !rows.length || (sheet === 'details' && !now.detail)) sheet = '';

  const tag = now.tag || (rows.length ? { label: 'More', run: () => openSheet(sheet ? '' : 'more') } : null);
  $('tagBtn').hidden = !tag;
  $('tagBtn').onclick = tag && tag.run;
  setText('tagLabel', tag ? tag.label : '');
  $('tagBtn').toggleAttribute('aria-haspopup', !!tag && tag.label === 'More');

  // Only when they are others, else a new event would take the focus away.
  const list = JSON.stringify(rows.map((row) => [row.label, row.hint]));
  if ($('rows').dataset.list !== list) {
    $('rows').dataset.list = list;
    $('rows').replaceChildren(...rows.map(buildRow));
  }
  setText('tech', now.detail || '');
  showSheet();
}

function buildRow({ label, hint, run: act }) {
  const row = el('button', 'row');
  row.type = 'button';
  row.append(el('b', '', label), el('small', '', hint));
  row.addEventListener('click', () => {
    closeSheet();
    act();
  });
  return row;
}

function openSheet(what) {
  sheet = what;
  showSheet();
  if (what === 'details') $('tech').focus();
}

function showSheet() {
  const node = $('sheet');
  const wasHidden = node.hidden;
  $('rows').hidden = sheet !== 'more';
  $('details').hidden = sheet !== 'details';
  $('chooser').hidden = sheet !== 'chooser';
  node.hidden = !sheet;
  $('tagBtn').setAttribute('aria-expanded', String(!!sheet));
  // The sheet lies on the words and is never lower than they are. The ends of
  // their last letters would still look out below it.
  $('words').style.visibility = sheet ? 'hidden' : '';
  if (!sheet) return;
  node.style.minHeight = `${$('words').offsetHeight + 12 * view.scale}px`;
  soil('sheet');
  wake();
  if (wasHidden && mayMove()) {
    const from = { transform: 'rotate(-2.2deg) translateY(-10px) scale(1.03)' };
    node.animate([from, { transform: 'none' }], { duration: 220, easing: 'cubic-bezier(.2,.8,.3,1.25)' });
  }
}

function closeSheet() {
  sheet = '';
  showSheet();
}

function copyDetails() {
  const { textContent: text } = $('tech');
  const select = () => {
    getSelection().selectAllChildren($('tech'));
    document.execCommand('copy');
    getSelection().removeAllRanges();
  };
  // The clipboard needs a secure page, not every engine takes ours for one.
  if (navigator.clipboard) navigator.clipboard.writeText(text).catch(select);
  else select();
  $('copyBtn').textContent = 'Copied';
  setTimeout(() => ($('copyBtn').textContent = 'Copy'), 1600);
}

function dyeBird() {
  hasDyed = true;
  takeNextPalette();
  render();
}

// Typing a path takes the choice off the list, so the last word counts.
function useChosen() {
  const picked = document.querySelector('#found input:checked');
  const path = picked ? picked.value : $('otherPath').value.trim();
  if (path) run({ action: 'init', path });
  else $('otherPath').focus();
}

function fillChooser() {
  $('chooserTitle').textContent = snapshot.installs.length ? 'Which Discord?' : 'Where is Discord Phoenix?';
  $('otherPath').placeholder = snapshot.path_example;
  $('found').replaceChildren(
    ...snapshot.installs.map((install) => {
      const row = el('label', 'row');
      const radio = el('input');
      radio.type = 'radio';
      radio.name = 'discord';
      radio.value = install.path;
      radio.checked = install.path === chosen;
      // A long path may break after each folder.
      const folders = install.path.match(/[^\\/]*[\\/]?/g).flatMap((part) => [part, el('wbr')]);
      const path = el('small');
      path.append(...folders);
      row.append(radio, el('b', '', install.label), path);
      return row;
    }),
  );
}

// ---- What the program says ----

function follow({ done, total }) {
  const at = performance.now();
  progress.push({ at, done });
  while (progress.length > 2 && at - progress[1].at > 10000) progress.shift();
  const [first] = progress;
  const seconds = (at - first.at) / 1000;
  if (!total || seconds < 3 || done <= first.done) return;
  const left = ((total - done) * seconds) / (done - first.done);
  // The speed goes up and down. The words follow it up only when it has really
  // become slower, else they would jump there and back.
  if (left < secondsLeft || left > secondsLeft * 1.6) secondsLeft = left;
}

const EVENTS = {
  snapshot(evt) {
    snapshot = evt.data;
    if (snapshot.chosen !== chosen) [unknown, refused] = [null, false];
    chosen = snapshot.chosen || '';
    render();
  },
  knows_discord(evt) {
    // The answer takes a while, by then somebody can have chosen another one.
    if (evt.path !== chosen) return;
    unknown = evt.known ? null : evt.detail;
    refused = !evt.starts;
    render();
  },
  work(evt) {
    running = running || { was: 'none', picture: {} };
    work = { ...evt, hint: work.hint };
    if (evt.done > 0) follow(evt);
    render();
  },
  // Comes after every command, also when it failed.
  idle() {
    running = null;
    render();
  },
  finished(evt) {
    news = evt.what;
  },
  failed(evt) {
    failure = {
      title: evt.title,
      text: evt.message,
      detail: evt.detail,
      offer_release: evt.offer_release,
      action: running && running.action,
    };
    news = '';
    render();
  },
  wait() {
    work.hint = 'Please wait until this is finished, then close the window.';
    render();
  },
  update(evt) {
    update = evt.data;
    render();
  },
};

window.__phencordEvent = (evt) => {
  const handler = EVENTS[evt.type];
  if (handler) handler(evt);
};

// ---- Hands ----

for (const [id, name] of [
  ['mainBtn', 'main'],
  ['tagBtn', 'tag'],
]) {
  const button = $(id);
  const raise = (height) => () => {
    hover[name] = button.disabled ? 0 : height;
    wake();
  };
  button.addEventListener('pointerenter', raise(1));
  button.addEventListener('pointerleave', raise(0));
  button.addEventListener('pointerdown', raise(-1.4));
  button.addEventListener('pointerup', raise(1));
}
$('mainBtn').addEventListener('pointerenter', () => {
  if (now.main && now.dyeable) playChord(3, 0.5, true);
});
$('mainBtn').addEventListener('click', () => now.main && now.main.run());
$('updateBtn').addEventListener('click', getUpdate);
$('dyeBtn').addEventListener('click', dyeBird);
$('copyBtn').addEventListener('click', copyDetails);
$('closeBtn').addEventListener('click', closeSheet);
$('chooser').addEventListener('submit', (event) => {
  event.preventDefault();
  useChosen();
});
$('otherPath').addEventListener('input', () => {
  for (const radio of document.querySelectorAll('#found input')) radio.checked = false;
});
// The menu of the engine is for web pages. It stays where text can be copied.
window.addEventListener('contextmenu', (event) => {
  if (!event.target.closest('input') && !String(getSelection())) event.preventDefault();
});

const isOverPage = (event) => !!event.target.closest('button, #sheet');
let lastPoint = null;
window.addEventListener('pointermove', (event) => {
  const point = toStage(event.clientX, event.clientY);
  const over = !isOverPage(event);
  if (lastPoint && over) pluck(lastPoint, point);
  lastPoint = point;
  document.body.style.cursor = now.dyeable && over && isOverBird(point) ? 'pointer' : '';
});
document.documentElement.addEventListener('pointerleave', () => (lastPoint = null));
window.addEventListener('pointerdown', (event) => {
  if (sheet && sheet !== 'chooser' && !isOverPage(event)) closeSheet();
});
window.addEventListener('click', (event) => {
  if (now.dyeable && !isOverPage(event) && isOverBird(toStage(event.clientX, event.clientY))) dyeBird();
});

window.addEventListener('keydown', (event) => {
  const rows = [...document.querySelectorAll('#rows .row')];
  if (event.key === 'Escape' && (asking || sheet)) {
    if (asking) ask('')();
    else closeSheet();
    $('tagBtn').focus({ preventScroll: true });
  } else if (event.key === 'Enter' && document.activeElement === document.body) {
    // The usual key for the main button. A question wants a real click.
    if (now.main && !asking) now.main.run();
  } else if (sheet === 'more' && ['ArrowDown', 'ArrowUp'].includes(event.key)) {
    event.preventDefault();
    const at = rows.indexOf(document.activeElement);
    const to = event.key === 'ArrowDown' ? at + 1 : at < 0 ? rows.length - 1 : at - 1;
    rows[(to + rows.length) % rows.length].focus();
  }
});

window.addEventListener('keydown', (e) => {
  const isMac = snapshot ? snapshot.os === 'macos' : /Mac/i.test(navigator.platform || '');
  if (!isMac || !e.metaKey || e.ctrlKey || e.altKey || e.shiftKey) return;
  const key = (e.key || '').toLowerCase();
  const isNonAsciiChar = key.length === 1 && key.charCodeAt(0) >= 128;
  const isQuitKey =
    key === 'q' || key === 'w' || (isNonAsciiChar && (e.code === 'KeyQ' || e.code === 'KeyW'));
  if (isQuitKey) {
    e.preventDefault();
    send({ action: 'quit' });
  }
});

function resize() {
  fitWindow();
  const { scale, left, top } = view;
  Object.assign($('stage').style, { left: `${left}px`, top: `${top}px`, fontSize: `${10 * scale}px` });
  if (!snapshot) return;
  fitWords();
  if (sheet) showSheet();
}
window.addEventListener('resize', resize);
resize();

send({ action: 'init' });
send({ action: 'check_update' });
