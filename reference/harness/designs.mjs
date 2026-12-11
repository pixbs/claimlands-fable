// Extracts the approved supplemental capital (reference/designs) into fixtures/designs/.
// Run with: cargo xtask fixtures   (or: node reference/harness/designs.mjs [--out dir])
//
// `capital-layout.js` is pure and loads as a CommonJS module. `capital.js` is the browser viewer:
// it runs here in node:vm against a minimal DOM and a three.js recorder, so the castle parts it
// adds to its `fort` group (every box, every flat shape) are read back exactly as it built them.
// Ground paint, cliffs, camera and lights are viewer scenery and are not recorded.
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, '..', '..');
const designs = path.join(repo, 'reference', 'designs');
const argv = process.argv.slice(2);
const outIdx = argv.indexOf('--out');
const OUT = outIdx >= 0 ? path.resolve(argv[outIdx + 1]) : path.join(repo, 'fixtures');

const require = createRequire(import.meta.url);
const layout = require(path.join(designs, 'capital-layout.js'));

// Seeds: the verifier's decimal strings, plus strings that exercise the UTF-16 hash (non-ASCII,
// a surrogate pair, the empty string) and the game's `<world seed>:<tile id>` form.
const PLAN_SEEDS = [
  ...Array.from({ length: 64 }, (_, i) => String(i)),
  '', 'é', 'castle', '\u{1F3F0}', '63352:0', '63352:117', '4294967295:9999',
];
const PART_SEEDS = [...Array.from({ length: 8 }, (_, i) => String(i)), 'é', '63352:117'];
const SELECTIONS = ['A', 'B', 'C', 'mixed'];
const BANNER = '#4c92b2';

// ------------------------------------------------------------------ three.js recorder and DOM
class Object3D {
  constructor() { this.children = []; this.position = { x: 0, y: 0, z: 0, set(x, y, z) { this.x = x; this.y = y; this.z = z; } }; this.rotation = { y: 0 }; }
  add(c) { this.children.push(c); return this; }
  remove(c) { this.children = this.children.filter((x) => x !== c); return this; }
  traverse(f) { f(this); for (const c of this.children) c.traverse(f); }
}
class Mesh extends Object3D { constructor(geometry, material) { super(); this.geometry = geometry; this.material = material; } }
class BoxGeometry { constructor(w, h, d) { this.box = [w, h, d]; } dispose() {} }
class BufferGeometry { setAttribute(name, a) { this[name] = a; } computeVertexNormals() {} dispose() {} }
class Shape {
  constructor() { this.points = []; }
  moveTo(x, y) { this.points.push([x, y]); }
  lineTo(x, y) { this.points.push([x, y]); }
  closePath() {}
}
class ShapeGeometry { constructor(shape) { this.shape = shape.points; } dispose() {} }
class Material { constructor(p) { this.color = p.color; this.map = p.map; } dispose() {} }
const noop = () => {};
const THREE = {
  WebGLRenderer: class { constructor() { this.domElement = {}; } setPixelRatio() {} setClearColor() {} setSize() {} render() {} },
  Scene: Object3D, Group: Object3D, Mesh, BoxGeometry, BufferGeometry, Shape, ShapeGeometry,
  OrthographicCamera: class extends Object3D { updateProjectionMatrix() {} lookAt() {} },
  AmbientLight: Object3D, DirectionalLight: Object3D, MeshLambertMaterial: Material,
  Float32BufferAttribute: class { constructor(a) { this.array = Array.from(a); } },
  CanvasTexture: class { dispose() {} },
  LinearEncoding: 'LinearEncoding', NearestFilter: 'NearestFilter', DoubleSide: 'DoubleSide',
};
function element(id) {
  return {
    id, value: '', hidden: false, disabled: false, textContent: '', clientWidth: 0, clientHeight: 0,
    width: 0, height: 0, dataset: {}, isConnected: false,
    setAttribute: noop, addEventListener: noop, setPointerCapture: noop,
    getContext: () => ({ fillRect: noop, clearRect: noop, drawImage: noop }),
  };
}
const ids = new Map();
const root = element('capital-composer');
root.querySelector = (sel) => {
  if (!ids.has(sel)) ids.set(sel, element(sel));
  return ids.get(sel);
};
const sandbox = {
  THREE, CapitalLayout: layout, Math, JSON, String, Error, Set, Map, Array, Object, Number,
  document: { getElementById: () => root, createElement: () => element('canvas'), addEventListener: noop, hidden: false },
  matchMedia: () => ({ matches: false, addEventListener: noop }),
  IntersectionObserver: class { observe() {} },
  ResizeObserver: class { observe() {} },
  requestAnimationFrame: () => 0, performance: { now: () => 0 },
};
vm.createContext(sandbox);
const el = (name) => root.querySelector('#cc-' + name);
el('seed').value = '0';
el('family').value = 'mixed';
el('banner').value = BANNER;
vm.runInContext(fs.readFileSync(path.join(designs, 'capital.js'), 'utf8'), sandbox, { filename: 'capital.js' });

/** Every mesh the viewer put in the castle group, in the order it added them. */
function parts() {
  return sandbox.__fort.children.map((m) => {
    const at = [m.position.x, m.position.y, m.position.z];
    if (m.geometry.box) return { box: m.geometry.box, at, color: m.material.color };
    if (m.geometry.shape) return { shape: m.geometry.shape, at, color: m.material.color };
    throw new Error('unrecorded castle geometry');
  });
}
// The viewer keeps its castle group in a closure. Each rebuild adds the fresh, empty castle group
// to a fresh, empty parent group before anything else; that call is where it is caught.
const realAdd = Object3D.prototype.add;
Object3D.prototype.add = function (c) {
  if (c instanceof Object3D && !(c instanceof Mesh) && this.children.length === 0 && c.children.length === 0) sandbox.__fort = c;
  return realAdd.call(this, c);
};

function build(seed, selection) {
  el('seed').value = seed;
  el('family').value = selection;
  el('family').onchange();
  if (el('error').hidden !== true) throw new Error(`viewer refused ${selection}/${seed}: ${el('error').textContent}`);
  return { plan: root.currentPlan, angle: sandbox.__fort.rotation.y, parts: parts() };
}

const plans = [];
for (const selection of SELECTIONS) {
  for (const seed of PLAN_SEEDS) plans.push({ selection, plan: layout.generate(seed, selection) });
}
const castles = [];
for (const selection of SELECTIONS) {
  for (const seed of PART_SEEDS) {
    const b = build(seed, selection);
    if (JSON.stringify(b.plan) !== JSON.stringify(layout.generate(seed, selection))) throw new Error('viewer and layout disagree');
    castles.push({ seed, selection, family: b.plan.family, angle: b.angle, parts: b.parts });
  }
}
const families = {};
for (const selection of SELECTIONS) {
  families[selection] = Array.from({ length: 1000 }, (_, i) => {
    const p = layout.generate(String(i), selection);
    return `${p.family}${p.attempt}`;
  }).join(' ');
}

const file = path.join(OUT, 'designs', 'capital.json');
fs.mkdirSync(path.dirname(file), { recursive: true });
fs.writeFileSync(file, JSON.stringify({
  generatedBy: 'reference/harness/designs.mjs',
  sources: ['reference/designs/capital-layout.js', 'reference/designs/capital.js'],
  banner: BANNER,
  plans,
  castles,
  families,
}) + '\n');
console.log(`capital fixtures written to ${file}`);
