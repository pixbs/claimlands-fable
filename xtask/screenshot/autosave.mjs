#!/usr/bin/env node
// Checks the web autosave (cl-app `save`) in headless Chromium: a started match is saved to
// `localStorage`, survives a reload and comes back through CONTINUE; corrupt and truncated saves
// are discarded; and a browser whose storage is disabled or full still plays.
// `cargo xtask screenshot` serves dist/ and runs this after the screenshots; it is not meant to be
// called by hand.
//   node xtask/screenshot/autosave.mjs --url http://127.0.0.1:PORT/
// The menu is driven with the keyboard only (docs/design/menus.md, "Input"): Tab focuses the first
// entry of a screen, Enter activates it, and a new screen focuses its first entry.

import { SURFACE_READY, frames, launch, parseArgs } from './browser.mjs';

/** The `localStorage` key of the match slot (cl-app `save::WebStorage`). */
const KEY = 'claimlands.match';
/**
 * Red (human) and Yellow (a passive computer opponent) on 42 tiles, small so it loads fast. Written
 * in the canonical form the game saves a level in (`Level`'s `Display`, defaults spelled out).
 */
const TINY =
  'CL1;n=2;seed=0;players=2;human=R;ai=Y:h0,i0;land=42;forest=10;victory=majority:60,3;' +
  'tiles=0-6L,0-3N,0CR,1-3ER,5CY,4EY,6EY';
/** Three commands on TINY: Red builds a field and ends its turn, then Yellow ends its turn. */
const COMMANDS = ['R field 1', 'R end', 'Y end'];
/** The text the game writes for that match: `Recording`'s `Display`. */
const CANONICAL = ['CLR1', TINY, ...COMMANDS].map((l) => `${l}\n`).join('');
/** The log line of the app offering that match after a reload; the time it took varies. */
const OFFERED = /^autosave: a match to continue \(3 commands, Red to move; read in \d+ ms\)$/;
/** Give up on any one wait after this long. */
const TIMEOUT_MS = 120_000;
/** Animation frames after each key, so egui sees every press on a frame of its own. */
const FRAMES_PER_KEY = 3;

/** A page of the game: its log, its errors, and the waits the checks use. */
async function open(context, url) {
  const page = await context.newPage();
  const logs = [];
  const problems = [];
  page.on('pageerror', (e) => problems.push(`page error: ${e.message}`));
  page.on('console', (m) => {
    logs.push(m.text());
    if (m.type() === 'error') problems.push(`console error: ${m.text()}`);
  });
  const game = {
    page,
    logs,
    async load() {
      logs.length = 0;
      await page.goto(url, { waitUntil: 'load' });
      await game.waitForLog(SURFACE_READY);
    },
    async reload() {
      logs.length = 0;
      await page.reload({ waitUntil: 'load' });
      await game.waitForLog(SURFACE_READY);
    },
    /** Waits until a log line matches, and returns it. */
    async waitForLog(pattern) {
      const deadline = Date.now() + TIMEOUT_MS;
      for (;;) {
        game.check();
        const line = logs.find((l) => pattern.test(l));
        if (line !== undefined) return line;
        if (Date.now() > deadline) {
          throw new Error(`no log line matching ${pattern}; the log:\n${logs.join('\n')}`);
        }
        await frames(page, 1);
      }
    },
    /** Waits until the saved text satisfies `ok`, and returns it. */
    async waitForSave(ok, what) {
      const deadline = Date.now() + TIMEOUT_MS;
      for (;;) {
        game.check();
        const saved = await game.saved();
        if (ok(saved)) return saved;
        if (Date.now() > deadline) {
          throw new Error(`the save never became ${what}; it is ${JSON.stringify(saved)}`);
        }
        await frames(page, 1);
      }
    },
    saved: () => page.evaluate((key) => localStorage.getItem(key), KEY),
    save: (text) => page.evaluate(([key, t]) => localStorage.setItem(key, t), [KEY, text]),
    /** Presses keys one frame apart, on the canvas, which takes the game's keyboard input. */
    async keys(...names) {
      await page.focus('canvas');
      for (const name of names) {
        await page.keyboard.press(name);
        await frames(page, FRAMES_PER_KEY);
      }
    },
    check() {
      if (problems.length > 0) throw new Error(problems.join('\n'));
    },
  };
  return game;
}

/** The first campaign level, started from the title screen: CAMPAIGN, then its first row. */
const START_FIRST_LEVEL = ['Tab', 'Enter', 'Enter'];
/** CONTINUE, the first entry of the title screen once there is a match to continue. */
const CONTINUE = ['Tab', 'Enter'];

/** A level-1 match with no command yet: the tag, the level line, nothing else. */
const isNewCampaignMatch = (s) =>
  s !== null && /^CLR1\nCL1;[^\n]*\n$/.test(s) && !s.includes(TINY);

async function savesAndContinues(browser, url) {
  const context = await browser.newContext();
  const game = await open(context, url);
  await game.load();
  if ((await game.saved()) !== null) throw new Error('a fresh profile already holds a save');

  // A new match is saved at once.
  await game.keys(...START_FIRST_LEVEL);
  await game.waitForSave(isNewCampaignMatch, 'the first campaign level');

  // A match with commands, written as a clipboard leaves text (CRLF, blank lines), comes back
  // after a reload as CONTINUE. Continuing puts it on screen and saves it again, in the game's own
  // form: proof the resumed match holds the same three commands on the same level.
  await game.save(`CLR1\r\n\r\n${TINY}\r\n${COMMANDS.join('\r\n')}\r\n`);
  await game.reload();
  await game.waitForLog(OFFERED);
  await game.keys(...CONTINUE);
  await game.waitForSave((s) => s === CANONICAL, 'the resumed match');

  // The resumed match survives another reload unchanged.
  await game.reload();
  await game.waitForLog(OFFERED);
  if ((await game.saved()) !== CANONICAL) throw new Error('a reload changed the save');

  // Saves that do not parse or replay are discarded, and the title screen offers no CONTINUE:
  // its first entry is CAMPAIGN again, which starts level 1 and replaces nothing but the slot.
  const broken = [
    ['truncated', CANONICAL.slice(0, CANONICAL.indexOf(TINY) + 20), /does not parse/],
    ['corrupt', CANONICAL.replace('R field 1', 'R fi�ld 1'), /does not parse/],
    ['refused', `${CANONICAL}R field 1\nR field 1\n`, /does not replay/],
  ];
  for (const [name, text, why] of broken) {
    await game.save(text);
    await game.reload();
    const line = await game.waitForLog(/^autosave: discarded the saved match: /);
    if (!why.test(line)) throw new Error(`${name}: discarded for the wrong reason: ${line}`);
    if ((await game.saved()) !== null) throw new Error(`${name}: the save is still there`);
  }
  await game.keys(...START_FIRST_LEVEL);
  await game.waitForSave(isNewCampaignMatch, 'the first campaign level, started after a discard');
  game.check();
  await context.close();
}

/**
 * Storage that throws, as a browser with site data blocked does on the getter and a full origin
 * does on `setItem`: the game must start, play and only log why nothing is saved.
 */
async function playsWithoutStorage(browser, url, how, script) {
  const context = await browser.newContext();
  await context.addInitScript(script);
  const game = await open(context, url);
  await game.load();
  await game.keys(...START_FIRST_LEVEL);
  await game.waitForLog(new RegExp(`^autosave: the match is not saved and will not resume after a restart: .*${how}`));
  // Still running: frames keep coming and nothing was thrown.
  await frames(game.page, 10);
  game.check();
  await context.close();
}

async function main() {
  const { url } = parseArgs(process.argv.slice(2), ['url'], 'autosave.mjs --url URL');
  const browser = await launch();
  try {
    await savesAndContinues(browser, url);
    console.log('autosave: saved, reloaded, continued; corrupt saves discarded');
    await playsWithoutStorage(browser, url, 'SecurityError', () => {
      Object.defineProperty(window, 'localStorage', {
        get() {
          throw new DOMException('The operation is insecure.', 'SecurityError');
        },
      });
    });
    console.log('autosave: plays with storage disabled');
    await playsWithoutStorage(browser, url, 'QuotaExceededError', () => {
      Storage.prototype.setItem = () => {
        throw new DOMException('The quota has been exceeded.', 'QuotaExceededError');
      };
    });
    console.log('autosave: plays with storage full');
  } finally {
    await browser.close();
  }
}

main().catch((e) => {
  console.error(e.message);
  process.exit(1);
});
