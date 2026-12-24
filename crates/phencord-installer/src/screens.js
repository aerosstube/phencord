// What the window says and shows in every state: a title, a text, the main
// button, what else can be done, and the picture. It reads the state that
// installer.js keeps and changes nothing.

const RESTARTS = 'If Discord is open, it restarts.';
const STAYS = 'Your usual Discord stays as it is.';
const TAKES = 'This takes a few seconds, sometimes a minute.';

const START = { label: 'Start Discord', run: start };
const REPAIR = {
  label: 'Repair',
  hint: `Puts every file of Phencord back in place. ${RESTARTS}`,
  run: repair,
};
const SAFE = {
  label: 'Start without plugins',
  hint: `For this one time. ${RESTARTS}`,
  run: startSafe,
};
const OTHER = {
  label: 'Choose another Discord',
  hint: 'Also one in an unusual place',
  run: ask('choose'),
};
const AGAIN = {
  label: 'Download Discord again',
  hint: `A fresh copy, with Phencord in it. ${RESTARTS}`,
  run: setup,
};
const REMOVE = { label: 'Uninstall', hint: 'Your settings and themes stay', run: ask('uninstall') };

// ---- Pictures, see `QUIET` in motion.js ----

const PLUGGED = { dyed: 1, brass: true, card: 0 };
const PARTLY = { dyed: 0.62, brass: true, card: 0.38 };
const FADED_BIRD = { dyed: 1, palette: FADED, brass: true, card: 0.46 };
// The color is back on the card, the cord has come off, the bird hangs loose.
const UNPLUGGED = { slack: 0.45, brass: true, unplugged: true };
// Pins are missing like in the sentence of the program, up to three. It names
// no number when all of them are gone.
const damaged = (trouble) => ({
  ...PLUGGED,
  card: 0.31,
  lost: Math.min(3, Number((/^\d+/.exec(trouble) || [3])[0])),
});

// ---- Nothing is running ----

function idleScreen() {
  const t = target();
  const own = `v${snapshot.version}`;
  const fine = {
    title: 'Phencord is in Discord Phoenix',
    note: hasDyed ? 'Themes do this to all of Discord' : 'Click the bird for other colors',
    main: START,
    picture: PLUGGED,
    dyeable: true,
  };
  if (!t) {
    return {
      title: 'Discord Phoenix is not on this computer yet',
      text: 'One click gets it from Discord and adds Phencord. The download is 240 to 370 MB.',
      note: STAYS,
      main: { label: 'Download and install', run: setup },
      more: [
        {
          label: 'I have Discord Phoenix already',
          hint: 'Show the installer where it is',
          run: ask('choose'),
        },
      ],
      picture: { laid: 0 },
    };
  }
  const there = t.phencord_version ? `v${t.phencord_version}` : '';
  // All Discords share one folder of plugins. A new copy would bring the older
  // ones of this installer, so it is not offered next to a newer Phencord.
  const again = snapshot.installs.some((install) => install.phencord === 'newer') ? [] : [AGAIN];

  if (t.phencord === 'none') {
    // With Phencord in another Discord nobody knows whether it was in this one.
    const wasHere = snapshot.was_here && snapshot.installs.every((install) => install.phencord === 'none');
    return {
      title: 'Discord Phoenix is here, but without Phencord',
      text: wasHere
        ? `It was in this Discord before. When Discord updates itself, Phencord has to go in again. ${RESTARTS}`
        : `Phencord brings plugins, themes and wallpapers. ${RESTARTS}`,
      note: STAYS,
      main: { label: 'Install Phencord', run: install },
      more: [OTHER, ...again],
      picture: { brass: wasHere },
    };
  }
  if (t.phencord === 'older') {
    // Libraries before v0.3.6 do not say their version, and another build of
    // the same version counts as older too.
    let text = `This installer brings ${own}.`;
    if (there && there !== own) text = `You have ${there}, this installer brings ${own}.`;
    return {
      title: there === own ? `Another build of ${own} is in Discord` : 'There is a newer Phencord',
      text: `${text} Your settings stay. ${RESTARTS}`,
      main: { label: `Update to ${own}`, run: install },
      more: [{ ...START, hint: 'Without the update' }, OTHER, ...again, REMOVE],
      picture: FADED_BIRD,
    };
  }
  if (t.phencord === 'newer') {
    // Never a way back to an older one.
    return {
      ...fine,
      text: `It is ${there || 'a version'}, newer than this installer.`,
      more: [SAFE, OTHER, REMOVE],
    };
  }
  if (refused) {
    return {
      title: 'This Discord does not start',
      text: 'Its signature does not match, so macOS refuses it. Repair signs it again, your settings stay.',
      main: REPAIR,
      more: [REMOVE],
      picture: { ...PLUGGED, card: 0.31, knot: true },
    };
  }
  if (t.trouble) {
    return {
      title: t.trouble.replace(/\.$/, ''),
      text: `That can be why something does not work. Repair puts them back, your settings stay. ${RESTARTS}`,
      main: REPAIR,
      more: [{ label: 'Start Discord anyway', hint: 'Without the missing files', run: start }, SAFE, REMOVE],
      picture: damaged(t.trouble),
    };
  }
  if (unknown) {
    const newer = update && update.has_update;
    return {
      title: 'This Discord is new to Phencord',
      text: 'It starts, but parts of Phencord may not work until the next version comes out.',
      detail: unknown,
      main: newer ? { label: `Get v${update.latest}`, run: getUpdate } : START,
      more: [...(newer ? [{ ...START, hint: 'As it is' }] : []), REPAIR, SAFE, OTHER, ...again, REMOVE],
      picture: PARTLY,
    };
  }
  const hasPages = snapshot.os === 'macos' || snapshot.arch !== 'aarch64';
  return {
    ...fine,
    text: hasPages
      ? `${own}, all in order. In Discord look for Phencord Settings in User Settings.`
      : `${own}, all in order. In Discord for ARM it has no settings pages yet.`,
    more: [REPAIR, SAFE, OTHER, ...again, REMOVE],
  };
}

// ---- A command is running ----

const megabytes = (bytes) => Math.round(bytes / 1e6);

function downloadShare() {
  if (work.total > 0) return work.done / work.total;
  // Without a total nobody knows how far it is.
  return 0.95 * (1 - Math.exp(-work.done / 2e8));
}

function workPicture() {
  const { step } = work;
  if (step === 'phoenix') {
    if (work.done > 0) return { laid: downloadShare(), slack: 1 };
    // The same step without numbers comes before the download and after it.
    return progress.length ? { slack: 1, work: 'tighten' } : { laid: 0, slack: 1 };
  }
  if (step === 'phencord') {
    if (running.was === 'none') return { brass: !!running.picture.brass, work: 'color' };
    if (running.was === 'older') return { work: 'color', brass: true, card: 0.46 };
    return { slack: 0.6, card: 0, ...running.picture, knot: false, work: 'tighten' };
  }
  if (step === '' && running.action === 'uninstall') return { brass: true, work: 'bleach' };
  return idleScreen().picture;
}

function workScreen() {
  let label = 'One moment';
  if (work.total > 0) label = `${megabytes(work.done)} of ${megabytes(work.total)} MB`;
  else if (work.done > 0) label = `${megabytes(work.done)} MB`;
  let text = work.note || '';
  if (!text && work.label === 'Closing Discord') text = 'It starts again afterwards.';
  const changes = work.step === 'phencord' || work.step === '' || progress.length > 0;
  if (!text && !work.done && changes) text = TAKES;
  return {
    title: work.label,
    text: work.hint || text,
    note: timeLeft(),
    busy: label,
    picture: workPicture(),
  };
}

function timeLeft() {
  if (!(work.total > 0) || secondsLeft === Infinity) return '';
  if (secondsLeft < 8) return 'A few seconds left';
  if (secondsLeft < 55) return `About ${Math.ceil(secondsLeft / 10) * 10} seconds left`;
  if (secondsLeft < 100) return 'About a minute left';
  return `About ${Math.round(secondsLeft / 60)} minutes left`;
}

// ---- All of them ----

function currentScreen() {
  if (running) return workScreen();
  const idle = idleScreen();
  if (failure) return failedScreen(idle);
  if (asking === 'uninstall') {
    return {
      ...idle,
      title: 'Take Phencord out of this Discord?',
      text: `Your settings and themes stay in the Phencord folder. ${RESTARTS}`,
      note: '',
      detail: '',
      main: { label: 'Uninstall', run: uninstall },
      more: [],
      tag: { label: 'Back', run: ask('') },
    };
  }
  if (asking === 'choose') {
    return {
      ...idle,
      title: snapshot.installs.length ? 'Which Discord?' : 'Where is Discord Phoenix?',
      text: '',
      note: '',
      detail: '',
      main: { label: 'Use it', run: useChosen },
      more: [],
      tag: { label: 'Back', run: ask('') },
    };
  }
  if (news === 'removed') {
    return {
      ...idle,
      title: 'Phencord is gone',
      text: 'Your settings and themes are still in its folder, if you come back.',
      note: RESTARTS,
      main: { label: 'Install again', run: install },
      more: [{ ...START, hint: 'Without Phencord' }, OTHER],
      picture: UNPLUGGED,
    };
  }
  if (news === 'started') {
    return {
      ...idle,
      title: startedSafe ? 'Discord is starting without plugins' : 'Discord is starting',
      text: 'You can close this window.',
      note: '',
      main: { label: 'Close', run: () => send({ action: 'quit' }) },
      picture: { ...idle.picture, knot: false, lost: 0, flying: true },
      dyeable: false,
    };
  }
  return idle;
}

function failedScreen(idle) {
  const { title, text, detail, action } = failure;
  const release = {
    label: 'Open the release page',
    hint: 'The new installer is there too',
    run: () => send({ action: 'open_url', url: update.url }),
  };
  // The main button does what is needed next. Most of the time that is what has
  // just failed.
  const again = action && action === ACTION_OF.get(idle.main.run);
  // A download that breaks off leaves the bird as far as it was.
  const stuck = action === 'setup' && !target() ? { laid: null, slack: 1 } : idle.picture;
  return {
    ...idle,
    title,
    text,
    detail,
    note: again && action === 'install' ? RESTARTS : '',
    main: again
      ? { label: 'Try again', run: startedSafe ? startSafe : idle.main.run }
      : idle.main,
    more: [...(failure.offer_release && update ? [release] : []), ...idle.more],
    picture: { ...stuck, knot: true },
    dyeable: false,
  };
}
