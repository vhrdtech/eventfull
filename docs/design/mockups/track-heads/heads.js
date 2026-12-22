// Draws track heads in three designs from one list of lanes. Mockup only: nothing here is the app's code.
const esc = s => String(s).replace(/&/g, '&amp;').replace(/</g, '&lt;');
const div = (cls, st, inner = '') => `<div class="${cls}" style="${st}">${inner}</div>`;
const at = (x, y, w, h) => `left:${x}px;top:${y}px;` + (w != null ? `width:${Math.max(0, w)}px;` : '') + (h != null ? `height:${h}px;` : '');

// ---- icons: one 14 px box, one 1.3 px stroke, for every kind
const P = {
  events: '<path d="M7 2.5 11.5 7 7 11.5 2.5 7Z" fill="currentColor"/>',
  series: '<path d="M1.5 7c1.4-6 3.6-6 5.5 0s4.1 6 5.5 0"/>',
  bits: '<path d="M1.5 10.5h3v-7h4v7h4"/>',
  states: '<rect x="1.5" y="4.5" width="4" height="5" fill="currentColor"/><rect x="5.5" y="4.5" width="7" height="5"/>',
  heat: '<path d="M2 2.5h3v3H2zM8.5 5.5h3v3h-3zM5 8.5h3.5v3H5z" fill="currentColor" stroke="none"/><rect x="1.5" y="2" width="11" height="10"/>',
  packets: '<path d="M2.5 11.5v-9M6 11.5v-4M9 11.5V5M12 11.5V8.5" stroke-width="1.8"/>',
  pictures: '<rect x="1.5" y="3" width="11" height="8"/><path d="M2 10l3-3.5L7.5 9 9 7.5l3.5 3"/>',
  icons: '<circle cx="7" cy="7" r="5"/><path d="M7 7l3-3"/>',
  clips: '<rect x="1.5" y="4" width="11" height="6"/><path d="M6 4v6M9 4v6"/>',
  layers: '<path d="M7 2 12.5 5 7 8 1.5 5ZM1.5 8.5l5.5 3 5.5-3"/>',
  comments: '<path d="M2 3h10v6.5H7L4.5 12V9.5H2Z"/>',
  view: '<rect x="2" y="2.5" width="10" height="9"/><path d="M7 2.5v9"/>',
  clock: '<circle cx="7" cy="7" r="5"/><path d="M7 4v3l2 1.5"/>',
  gear: '<circle cx="7" cy="7" r="2"/><circle cx="7" cy="7" r="4.3" stroke-dasharray="1.9 1.48" stroke-width="2"/>',
  info: '<circle cx="7" cy="7" r="5"/><path d="M7 6.3v3.4M7 4.1v.9"/>',
  fold: '<path d="M4 5.5 7 8.5l3-3"/>', open: '<path d="M5.5 4 8.5 7l-3 3"/>',
  fit: '<path d="M2.5 1.8h9M2.5 12.2h9M7 4v6M5.2 5.6 7 3.8l1.8 1.8M5.2 8.4 7 10.2l1.8-1.8"/>',
  lock: '<rect x="3" y="6.5" width="8" height="5"/><path d="M4.8 6.5V4.7a2.2 2.2 0 0 1 4.4 0v1.8"/>',
  sync: '<path d="M5.5 8.5l3-3M4.5 6.5 3 8a2 2 0 0 0 3 3l1.500-1.500M9.500 7.500 11 6a2 2 0 0 0-3-3L6.500 4.500"/>',
};
const icon = (k, c = 'currentColor', s = 14) => `<svg width="${s}" height="${s}" viewBox="0 0 14 14" fill="none" stroke="currentColor" stroke-width="1.3" style="color:${c};display:block;flex:none">${P[k]}</svg>`;

// ---- the state mark: today's shapes, readable without colour, always in one place
function mark(st, s = 12) {
  if (!st) return '';
  const c = { live: '--accent', computing: '--accent', failed: '--error', stale: '--warn', unsaved: '--warn', done: '--ink3', nodata: '--ink4' }[st.k];
  const a = 2 * Math.PI * (st.p ?? .25), r = 4.6, big = a > Math.PI ? 1 : 0;
  const g = {
    live: '<circle cx="6" cy="6" r="4.2" fill="currentColor" stroke="none"/>',
    computing: `<circle cx="6" cy="6" r="4.600" stroke="var(--ink4)"/><path d="M6 6V1.400A${r} ${r} 0 ${big} 1 ${6 + r * Math.sin(a)} ${6 - r * Math.cos(a)}Z" fill="currentColor" stroke="none"/>`,
    failed: '<circle cx="6" cy="6" r="5" fill="currentColor" stroke="none"/><path d="M4 4l4 4M8 4l-4 4" stroke="var(--on)"/>',
    stale: '<circle cx="6" cy="6" r="4.200"/><path d="M6 3.600V6.300M6 8v.6"/>',
    unsaved: '<circle cx="6" cy="6" r="4.200" stroke-dasharray="2.2 2.2"/>',
    done: '<path d="M2.500 6.300 5 8.800 9.800 3.500"/>',
    nodata: '<path d="M3 6h6"/>',
  }[st.k];
  return `<svg width="${s}" height="${s}" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.5" style="color:var(${c});display:block;flex:none">${g}</svg>`;
}
const stateWord = st => !st ? '' : st.k === 'computing' ? `computing ${Math.round((st.p ?? 0) * 100)} %` : st.k === 'nodata' ? 'no data yet' : st.k;
const stateInk = st => ({ live: '--accent', computing: '--accent', failed: '--error', stale: '--warn', unsaved: '--warn' }[st?.k] ?? '--ink3');

// ---- design A's light: vhrd_egui's StatusLight (ve_dash/src/status.rs), its dot, two glow rings and status colours
const LED = { live: 'good', computing: 'info', failed: 'crit', stale: 'warn', unsaved: 'warn', nodata: 'off', missing: 'crit' };
// a missing source has a badge on an open head; where the badge has no room, the light says it
const withMissing = l => !l.state && l.src?.tone === 'error' ? { ...l, state: { k: 'missing' } } : l;
function led(st, d = 8) {
  const k = LED[st?.k]; if (!k) return '';
  const g = d * .9, s = d + g, c = s / 2, ring = (e, o) => k === 'off' ? '' : `<circle cx="${c}" cy="${c}" r="${d / 2 + g * e}" opacity="${o}"/>`;
  let dot = `<circle cx="${c}" cy="${c}" r="${d / 2}"/>`;
  if (st.k === 'computing') { // today's pie, filling clockwise from the top, with the light's glow
    const a = 2 * Math.PI * (st.p ?? .25), q = d * .56, i = q - .6;
    dot = `<circle cx="${c}" cy="${c}" r="${q}" fill="var(--surface)" stroke="var(--led-${k})" stroke-width="1.2"/><path d="M${c} ${c}V${c - i}A${i} ${i} 0 ${a > Math.PI ? 1 : 0} 1 ${c + i * Math.sin(a)} ${c - i * Math.cos(a)}Z"/>`;
  }
  return `<svg width="${s}" height="${s}" fill="var(--led-${k})" style="display:block"><title>${stateWord(st)}</title>${ring(.5, .12)}${ring(.25, .25)}${dot}</svg>`;
}
const ledAt = (st, cx, cy, d = 8) => div('', at(cx - d * .95, cy - d * .95), led(st, d));
const ledInk = st => `var(--led-${LED[st.k]})`;
// what a one-line head says in place of its value while the state needs a look
const shortWord = st => !st || ['live', 'done'].includes(st.k) ? '' : st.k === 'computing' ? Math.round(st.p * 100) + ' %' : st.k === 'nodata' ? 'no data' : st.k;

// ---- the channel switch: `ch` = {n, mode: 'one'|'all'|'each', pick, names, colours}
const chName = (ch, k) => ch.names?.[k] ?? String(k + 1);
function channel(v, ch, tight) {
  if (!ch) return '';
  const now = ch.mode === 'one' ? chName(ch, ch.pick) : ch.mode === 'all' ? `all ${ch.n}` : `${ch.n} rows`;
  const sw = k => ch.colours ? `<b class="sw" style="background:var(--${ch.colours[k]})"></b>` : '';
  if (v === 'c') return `<span class="word"><i>ch </i>${esc(now)}${ch.mode === 'one' && !ch.names ? `<i> of ${ch.n}</i>` : ''}</span>`;
  if (tight) return `<span class="chip"><span>${esc(now)} ▾</span></span>`;
  // few channels: a cell each, any of them lit; many: a stepper whose middle opens the list
  if (ch.n <= (v === 'b' ? 8 : 4)) {
    const cells = [...Array(ch.n)].map((_, k) => `<span class="${ch.mode !== 'one' || k === ch.pick ? (v === 'b' ? 'on' : '') : 'off'}" ${v === 'b' ? 'style="padding:0 4px"' : ''}>${v === 'b' ? '' : sw(k)}${esc(chName(ch, k))}</span>`);
    return `<span class="chip">${cells.join('')}</span>`;
  }
  return `<span class="chip"><span style="padding:0 3px">‹</span><span>${sw(ch.pick)}${ch.mode === 'one' ? `${esc(chName(ch, ch.pick))}<i style="font-style:normal;color:var(--ink3)">/${ch.n}</i>` : now}</span><span style="padding:0 3px">›</span></span>`;
}

// ---- the range control: `r` = {mode: 'fixed'|'fit'|'round', sym, log}, or {levels} for a heat map
function range(v, r, tight) {
  if (!r) return '';
  if (r.levels) {
    if (v === 'c') return `<span class="word"><i>levels </i>${r.levels}</span>`;
    return `<span class="chip"><span>${v === 'b' ? '' : icon('fit', 'var(--ink3)', 10)}${tight ? '' : r.levels}</span></span>`;
  }
  const extra = (r.sym ? '±' : '') + (r.log ? (r.sym ? ' ' : '') + 'log' : '');
  if (v === 'c') return `<span class="word">${r.sym ? '±' : ''}${r.mode}${r.log ? ' log' : ''}</span>`;
  if (v === 'b') return `<span class="chip">${['fixed', 'fit', 'round'].map(m => `<span class="${m === r.mode ? 'on' : 'off'}" style="padding:0 4px">${{ fixed: icon('lock', 'currentColor', 10), fit: 'fit', round: 'rnd' }[m]}</span>`).join('')}<span class="${r.sym ? 'on' : 'off'}" style="padding:0 4px">±</span></span>`;
  return `<span class="chip"><span>${icon(r.mode === 'fixed' ? 'lock' : 'fit', 'var(--ink3)', 10)}${tight ? '' : r.mode}</span>${extra ? `<span>${extra}</span>` : ''}</span>`;
}

const layersChips = (v, l) => (l.layers ?? []).map(c => v === 'c'
  ? `<span class="word" style="${c.off ? 'color:var(--ink4)' : ''}"><b class="sw" style="background:var(--${c.off ? 'ink4' : c.colour})"></b> ${c.name}</span>`
  : `<span class="chip" style="${c.active ? 'border-color:var(--ink3)' : ''}"><span style="${c.off ? 'color:var(--ink4)' : ''}"><b class="sw" style="background:var(--${c.off ? 'ink4' : c.colour})"></b>${c.name}</span></span>`);
const source = (v, s) => !s ? '' : v === 'c'
  ? `<span class="word" style="color:var(--${s.tone === 'error' ? 'error' : s.tone === 'warn' ? 'warn' : 'ink'})">${s.text}</span>`
  : `<span class="chip ${s.tone ? 'tone-' + s.tone : ''}"><span>${icon('layers', 'currentColor', 10)}${s.text}</span></span>`;
const lock = (v, l) => !l.sync ? '' : v === 'c' ? '<span class="word">sync locked</span>' : `<span class="chip"><span>${icon('sync', 'currentColor', 10)}sync</span></span>`;

// ---- the gutter: what the lane's height means, right-aligned at the lane's edge
const GUTTER = 46;
function gutter(l, w, h, top = 0) {
  if (l.rows) {
    const rh = (h - top) / l.rows.length;
    return l.rows.map((r, i) => div('tick', at(w - GUTTER, top + rh * (i + .5) - 6, GUTTER - 8) + `color:${r.c ? `var(--${r.c})` : 'var(--ink3)'}`, esc(r.t))).join('');
  }
  if (!l.axis || h < 34) return '';
  return l.axis.map(([f, t]) => {
    const y = top + 3 + f * (h - top - 7);
    return div('tk', `top:${y}px`) + div('tick', at(w - GUTTER, Math.min(Math.max(y - 6, 1), h - 14), GUTTER - 7), t);
  }).join('');
}
const wash = 'background:repeating-linear-gradient(135deg,var(--warn) 0 2px,transparent 2px 5px)';
function rail(l, h, w = 3) {
  let s = '';
  if (l.project) s += div('', at(0, 0, w, h) + `background:var(--${l.project})`);
  else if (l.state?.k === 'unsaved') s += div('', at(0, 0, w, h) + wash);
  return s;
}
const buttons = (x, y) => div('btn', at(x, y), icon('gear')) + div('btn hot', at(x + 17, y), icon('info'));

// ---- A "Columns": kind | name | state | gutter, every part at a fixed x; the second line holds chips
function headA(l, o) {
  const { w, h } = o, x0 = 6 + (l.depth ?? 0) * 10, nx = x0 + 19, end = w - GUTTER, single = h < 36;
  if (single) l = withMissing(l);
  const y = single ? (h - 1) / 2 - 7 : 5;
  let s = rail(l, h);
  const muted = l.state?.k === 'nodata' || l.hidden;
  if (o.hover) s += div('', at(x0, y), icon(single ? 'open' : 'fold', 'var(--ink)'));
  else s += div('', at(x0, y), icon(l.kind, muted ? 'var(--ink4)' : l.colour ? `var(--${l.colour})` : 'var(--ink3)'));
  const stx = end - 16, bx = stx - 36;
  s += div('name', at(nx, y, (o.hover ? bx : l.state ? stx : end) - nx - 4) + (muted ? 'color:var(--ink3)' : ''), esc(l.name));
  if (l.state) s += ledAt(l.state, end - 8, y + 7);
  if (o.hover) s += buttons(bx, y - 1);
  if (!single) {
    const room = end - nx, ctl = [channel('a', l.ch, room < 80), room < 52 && l.ch ? '' : range('a', room < 80 && l.range ? { ...l.range, sym: false, log: false } : l.range, room < 115), lock('a', l), ...layersChips('a', l), source('a', l.src && room < 125 ? { ...l.src, text: l.src.text.replace(/.*· /, '').replace(room < 60 ? / .*/ : /$^/, '') } : l.src)].filter(Boolean);
    const rows = [];
    if (ctl.length) rows.push(ctl.join(''));
    const f = l.state && !['live', 'done'].includes(l.state.k) ? `<span style="color:${l.state.k === 'nodata' ? 'var(--ink3)' : ledInk(l.state)}">${stateWord(l.state)}</span>${l.facts ? ' · ' + l.facts : ''}` : l.facts;
    if (f) rows.push(`<span class="fact">${f}</span>`);
    if (l.heat && h > 84 && room > 115) rows.push(heatLegend(l, end - nx - 4));
    rows.forEach((r, i) => { const ry = 22 + i * 19; if (ry + 16 <= h) s += div('line', at(nx, ry, end - nx - 2, 16), r); });
  }
  return s + (single ? '' : gutter(l, w, h)) + (single ? div('tick', at(end + 1, y + 1, GUTTER - 5) + (shortWord(l.state) && l.state.k !== 'nodata' ? `color:${ledInk(l.state)}` : ''), shortWord(l.state) || l.brief || '') : '');
}
const heatLegend = (l, w) => `<span class="fact" style="display:flex;align-items:center;gap:4px;width:${w}px">${l.heat[0]}<b class="heat" style="flex:1"></b>${l.heat[1]}</span>`;

// ---- B "Strip": a tile in the lane's colour carries kind and state; controls sit in a strip along the lane's foot
function headB(l, o) {
  const { w, h } = o, d = (l.depth ?? 0) * 8, single = h < 36, T = single ? Math.min(18, h - 3) : 22, x0 = 5 + d, end = w - GUTTER;
  const strip = !single && h >= 52 && (l.ch || l.range || l.layers || l.src || l.sync), top = 0, foot = strip ? 21 : 0;
  const y = single ? (h - 1 - T) / 2 : 5, c = l.state?.k === 'nodata' ? 'ink4' : l.colour ?? 'ink3', nx = x0 + T + 7;
  let s = rail(l, h);
  s += div('', at(x0, y, T, T) + `border-radius:3px;display:grid;place-items:center;background:color-mix(in srgb,var(--${c}) 24%,var(--surface));border:1px solid color-mix(in srgb,var(--${c}) 60%,var(--surface))`, icon(l.kind, `var(--${c})`, single ? 11 : 14));
  if (l.state) s += div('', at(x0 + T - 7, y + T - 7) + 'background:var(--surface);border-radius:50%;padding:1px', mark(l.state, 9));
  const bx = end - 38;
  s += div('name', at(nx, single ? y + T / 2 - 7 : 3, (o.hover ? bx : end) - nx - 4) + 'font-weight:700', esc(l.name));
  if (o.hover) s += buttons(bx, single ? y + T / 2 - 8 : 3);
  if (!single) {
    const f = [stateWord(l.state), l.facts].filter(Boolean).join(' · ');
    if (f) s += div('fact', at(nx, 16, end - nx - 4), f);
    if (l.heat && h > 84 && end - nx > 115) s += div('', at(nx, 36, end - nx - 4), heatLegend(l, end - nx - 6));
  }
  if (strip) s += div('strip', at(0, h - foot, end - 4, foot) + `border-top:1px solid var(--grid);padding:2px 0 0 ${x0}px;display:flex;gap:4px;overflow:hidden`,
    [channel('b', l.ch), range('b', l.range), lock('b', l), ...layersChips('b', l), source('b', l.src)].filter(Boolean).join('').replace(/class="chip/g, 'style="position:static" class="chip'));
  return s + (single ? '' : gutter(l, w, h)) + (single && l.brief ? div('tick', at(end, h / 2 - 6, GUTTER - 7), l.brief) : '');
}

// ---- C "Words": no icons and no boxes; the state is the rail; every setting is a word in one sentence
function headC(l, o) {
  const { w, h } = o, x0 = 12 + (l.depth ?? 0) * 10, end = w - GUTTER, single = h < 34, y = single ? (h - 1) / 2 - 7 : 4;
  let s = '';
  const st = l.state, c = `var(${stateInk(st)})`;
  const fill = !st || st.k === 'done' ? '' : st.k === 'computing' ? `linear-gradient(0deg,${c} ${st.p * 100}%,var(--ink4) ${st.p * 100}%)`
    : st.k === 'unsaved' ? `repeating-linear-gradient(0deg,${c} 0 4px,transparent 4px 7px)` : st.k === 'stale' ? `repeating-linear-gradient(0deg,${c} 0 1px,transparent 1px 3px)` : st.k === 'nodata' ? 'var(--ink4)' : c;
  if (l.project) s += div('', at(0, 0, 2, h) + `background:var(--${l.project})`);
  if (fill) s += div('', at(4, 2, 3, h - 5) + `background:${fill}`);
  const bx = end - 37;
  s += div('name', at(x0, y, (o.hover ? bx : end) - x0 - 4) + (st?.k === 'nodata' ? 'color:var(--ink3)' : ''), esc(l.name));
  if (o.hover) s += buttons(bx, y - 1);
  if (!single) {
    const words = [channel('c', l.ch), range('c', l.range), lock('c', l), ...layersChips('c', l), source('c', l.src)].filter(Boolean);
    const first = [st && st.k !== 'done' ? `<span class="sep" style="color:${c}">${stateWord(st)}</span>` : '', `<span class="fact">${l.kindWord ?? KIND[l.kind]}${l.facts ? ' · ' + l.facts : ''}</span>`].filter(Boolean).join('<span class="sep">·</span>');
    const rows = [first]; if (words.length) rows.push(words.join('<span class="sep">·</span>'));
    if (l.heat && h > 84 && end - x0 > 115) rows.push(heatLegend(l, end - x0 - 4));
    rows.forEach((r, i) => { const ry = 18 + i * 16; if (ry + 14 <= h) s += div('line', at(x0, ry, end - x0 - 2, 16), r); });
  }
  return s + (single ? '' : gutter(l, w, h)) + (single && l.brief ? div('tick', at(end, y + 1, GUTTER - 7), l.brief) : '');
}
const KIND = { events: 'events', series: 'series', bits: 'bits', states: 'states', heat: 'heat map', packets: 'packets', pictures: 'pictures', icons: 'icons', clips: 'clips', layers: 'layers', comments: 'comments', view: 'view', clock: 'clock' };

// ---- a group's head: its chevron in the kind column; folded, it carries its lanes' most pressing state
function group(v, g, o) {
  const x0 = (v === 'c' ? 10 : 6) + (g.depth ?? 0) * 10, y = (o.h - 1) / 2, end = o.w - GUTTER;
  let s = div('', at(0, 0, o.w, o.h) + 'background:var(--stripe)') + (g.project ? rail(g, o.h) : '');
  s += div('', at(x0, y - 7), icon(g.folded ? 'open' : 'fold', 'var(--ink3)')) + div(v === 'c' ? 'name' : 'gname', at(x0 + 19, y - (v === 'c' ? 7 : 8), end - x0 - 40) + (v === 'c' ? 'font-weight:700' : ''), esc(g.name));
  if (g.clock) return s + div('tick', at(o.w - 128, y - 6, 121), g.clock);
  if (g.folded && g.state) s += v === 'a' ? ledAt(g.state, end - 8, y) : div('', at(end - 14, y - 6), mark(g.state));
  if (g.folded) s += div('tick', at(end, y - 6, GUTTER - 7), `${g.n} lanes`);
  return s;
}
// ---- the strip: design A's columns cut to the essentials. 'icons' is as wide as the shell's left rail, 'names' adds the name
const STRIP = { icons: 44, names: 96 };
function headStrip(l, o) {
  l = withMissing(l);
  const { w, h } = o, names = w > 60, one = h < 36, y = one ? (h - 1) / 2 : 12, muted = l.state?.k === 'nodata';
  const k = l.group ? (l.folded ? 'open' : 'fold') : l.kind, x = names ? 6 : 14, st = l.group && !l.folded ? null : l.state;
  let s = l.group ? div('', at(0, 0, w, h) + 'background:var(--stripe)') : '';
  s += rail(l, h) + div('', at(x, y - 7), icon(k, muted ? 'var(--ink4)' : l.colour && !l.group ? `var(--${l.colour})` : 'var(--ink3)'));
  if (names) s += div(l.group ? 'gname' : 'name', at(24, y - (l.group ? 8 : 7), w - 24 - (st ? 17 : 4)) + (l.group ? 'font-size:12px;' : 'font-size:10px;') + (muted ? 'color:var(--ink3)' : ''), esc(l.name));
  if (st) s += names ? ledAt(st, w - 9, y) : ledAt(st, w - 8, y - (one ? 0 : 4), 6);
  return s;
}
const HEADS = { a: headA, b: headB, c: headC, s: headStrip };
const head = (v, l, o) => div('head', `width:${o.w}px;height:${o.h}px;` + (o.hover ? 'background:var(--raised);' : ''), l.group && v !== 's' ? group(v, l, o) : HEADS[v](l, o));

// ---- time down: the same parts, the gutter along the foot
function headDown(v, l, o) {
  const { w, h } = o, foot = l.axis ? 16 : 0, m = { ...l, axis: null, rows: null };
  let s = HEADS[v](m, { w: w + GUTTER - 4, h: h - foot, hover: o.hover });
  const ax = l.axis ?? [];
  const rev = l.kind === 'heat' || l.kind === 'series';
  s += ax.map(([f, t]) => { const x = 4 + (rev ? 1 - f : f) * (w - 9), al = x < 20 ? 'left' : x > w - 24 ? 'right' : 'center', tw = 44, tx = al === 'left' ? 3 : al === 'right' ? w - tw - 4 : x - tw / 2;
    return div('', `left:${x}px;bottom:0;width:1px;height:4px;background:var(--ink4)`) + div('tick', `left:${tx}px;top:${h - 17}px;width:${tw}px;text-align:${al}`, t); }).join('');
  return div('head', `width:${w}px;height:${h}px;` + (o.hover ? 'background:var(--raised)' : ''), s);
}

// ---- bodies: enough of a lane to judge its head by
function rnd(seed) { let a = seed * 7919 + 13; return () => (a = (a * 16807) % 2147483647) / 2147483647; }
function body(l, w, h) {
  const r = rnd(l.seed ?? l.name.length + 3), col = `var(--${l.colour ?? 'slate'})`; let g = '';
  const wave = (y, amp, c, f, ph = 0) => { let d = ''; for (let x = 0; x <= w; x += 3) d += `${x ? 'L' : 'M'}${x} ${(y + amp * Math.sin(x / f + ph) * (.6 + .4 * Math.sin(x / 90 + ph))).toFixed(1)}`; return `<path d="${d}" fill="none" stroke="${c}" stroke-width="1.3"/>`; };
  if (l.group || l.state?.k === 'nodata') g = l.group ? '' : `<text x="10" y="${h / 2 + 4}" fill="var(--ink4)" font-family="Mono" font-size="10">no data yet</text>`;
  else if (l.draw === 'env') for (let x = 0; x < w; x += 2) { const a = (h / 2 - 5) * (.35 + .5 * Math.abs(Math.sin(x / 41)) * r()); g += `<rect x="${x}" y="${h / 2 - a}" width="2" height="${2 * a}" fill="${col}" opacity=".75"/>`; }
  else if (l.kind === 'series' || l.kind === 'layers') (l.cols ?? [l.colour]).forEach((c, i, all) => { const each = l.ch?.mode === 'each', n = all.length; g += wave(each ? h * (i + .5) / n : h / 2, each ? h / n * .36 : h * .36, `var(--${c})`, 17, i * 2.1); });
  else if (l.kind === 'bits') l.rows.forEach((b, i) => { const rh = h / l.rows.length; for (let x = 0; x < w;) { const n = 12 + r() * 60; if (r() > .45) g += `<rect x="${x}" y="${i * rh + 1.500}" width="${n}" height="${rh - 3}" fill="var(--${b.c})"/>`; x += n; } });
  else if (l.kind === 'heat') { for (let x = 0; x < w; x += 6) for (let y = 0; y < h; y += 6) { const k = Math.exp(-Math.pow((y - h * .55 - h * .25 * Math.sin(x / 60)) / 12, 2)) + r() * .25; g += `<rect x="${x}" y="${y}" width="6" height="6" fill="#de4968" opacity="${Math.min(1, k).toFixed(2)}"/>`; } }
  else if (l.kind === 'pictures') for (let x = 0; x < w; x += 58) g += `<rect x="${x + 1}" y="2" width="56" height="${h - 5}" fill="var(--sky)" opacity="${.25 + .3 * r()}"/><path d="M${x + 1} ${h - 3}l18 -${h * .4}l14 ${h * .2}l24 -${h * .3}v${h * .5}z" fill="var(--green)" opacity=".5"/>`;
  else if (l.kind === 'icons') for (let x = 18; x < w; x += 44) { const a = r() * 6.28; g += `<circle cx="${x}" cy="${Math.min(16, h / 2)}" r="10" fill="none" stroke="var(--ink3)"/><path d="M${x} ${Math.min(16, h / 2)}l${8 * Math.cos(a)} ${8 * Math.sin(a)}" stroke="${col}" stroke-width="1.500"/>`; }
  else if (l.kind === 'packets') for (let x = 4; x < w; x += 7) { const k = Math.round(x / 7) % 14 === 0; const a = k ? h - 8 : 5 + r() * h * .35; g += `<rect x="${x}" y="${h - 3 - a}" width="5" height="${a}" fill="${k ? 'var(--ink2)' : col}"/>`; }
  else if (l.kind === 'states' || l.kind === 'clips' || l.kind === 'comments') { const cs = l.cols ?? [l.colour ?? 'blue'], names = l.items ?? ['']; let i = 0; for (let x = 6; x < w; i++) { const n = 60 + r() * 110; g += `<rect x="${x}" y="3" width="${n}" height="${Math.min(h - 7, 40)}" rx="2" fill="var(--${cs[i % cs.length]})" fill-opacity=".25" stroke="var(--${cs[i % cs.length]})"/><text x="${x + 5}" y="${Math.min(h / 2 + 3, 26)}" fill="var(--ink)" font-family="Mono" font-size="10">${names[i % names.length]}</text>`; x += n + (l.kind === 'states' ? 0 : l.kind === 'clips' ? 2 : 120); } }
  else { const rows = l.rows?.length ?? 1, rh = h / rows; for (let k = 0; k < rows; k++) for (let x = 8 + r() * 40; x < w;) { const y = rh * (k + .5); if (r() > .45) { const n = 20 + r() * 50, bh = Math.min(rh - 5, 16); g += `<rect x="${x}" y="${y - bh / 2}" width="${n}" height="${bh}" fill="${col}" fill-opacity=".3" stroke="${col}"/>`; x += n + 18; } else { g += `<path d="M${x} ${y - 4}l4 4l-4 4l-4 -4z" fill="${col}"/>`; x += 16 + r() * 60; } } }
  return div('body', `width:${w}px;height:${h}px;` + (l.group ? 'background:var(--stripe)' : ''), `<svg width="${w}" height="${h}">${g}</svg>`);
}
const lane = (v, l, w, bw, o = {}) => `<div class="lane">${head(v, l, { w, h: o.h ?? l.h, hover: l.hover && !o.nohover, ...o })}${bw ? body(l, bw, o.h ?? l.h) : ''}</div>`;
const session = (v, list, w, bw) => `<div class="panel">${list.map(l => lane(v, l, w, bw)).join('')}</div>`;

// ---- the lanes
const GPIO = ['verm', 'teal', 'mag', 'violet', 'brown', 'slate', 'blue', 'orange'].map((c, i) => ({ t: 'D' + i, c }));
const L = {
  comments: { kind: 'comments', name: 'Comments', facts: '2 here', brief: '2', h: 40, items: ['vbus dip', 'ramp starts'], colour: 'violet' },
  sound: { kind: 'series', name: 'Sound', colour: 'sky', facts: '48 kHz · 24-bit', state: { k: 'live' }, ch: { n: 2, mode: 'one', pick: 0, names: ['L', 'R'] }, range: { mode: 'fit', sym: true }, axis: [[0, '0.6'], [.5, '0'], [1, '-0.6']], draw: 'env', brief: '±0.6', h: 64 },
  spec: { kind: 'heat', name: 'Sound spectrogram', facts: 'FFT 1024', state: { k: 'computing', p: .62 }, ch: { n: 2, mode: 'one', pick: 0, names: ['L', 'R'] }, range: { levels: 'all' }, heat: ['−112', '−20 dB'], axis: [[.06, '20 kHz'], [.37, '15 kHz'], [.68, '10 kHz'], [.95, '0 Hz']], brief: '0…24k', h: 112 },
  can: { kind: 'events', name: 'frames', colour: 'orange', facts: 'CAN · 500 kbit/s', state: { k: 'live' }, brief: '×3 611', depth: 1, h: 42 },
  err: { kind: 'events', name: 'errors', colour: 'verm', facts: 'CAN errors', src: { text: 'rig-b · 1 missing', tone: 'error' }, brief: '×4', depth: 1, h: 62 },
  phase: { kind: 'series', name: 'phase.current', colour: 'blue', cols: ['blue', 'violet', 'green'], facts: '20 kHz', state: { k: 'live' }, ch: { n: 3, mode: 'all', pick: 0, names: ['u', 'v', 'w'], colours: ['blue', 'violet', 'green'] }, range: { mode: 'round', sym: true }, axis: [[0, '15 A'], [.5, '0'], [1, '-15']], brief: '±15 A', depth: 1, h: 64 },
  adc: { kind: 'series', name: 'adc.raw', colour: 'teal', cols: ['teal'], facts: '1 MHz · 16 ch', ch: { n: 16, mode: 'one', pick: 2 }, range: { mode: 'fit' }, axis: [[0, '3 104'], [1, '988']], brief: '3 104', depth: 1, h: 64 },
  each: { kind: 'series', name: 'imu.accel', colour: 'verm', cols: ['verm', 'green', 'blue'], facts: '1 kHz · g', ch: { n: 3, mode: 'each', names: ['x', 'y', 'z'], colours: ['verm', 'green', 'blue'] }, range: { mode: 'fit' }, rows: [{ t: 'x', c: 'verm' }, { t: 'y', c: 'green' }, { t: 'z', c: 'blue' }], brief: '3 rows', depth: 1, h: 78 },
  log: { kind: 'series', name: 'supply.current', colour: 'green', cols: ['green'], facts: '10 Hz · autoranging', range: { mode: 'round', log: true }, axis: [[.02, '100 mA'], [.5, '1 mA'], [.97, '10 µA']], brief: '100 mA', h: 64 },
  gpio: { kind: 'bits', name: 'GPIO port', colour: 'verm', facts: '8 bits', state: { k: 'live' }, rows: GPIO, brief: '8 bits', h: 112 },
  keyed: { kind: 'events', name: 'layout.piece', colour: 'slate', facts: '4 of 24 pieces', rows: [{ t: '19' }, { t: '20' }, { t: '16' }, { t: '+21 ▸' }], brief: '24 rows', h: 76 },
  mode: { kind: 'states', name: 'mode', cols: ['green', 'purple', 'orange'], items: ['idle', 'run', 'fault'], colour: 'green', facts: '3 states', brief: 'run', h: 42 },
  level: { kind: 'icons', name: 'heading', colour: 'sky', facts: 'icons and data · °', range: { mode: 'fixed' }, axis: [[.45, '360°'], [.97, '0°']], brief: '212°', h: 72 },
  video: { kind: 'pictures', name: 'cam0', facts: '1920×1080 · 30 fps', state: { k: 'live' }, brief: '30 fps', colour: 'sky', h: 52 },
  pkts: { kind: 'packets', name: 'cam0.packets', facts: 'H.264 · key each 60', brief: '4 Mb/s', colour: 'sky', axis: [[.05, '88 kB'], [1, '0']], h: 52 },
  clips: { kind: 'clips', name: 'V1', facts: '5 clips', sync: true, items: ['intro', 'bench', 'scope'], colour: 'purple', brief: '5 clips', h: 52 },
  over: { kind: 'layers', name: 'phase', cols: ['slate', 'teal'], facts: '2 of 3 shown', range: { mode: 'fit' }, layers: [{ name: 'phase', colour: 'slate', active: true }, { name: 'torque', colour: 'teal' }], axis: [[0, '1'], [.5, '0'], [1, '-1']], brief: '±1', h: 64 },
  who: { kind: 'events', name: 'Who', colour: 'blue', facts: 'commands to hardware', state: { k: 'live' }, brief: '×12', h: 42 },
  bursts: { kind: 'events', name: 'Sound bursts', colour: 'blue', facts: 'over −40 dBFS', state: { k: 'done' }, brief: '×4', h: 42 },
  rate: { kind: 'series', name: 'rx rate', colour: 'blue', cols: ['blue'], facts: 'per 1 s', state: { k: 'stale' }, range: { mode: 'round' }, axis: [[0, '2'], [1, '0']], brief: '2 /s', h: 64 },
  unsaved: { kind: 'events', name: 'peaks', colour: 'olive', facts: 'pass 3', state: { k: 'unsaved' }, brief: '×51', h: 42 },
  failed: { kind: 'heat', name: 'Mic spectrogram', facts: 'FFT 4096', state: { k: 'failed' }, range: { levels: '90 dB' }, brief: '–', h: 62 },
  nodata: { kind: 'series', name: 'plug.current', state: { k: 'nodata' }, facts: '', brief: '', h: 42 },
  ref: { kind: 'events', name: 'rx', colour: 'violet', facts: 'UART · 115 200', src: { text: 'bench' }, project: 'violet', brief: '×310', depth: 1, h: 62 },
  view: { kind: 'view', name: 'Stretch', facts: 'the app’s own lane', brief: '', h: 42 },
};
const G = (name, o = {}) => ({ group: true, name, h: 22, ...o });
const SESSION = [L.comments, L.sound, { ...L.spec, hover: true }, G('can0'), L.can, L.err, G('motor'), L.phase, L.each, G('uart[0]', { folded: true, n: 3, state: { k: 'live' } }), L.gpio, L.keyed, L.rate];
