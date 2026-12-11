// The headless Chromium the browser checks share: the pinned Playwright and Chromium build, the
// software WebGPU flags, and helpers to wait on the page. `shoot.mjs` (screenshot regression) and
// `autosave.mjs` (the web autosave) both launch through here; docs/testing.md explains the pins.
import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);

export const CHROMIUM_ARGS = [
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

/** The log line cl-render writes once the surface is configured: the GPU is up from here on. */
export const SURFACE_READY = /^surface \d+x\d+ /;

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

/** Launches the pinned Chromium with the software WebGPU flags. */
export async function launch() {
  const { chromium } = loadPlaywright();
  const browser = await chromium.launch({ args: CHROMIUM_ARGS });
  // The Playwright pin names a browser revision, but a machine can still hold another build
  // under that revision's name; only the exact Chromium version the baselines came from counts.
  const wanted = require('./package.json').config.chromium;
  if (browser.version() !== wanted) {
    await browser.close();
    throw new Error(
      `Chromium ${browser.version()} found where ${wanted} is pinned (xtask/screenshot/package.json); ` +
        'install it with: npx --prefix xtask/screenshot playwright install chromium-headless-shell',
    );
  }
  return browser;
}

/** Parses `--key value` pairs; every key in `wanted` must be given. */
export function parseArgs(argv, wanted, usage) {
  const args = Object.fromEntries(wanted.map((k) => [k, null]));
  for (let i = 0; i < argv.length; i += 2) {
    const key = argv[i].replace(/^--/, '');
    if (!(key in args) || argv[i + 1] === undefined) {
      throw new Error(`usage: ${usage} (unexpected ${argv[i]})`);
    }
    args[key] = argv[i + 1];
  }
  if (wanted.some((k) => !args[k])) throw new Error(`usage: ${usage}`);
  return args;
}

/** Waits for `n` animation frames in the page. */
export function frames(page, n) {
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
