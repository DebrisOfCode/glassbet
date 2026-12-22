'use strict';
// Playing field and liquid glass.
//
// Glass only convinces when there is something behind it to bend: that is why the field of the chosen sport lies at
// the bottom, with its lines, and every glass panel works out how they refract along its edge.

const EASE = 'cubic-bezier(.22, 1, .36, 1)';
const lessMotion = matchMedia('(prefers-reduced-motion: reduce)');

// ---------- Field ----------
// Real sizes (105×68 m for football, 28×15 m for basketball), seen from above and rotated: on a diagonal the lines are
// never mistaken for those of the interface. The colours come from style.css.
const at = (x, y, deg) => `transform="translate(${x} ${y}) rotate(${deg})"`;

function pitchSvg() {
  const m = 20;
  const L = 105 * m, W = 68 * m;
  let mow = '';
  for (let i = 0; i < 20; i += 2) mow += `<rect x="${-L / 2 + (i * L) / 20}" y="${-W}" width="${L / 20}" height="${W * 2}"/>`;
  // Penalty area, goal area, spot and arc (radius 9.15 m, cut by the area).
  const cut = Math.sqrt(9.15 ** 2 - 5.5 ** 2) * m;
  const end = (s) => {
    const x = (d) => s * (L / 2 - d * m);
    const box = (d, w) => `M${x(0)} ${(-w * m) / 2}H${x(d)}V${(w * m) / 2}H${x(0)}`;
    return `<path d="${box(16.5, 40.3)}${box(5.5, 18.3)}M${x(16.5)} ${-cut}A${9.15 * m} ${9.15 * m} 0 0 ${s < 0 ? 1 : 0} ${x(16.5)} ${cut}"/><circle class="dot" cx="${x(11)}" cy="0" r="4"/>`;
  };
  return `<svg class="pitch" viewBox="0 0 1360 860" preserveAspectRatio="xMidYMid slice"><rect class="base" width="1360" height="860"/>
    <g ${at(920, 560, -16)}><g class="mow">${mow}</g>
      <g class="chalk"><rect x="${-L / 2}" y="${-W / 2}" width="${L}" height="${W}"/><path d="M0 ${-W / 2}V${W / 2}"/><circle r="${9.15 * m}"/><circle class="dot" r="4"/>${end(-1)}${end(1)}</g>
    </g></svg>`;
}

function courtSvg() {
  const m = 62;
  const L = 28 * m, W = 15 * m;
  // Parquet: long strips with staggered joints.
  const planks = [[0, 0], [150, 24], [60, 48], [210, 72]].map(([x, y]) => `<rect x="${x}" y="${y}" width="150" height="24"/>`).join('');
  const joints = [[150, 0], [300, 0], [60, 24], [210, 24], [120, 48], [270, 48], [30, 72], [180, 72]].map(([x, y]) => `<path d="M${x} ${y}v24"/>`).join('');
  // Three-second area, free-throw circle, three-point arc (6.75 m, straight at 0.9 m from the sidelines).
  const side = 6.6 * m;
  const flat = Math.sqrt(6.75 ** 2 - 6.6 ** 2) * m;
  const end = (s) => {
    const x = (d) => s * (L / 2 - d * m);
    const sweep = s < 0 ? 1 : 0;
    return `<rect class="key" x="${Math.min(x(0), x(5.8))}" y="${-2.45 * m}" width="${5.8 * m}" height="${4.9 * m}"/>
      <circle cx="${x(5.8)}" r="${1.8 * m}"/><circle cx="${x(1.575)}" r="${0.23 * m}"/><path d="M${x(1.2)} ${-0.9 * m}V${0.9 * m}"/>
      <path d="M${x(0)} ${-side}H${x(1.575) - s * flat}A${6.75 * m} ${6.75 * m} 0 0 ${sweep} ${x(1.575) - s * flat} ${side}H${x(0)}"/>`;
  };
  return `<svg class="court" viewBox="0 0 1360 860" preserveAspectRatio="xMidYMid slice"><defs><pattern id="parquet" width="300" height="96" patternUnits="userSpaceOnUse">
      <rect class="base" width="300" height="96"/><g class="plank">${planks}</g><g class="joint">${joints}<path d="M0 .5h300M0 24.5h300M0 48.5h300M0 72.5h300"/></g></pattern></defs>
    <g ${at(960, 470, -16)}><rect x="-1700" y="-1400" width="3400" height="2800" fill="url(#parquet)"/>
      <g class="chalk"><rect x="${-L / 2}" y="${-W / 2}" width="${L}" height="${W}"/><path d="M0 ${-W / 2}V${W / 2}"/><circle r="${1.8 * m}"/>${end(-1)}${end(1)}</g>
    </g></svg>`;
}

// The second copy lies under the bar: contents that scroll fade into the field, not into a colour.
document.querySelectorAll('.field').forEach((el) => (el.innerHTML = pitchSvg() + courtSvg()));

// ---------- Lens ----------
// A slab with a bevelled edge: at the edge it is clear and bends what lies below, in the middle it is frosted, so the
// text on it stays readable. For every panel a map of its shape is drawn: red and green are the displacement (largest at
// the edge, none past the bevel), blue says how frosted it is. An SVG filter applies it to the background inside
// backdrop-filter. Only Chromium does it (WebView2 is Chromium): elsewhere, or with transparency effects off in Windows,
// the blurred glass of style.css stays.
const lensOk = /Chrome\//.test(navigator.userAgent) && !matchMedia('(prefers-reduced-transparency: reduce)').matches;
const lensDefs = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
lensDefs.setAttribute('class', 'lens-defs');
document.body.append(lensDefs);

function lensMap(w, h, r, bezel) {
  // Large panels use a map at half resolution: the curve is smooth and nobody notices.
  const k = w * h > 120000 ? 0.5 : 1;
  const W = Math.max(1, Math.round(w * k)), H = Math.max(1, Math.round(h * k));
  const cv = document.createElement('canvas');
  cv.width = W;
  cv.height = H;
  const cx = cv.getContext('2d');
  const img = cx.createImageData(W, H);
  const d = img.data;
  const R = r * k, B = bezel * k;
  for (let j = 0; j < H; j++) {
    for (let i = 0; i < W; i++) {
      const px = i + 0.5 - W / 2, py = j + 0.5 - H / 2;
      const qx = Math.abs(px) - (W / 2 - R), qy = Math.abs(py) - (H / 2 - R);
      const ox = Math.max(qx, 0), oy = Math.max(qy, 0);
      const len = Math.hypot(ox, oy);
      const depth = R - len - Math.min(Math.max(qx, qy), 0);
      let dx = 0, dy = 0, frost = 1;
      if (depth < B) {
        const v = Math.min(1, Math.max(0, (depth / B - 0.25) / 0.65));
        frost = v * v * (3 - 2 * v);
        // Profile of a lens with a circular section: steep at the edge, flat past the bevel.
        const u = 1 - Math.max(0, depth) / B;
        const f = 1 - Math.sqrt(1 - u * u);
        if (len > 0) { dx = (ox / len) * Math.sign(px) * f; dy = (oy / len) * Math.sign(py) * f; }
        else if (qx > qy) dx = Math.sign(px) * f;
        else dy = Math.sign(py) * f;
      }
      const o = (j * W + i) * 4;
      d[o] = 128 - 127 * dx;
      d[o + 1] = 128 - 127 * dy;
      d[o + 2] = 255 * frost;
      d[o + 3] = 255;
    }
  }
  cx.putImageData(img, 0, 0);
  return cv.toDataURL();
}

let lensId = 0;
const lensOf = new WeakMap();
function lens(el) {
  const w = el.offsetWidth, h = el.offsetHeight;
  if (!w || !h) return;
  const cs = getComputedStyle(el);
  const r = Math.min(parseFloat(cs.borderTopLeftRadius) || 0, w / 2, h / 2);
  const old = lensOf.get(el);
  if (old && old.w === w && old.h === h && old.r === r) return;
  const bezel = Math.min(parseFloat(cs.getPropertyValue('--lens-edge')) || 18, h / 2);
  const depth = parseFloat(cs.getPropertyValue('--lens-depth')) || 40;
  const blur = parseFloat(cs.getPropertyValue('--blur')) || 6;
  // A new id for every size: Chromium does not redraw backdrop-filter when only the contents of the filter change.
  const id = `lens-${++lensId}`;
  // Under the map lies its neutral value (still and frosted): if the panel grows before the map is redrawn, the part left
  // uncovered does not slide.
  lensDefs.insertAdjacentHTML('beforeend', `<filter id="${id}" x="0" y="0" width="100%" height="100%" color-interpolation-filters="sRGB">
    <feFlood flood-color="#8080ff" result="flat"/>
    <feImage href="${lensMap(w, h, r, bezel)}" x="0" y="0" width="${w}" height="${h}" preserveAspectRatio="none" result="bevel"/>
    <feMerge result="map"><feMergeNode in="flat"/><feMergeNode in="bevel"/></feMerge>
    <feDisplacementMap in="SourceGraphic" in2="map" scale="${depth}" xChannelSelector="R" yChannelSelector="G" result="bent"/>
    <feColorMatrix in="map" values="0 0 0 0 0  0 0 0 0 0  0 0 0 0 0  0 0 1 0 0" result="core"/>
    <feGaussianBlur in="SourceGraphic" stdDeviation="${blur}" result="soft"/>
    <feComposite in="soft" in2="core" operator="in" result="frosted"/>
    <feMerge><feMergeNode in="bent"/><feMergeNode in="frosted"/></feMerge></filter>`);
  const filter = lensDefs.lastElementChild;
  el.style.setProperty('--lens', `url(#${id})`);
  old?.filter.remove();
  lensOf.set(el, { w, h, r, filter });
}

const lensTimers = new WeakMap();
const lensRo = new ResizeObserver((entries) => entries.forEach(({ target }) => {
  clearTimeout(lensTimers.get(target));
  // The first time right away, then only once resizing is over.
  lensTimers.set(target, setTimeout(() => lens(target), lensOf.has(target) ? 90 : 0));
}));
/// Turns refraction on for a .lg panel (the map is redrawn when its size changes).
function glass(el) {
  if (lensOk && el && !el.dataset.lens) {
    el.dataset.lens = '1';
    lensRo.observe(el);
  }
}
/// For menus and pop-ups: redraws the map right away, before the panel shows at its new size.
function glassNow(el) {
  glass(el);
  if (lensOk) lens(el);
}

// ---------- Tabs ----------
// The chosen item is a lens that slides from one item to the other. Only transform is animated.
const thumbAt = new WeakMap();
function placeThumb(nav, animate = true) {
  const on = nav.querySelector('button.on');
  let th = nav.querySelector('.thumb');
  if (!on || !on.offsetWidth) {
    th?.remove();
    return;
  }
  if (!th || th.parentElement !== on.parentElement) {
    th?.remove();
    th = document.createElement('span');
    th.className = 'thumb';
    on.parentElement.prepend(th);
  }
  const x = on.offsetLeft, w = on.offsetWidth;
  const from = thumbAt.get(nav);
  th.style.left = x + 'px';
  th.style.width = w + 'px';
  if (animate && from && from.x !== x && !lessMotion.matches) {
    th.animate([{ transform: `translateX(${from.x - x}px) scaleX(${from.w / w})` }, { transform: 'none' }], { duration: 320, easing: EASE });
  }
  thumbAt.set(nav, { x, w });
}
const thumbRo = new ResizeObserver((entries) => entries.forEach((e) => placeThumb(e.target, false)));
/// Wires up a row of tabs: keeps the lens on the chosen item even when widths or texts change.
function tabs(nav) {
  if (!nav.dataset.tabs) {
    nav.dataset.tabs = '1';
    thumbRo.observe(nav);
  }
  placeThumb(nav);
}
