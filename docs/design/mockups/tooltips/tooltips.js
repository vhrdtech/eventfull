// The tooltip card and the scenes it is drawn on. Mockup only: nothing here is the app's code. Heads come from ../track-heads/heads.js.
const light = new URLSearchParams(location.search).has('light');
document.documentElement.className = light ? 'light' : 'dark';
const HEAT = light ? ['#fff7f3', '#fcc5c0', '#f768a1', '#ae017e', '#49006a'] : ['#000004', '#3b0f70', '#8c2981', '#de4968', '#fe9f6d'];
const key = k => `<span class="k">${k}</span>`;

// ---- the card. m: the mark (a colour, {led}, {icon}); t: what it is; v: its key value; tm: [start, duration]; dl: [[delta, to what]]
// rows: [name, value, unit, {c: swatch, bar: 0..1, l: text}] or 'a heading'; f: what the key shows; pin: the card is pinned
const MARK = m => !m ? '' : typeof m === 'string' ? `<b class="sq" style="background:var(--${m})"></b>` : m.led ? led(m.led) : icon(m.icon, `var(--${m.c ?? 'ink3'})`);
function padded(rows) { // a card's numbers line up on the decimal mark
  const num = r => Array.isArray(r) && !r[3]?.l, dec = s => (String(s).split('.')[1] ?? '').length;
  const most = Math.max(0, ...rows.filter(num).map(r => dec(r[1])));
  return rows.map(r => !num(r) ? r : [r[0], String(r[1]) + ' '.repeat(most - dec(r[1]) + (most && !dec(r[1]) ? 1 : 0)), r[2], r[3]]);
}
function grid(rows) {
  const cells = padded(rows).map(r => {
    if (typeof r === 'string') return `<span class="h">${r}</span>`;
    const [n, x, u = '', o = {}] = r, bar = o.bar != null ? `<b class="bar" style="width:${Math.round(o.bar * 60)}px;background:var(--${o.c ?? 'ink3'})"></b>` : '';
    const name = `<span class="n">${o.c ? `<b class="sq" style="background:var(--${o.c})"></b>` : ''}${esc(n)}</span>`;
    return o.l ? `${name}<span class="x l" style="grid-column:2/-1${o.tone ? `;color:var(--${o.tone})` : ''}">${esc(x)}</span>` : `${name}<span class="x">${esc(x)}</span><span class="u">${esc(u)}${bar}</span>`;
  });
  return `<div class="g" style="grid-template-columns:auto auto 1fr">${cells.join('')}</div>`;
}
function card(c, st = '') {
  const title = `<div class="t">${MARK(c.m)}<span class="${c.mono ? 'mono' : ''}">${esc(c.t)}</span>${c.pin ? `<span class="pinbar"><span>Copy</span><span>Go to</span><span>✕</span></span>` : c.v ? `<span class="v" ${c.vc ? `style="color:var(--${c.vc})"` : ''}>${esc(c.v)}</span>` : ''}</div>`;
  const tm = c.tm ? `<div class="tm"><span>${c.tm[0]}</span>${c.tm[1] ? `<span>${c.tm[1]}</span>` : ''}</div>` : '';
  const dl = c.dl ? `<div class="dl">${c.dl.map(([d, to]) => `${d} <i>${to}</i>`).join('&nbsp;&nbsp; ')}</div>` : '';
  return `<div class="card ${c.pin ? 'pinned' : ''}" ${st}>${title}${tm}${dl}${c.why ? `<div class="why">${c.why}</div>` : ''}${c.txt ? `<div class="txt">${c.txt}</div>` : ''}${c.rows ? grid(c.rows) : ''}${c.html ?? ''}${c.f ? `<div class="f">${key(c.k ?? 'P')}<span>${c.f}</span></div>` : ''}</div>`;
}
const flat = c => card(c, 'style="position:static"');

// ---- body parts, SVG
const T = (x, y, s, c = 'ink', o = '') => `<text x="${x}" y="${y}" fill="var(--${c})" ${o}>${esc(s)}</text>`;
const box = (x, y, w, h, c, t = '', o = {}) => `<rect x="${x + .5}" y="${y + .5}" width="${w - 1}" height="${h - 1}" rx="2" fill="var(--${c})" fill-opacity="${o.hot ? .55 : .28}" stroke="${o.hot ? 'var(--ink)' : `var(--${c})`}" ${o.dash ? 'stroke-dasharray="3 2"' : ''}/>${t ? T(x + 5, y + h / 2 + 3.5, t) : ''}`;
const dia = (x, y, c, r = 5) => `<path d="M${x} ${y - r}l${r} ${r}l${-r} ${r}l${-r} ${-r}z" fill="var(--${c})"/>`;
const wave = (w, y, amp, c, f, ph = 0, sw = 1.3, from = 0) => { let d = ''; for (let x = from; x <= w; x += 2) d += `${x > from ? 'L' : 'M'}${x} ${wy(x, y, amp, f, ph).toFixed(1)}`; return `<path d="${d}" fill="none" stroke="var(--${c})" stroke-width="${sw}"/>`; };
const wy = (x, y, amp, f, ph = 0) => y + amp * Math.sin(x / f + ph) * (.65 + .35 * Math.sin(x / 90 + ph));
const env = (w, h, c, seed = 5, k = 1) => { const r = rnd(seed); let g = ''; for (let x = 0; x < w; x += 2) { const a = (h / 2 - 4) * k * (.25 + .6 * Math.abs(Math.sin(x / 47)) * (.5 + r() / 2)); g += `<rect x="${x}" y="${(h / 2 - a).toFixed(1)}" width="2" height="${(2 * a).toFixed(1)}" fill="var(--${c})" opacity=".7"/>`; } return g; };
const dig = (w, y, h, c, edges, hi = false) => { let d = `M0 ${hi ? y : y + h}`, u = hi, fill = '', x0 = 0; for (const e of [...edges, w]) { if (u) fill += `<rect x="${x0}" y="${y}" width="${e - x0}" height="${h}" fill="var(--${c})" opacity=".22"/>`; d += `H${e}`; if (e < w) { u = !u; d += `V${u ? y : y + h}`; x0 = e; } } return `${fill}<path d="${d}" fill="none" stroke="var(--${c})" stroke-width="1.3"/>`; };
const cells = (w, h, f, sx = 6, sy = 5) => { let g = ''; for (let x = 0; x < w; x += sx) for (let y = 0; y < h; y += sy) { const v = Math.max(0, Math.min(.999, f(x, y / h))), i = Math.min(3, Math.floor(v * 4)); g += `<rect x="${x}" y="${y}" width="${sx + .3}" height="${sy + .3}" fill="color-mix(in srgb,${HEAT[i + 1]} ${Math.round((v * 4 - i) * 100)}%,${HEAT[i]})"/>`; } return g; };
const hatch = (x, w, h, c = 'ink4', lean = 1) => { let g = ''; for (let i = -h; i < w; i += 7) g += `<path d="M${x + i} ${lean > 0 ? h : 0}l${h} ${lean > 0 ? -h : h}" stroke="var(--${c})" stroke-width="1" opacity=".6"/>`; return `<svg x="${x}" y="0" width="${w}" height="${h}" viewBox="${x} 0 ${w} ${h}">${g}</svg>`; };
const dot = (x, y, c) => `<circle cx="${x}" cy="${y}" r="3.5" fill="var(--${c})" stroke="var(--bg)" stroke-width="1.5"/>`;
const ARROW = '<svg class="ptr" viewBox="0 0 12 18"><path d="M1 1v13.5l3.3-3 2.2 5 2.2-1-2.200-4.900h4.400z" fill="#fff" stroke="#000"/></svg>';
const pointer = (x, y) => ARROW.replace('class="ptr"', `class="ptr" style="left:${x}px;top:${y}px"`);

// ---- a scene: heads, bodies, the pointer's column and the cards, placed by the design's own rule (place)
// lanes: [{l: a head's spec, h, d: (w, h) => svg}]; px: the pointer's x in the bodies; on: its lane; py: its y in that lane
function scene({ w = 400, hw = 160, lanes, px, on = 0, py, c, cards = [], room = 0, ruler, line = true, extra = '', side, noptr, h: fixed }) {
  const top0 = ruler ? 24 : 0; let y = top0, s = ruler ? div('', at(0, 0, hw + w, 24) + 'position:absolute;background:var(--surface);border-bottom:1px solid var(--line)', `<svg width="${hw + w}" height="24">${ruler(w, hw)}</svg>`) : '';
  const tops = lanes.map(n => { const t = y, h = n.h ?? n.l.h; s += div('lane', at(0, t) + 'position:absolute', head(n.v ?? 'a', { ...n.l, h }, { w: hw, h, hover: n.hover }) + div('body', `width:${w}px;height:${h}px;${n.bg ? `background:${n.bg}` : ''}`, `<svg width="${w}" height="${h}">${n.d ? n.d(w, h) : ''}</svg>`)); y += h; return [t, y]; });
  const H = fixed ?? y + room, X = hw + (px ?? 0);
  if (px != null && line) s += div('hoverline', `left:${X}px;top:${ruler ? 14 : 0}px`);
  s += extra;
  if (px != null && !noptr) s += pointer(X, tops[on][0] + (py ?? (tops[on][1] - tops[on][0]) / 2));
  for (const k of c ? [{ c, x: X, a: tops[on][0], b: tops[on][1], side }, ...cards] : cards) s += card(k.c, `data-x="${k.x}" data-a="${k.a}" data-b="${k.b}" data-side="${k.side ?? ''}" ${k.at ? `data-at="${k.at}"` : ''}`);
  return `<div class="scene" ${fixed ? 'data-fixed' : ''} style="width:${hw + w}px;height:${H}px">${s}</div>`;
}
// the rule: right of the pointer's column by 12 px and under the lane by 4; no room right: left of it; no room under: over it
function place() {
  document.querySelectorAll('.scene > .card').forEach(e => {
    const p = e.parentElement, d = e.dataset, w = e.offsetWidth, h = e.offsetHeight; let l, t;
    if (!('fixed' in p.dataset)) p.style.height = Math.max(p.offsetHeight, (d.at ? +d.at.split(',')[1] : +d.b + 4) + h + 12) + 'px'; // a picture is as tall as its card needs
    if (d.at) [l, t] = d.at.split(',').map(Number);
    else {
      l = +d.x + 12; if (d.side === 'left' || l + w > p.clientWidth - 3) l = +d.x - 12 - w;
      if (l < 3) l = Math.max(3, p.clientWidth - 3 - w); // neither side has room: against the edge
      t = +d.b + 4; if (d.side === 'up' || t + h > p.clientHeight - 3) t = +d.a - 4 - h;
    }
    e.style.left = l + 'px'; e.style.top = t + 'px'; e.style.visibility = 'visible';
    if (l < 0 || t < 0 || l + w > p.clientWidth || t + h > p.clientHeight) { e.style.outline = '3px solid red'; console.error('CARD OUT', d, w, h, l, t, document.title); }
  });
}
const RUL = (step, first, unit = '', hide = []) => (w, hw) => { let g = T(8, 16, unit, 'ink3'); for (let i = 0, x = 20; x < w; x += step, i++) g += `<path d="M${hw + x} 17v7" stroke="var(--ink4)"/>` + ([hide].flat(hide[0]?.length ? 1 : 0).some(([a, b]) => x + 56 > a && x < b) ? '' : T(hw + x + 4, 15, first(i), 'ink3')); return g; };
const kase = (t, s) => `<div class="case"><div class="cap">${t}</div>${s}</div>`;
