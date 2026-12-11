#!/usr/bin/env node
// Renders the web build in headless Chromium on software WebGPU and writes one PNG per view.
// `cargo xtask screenshot` serves dist/ and runs this; it is not meant to be called by hand.
//   node xtask/screenshot/shoot.mjs --url http://127.0.0.1:PORT/ --out DIR
// What makes the render repeatable (docs/testing.md, "Visual regression"):
// - the same Chromium build everywhere, pinned in package.json next to this file;
// - SwiftShader for WebGPU, the Vulkan compositor and ANGLE, so no GPU or driver takes part;
// - a fixed viewport, device pixel ratio and `prefers-reduced-motion`;
// - `performance.now()` frozen, which is the only clock the game reads (cl-app `time::now_ms`),
//   so the surf, the star flicker and anything else on a clock stand still;
// - the default world and camera behind the main menu, and a fixed number of wheel notches for
//   the close view.
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);

/** Viewport in CSS pixels; with the default pixel scale of 3 the render target is 320 × 200. */
const VIEWPORT = { width: 960, height: 600 };
/** Where the frozen clock stands, in milliseconds since the page's time origin. */
const FROZEN_MS = 0;
/** Consecutive identical captures that count as a settled frame. */
const SETTLED_CAPTURES = 3;
/** Animation frames between two captures, so each one sees a newly presented frame. */
const FRAMES_BETWEEN_CAPTURES = 2;
/** Give up when the page has not settled after this long. */
const TIMEOUT_MS = 120_000;
/**
 * The views compared with `fixtures/baseline/<name>.png`. `notches` are mouse-wheel steps toward
 * the planet. The game takes only their sign, one 9 % step each (cl-app `camera::WHEEL_STEP`), and
 * clamps at the closest distance: ten notches take the start distance 3.3 there, and the surplus
 * keeps the view at the clamp even if the browser merges a few of the wheel events.
 */
const VIEWS = [
  { name: 'planet', notches: 0 },
  { name: 'close', notches: 20 },
];
/** Where the pointer stands for the wheel: an eighth of the way in, clear of the menu panel. */
const WHEEL_AT = { x: VIEWPORT.width / 8, y: VIEWPORT.height / 2 };
/** The log line cl-render writes once the surface is configured: the GPU is up from here on. */
const SURFACE_READY = /^surface \d+x\d+ /;
const CHROMIUM_ARGS = [
  // WebGPU is still behind this flag on Linux.
  '--enable-unsafe-webgpu',
  // Software everywhere, even on machines with a GPU: SwiftShader is the WebGPU adapter.
  '--use-webgpu-adapter=swiftshader',
  // The compositor must run on Vulkan (SwiftShader's, with no window-system surface in headless):
  // the GL compositor has no shared-image backing for a WebGPU swap chain, so the device is
  // destroyed on the first frame. ANGLE, for everything drawn with GL, stays on SwiftShader.
  '--enable-features=Vulkan',
  '--use-vulkan=swiftshader',
  '--disable-vulkan-surface',
  '--use-angle=swiftshader',
];

function parseArgs(argv) {
  const args = { url: null, out: null };
  for (let i = 0; i < argv.length; i += 2) {
    const key = argv[i].replace(/^--/, '');
    if (!(key in args) || argv[i + 1] === undefined) {
      throw new Error(`usage: shoot.mjs --url URL --out DIR (unexpected ${argv[i]})`);
    }
    args[key] = argv[i + 1];
  }
  if (!args.url || !args.out) throw new Error('usage: shoot.mjs --url URL --out DIR');
  return args;
}

/** Playwright at exactly the version package.json pins, since that version fixes the Chromium build. */
function loadPlaywright() {
  const pinned = require('./package.json').devDependencies.playwright;
  const install =
    '  npm ci --prefix xtask/screenshot\n' +
    '  npx --prefix xtask/screenshot playwright install chromium-headless-shell';
  let found;
  try {
    found = require('playwright/package.json').version;
  } catch {
    throw new Error(`playwright is not installed. Run once:\n${install}`);
  }
  if (found !== pinned) {
    throw new Error(`playwright ${found} found where ${pinned} is pinned. Run once:\n${install}`);
  }
  return require('playwright');
}

/** Waits for `frames` animation frames in the page. */
function frames(page, n) {
  return page.evaluate(
    (count) =>
      new Promise((resolve) => {
        let left = count;
        const tick = () => (--left <= 0 ? resolve() : requestAnimationFrame(tick));
        requestAnimationFrame(tick);
      }),
    n,
  );
}

/** Captures until `SETTLED_CAPTURES` in a row are byte-identical, and returns that capture. */
async function settledCapture(page, deadline) {
  let last = null;
  let same = 0;
  while (Date.now() < deadline) {
    await frames(page, FRAMES_BETWEEN_CAPTURES);
    const png = await page.screenshot({ animations: 'disabled', caret: 'hide' });
    same = last !== null && png.equals(last) ? same + 1 : 1;
    last = png;
    if (same >= SETTLED_CAPTURES) return png;
  }
  throw new Error(`the page did not settle within ${TIMEOUT_MS} ms`);
}

async function shoot(browser, url, view) {
  // The animation clocks hold still under `prefers-reduced-motion: reduce` (cl-app `clocks`), so
  // the media feature is pinned rather than left to the browser's default.
  const context = await browser.newContext({
    viewport: VIEWPORT,
    deviceScaleFactor: 1,
    reducedMotion: 'no-preference',
  });
  await context.addInitScript((frozen) => {
    // An own property on the `performance` object shadows `Performance.prototype.now`, which is
    // what the game's `performance.now()` calls resolve to.
    Object.defineProperty(performance, 'now', { value: () => frozen });
  }, FROZEN_MS);
  const page = await context.newPage();
  const problems = [];
  let surface = null;
  page.on('pageerror', (e) => problems.push(`page error: ${e.message}`));
  page.on('console', (m) => {
    const text = m.text();
    if (m.type() === 'error') problems.push(`console error: ${text}`);
    if (SURFACE_READY.test(text)) surface = text;
  });
  const deadline = Date.now() + TIMEOUT_MS;
  await page.goto(url, { waitUntil: 'load' });

  const adapter = await page.evaluate(async () => {
    const a = navigator.gpu && (await navigator.gpu.requestAdapter());
    return a ? `${a.info.vendor} ${a.info.architecture}` : null;
  });
  // wgpu takes WebGPU whenever the page offers an adapter, so this is what keeps WebGL out.
  if (adapter === null) throw new Error('no WebGPU adapter: the render would fall back to WebGL');

  while (surface === null && problems.length === 0) {
    if (Date.now() > deadline) throw new Error(`no "surface" log line within ${TIMEOUT_MS} ms`);
    await frames(page, 1);
  }
  if (problems.length > 0) throw new Error(problems.join('\n'));

  if (view.notches > 0) {
    // Left of the main menu's panel, which is centred and would take the wheel over itself; the
    // game reads only the wheel's sign, not where the pointer is.
    await page.mouse.move(WHEEL_AT.x, WHEEL_AT.y);
    for (let i = 0; i < view.notches; i++) {
      // Negative DOM deltaY scrolls toward the user, which the game reads as zooming in.
      await page.mouse.wheel(0, -100);
      await frames(page, FRAMES_BETWEEN_CAPTURES);
    }
  }
  const png = await settledCapture(page, deadline);
  if (problems.length > 0) throw new Error(problems.join('\n'));
  await context.close();
  return { png, adapter, surface };
}

async function main() {
  const { url, out } = parseArgs(process.argv.slice(2));
  const { chromium } = loadPlaywright();
  fs.mkdirSync(out, { recursive: true });
  const browser = await chromium.launch({ args: CHROMIUM_ARGS });
  try {
    // The Playwright pin names a browser revision, but a machine can still hold another build
    // under that revision's name; only the exact Chromium version the baselines came from counts.
    const wanted = require('./package.json').config.chromium;
    if (browser.version() !== wanted) {
      throw new Error(
        `Chromium ${browser.version()} found where ${wanted} is pinned (xtask/screenshot/package.json); ` +
          'install it with: npx --prefix xtask/screenshot playwright install chromium-headless-shell',
      );
    }
    for (const view of VIEWS) {
      const { png, adapter, surface } = await shoot(browser, url, view);
      const file = path.join(out, `${view.name}.png`);
      fs.writeFileSync(file, png);
      console.log(`${file} (Chromium ${browser.version()}, ${adapter}, ${surface})`);
    }
  } finally {
    await browser.close();
  }
}

main().catch((e) => {
  console.error(e.message);
  process.exit(1);
});
