// The pages: which lanes, sizes and states each shows.
const light = new URLSearchParams(location.search).has('light');
document.documentElement.className = light ? 'light' : 'dark';
const DESIGN = {
  a: ['A · Columns (picked)', 'Kind, name, state and scale each keep a fixed column. Controls are small chips on the second line.'],
  b: ['B · Strip', 'A tile in the lane’s colour carries kind and state. Controls sit in a strip along the lane’s foot, every choice visible.'],
  c: ['C · Words', 'No icons, no boxes. The state is the bar at the left; every setting is a dotted word that opens its choices.'],
};
const cap = (t, inner) => `<div><div class="cap" style="margin-bottom:4px">${t}</div>${inner}</div>`;
const one = (v, l, w, o = {}) => `<div class="panel">${lane(v, l, w, 0, { nohover: true, ...o })}</div>`;
const FOLD = 22;

const KINDS = [
  ['Series, 1 of 2 channels', 'sound'], ['Series, channels overlaid', 'phase'], ['Series, a row per channel', 'each'], ['Series, 1 of 16', 'adc'], ['Series, log scale', 'log'],
  ['Bits', 'gpio'], ['Heat map', 'spec'], ['Events', 'can'], ['Events in keyed rows', 'keyed'], ['States', 'mode'], ['Icons and data', 'level'],
  ['Pictures', 'video'], ['Packets', 'pkts'], ['Clips (edit track)', 'clips'], ['Tracks overlaid', 'over'], ['Comments', 'comments'], ['The app’s own view', 'view'], ['Scopewright: Who', 'who'],
];
const STATES = [['Live', 'can'], ['Computing', 'spec'], ['Done', 'bursts'], ['Stale', 'rate'], ['Unsaved', 'unsaved'], ['Failed', 'failed'], ['Expected, no data', 'nodata'], ['Source missing', 'err'], ['From another project', 'ref']];

function kinds(v) {
  const W = 232, cell = ([label, k]) => {
    const l = { ...L[k], depth: 0 }, rec = { ...l, state: null }, live = { ...l, state: { k: 'live' } }, isView = ['comments', 'view', 'clips'].includes(l.kind);
    return `<div class="cap" style="padding-top:4px">${label}</div>${one(v, rec, W)}${isView ? '<div class="cap" style="padding-top:4px">never live</div>' : one(v, live, W)}${one(v, { ...(isView ? rec : live), hover: true }, W, { nohover: false })}${one(v, isView ? rec : live, W, { h: FOLD })}`;
  };
  return `<div class="grid" style="grid-template-columns:150px repeat(4,234px)"><span></span><span class="cap">open, recorded</span><span class="cap">open, live</span><span class="cap">pointer on the head</span><span class="cap">folded to one line (22 px)</span>${KINDS.map(cell).join('')}</div>`;
}
function variant(v) {
  const [name, what] = DESIGN[v];
  const groups = [G('motor'), G('can1', { folded: true, n: 9, state: { k: 'live' } }), G('analysis', { folded: true, n: 4, state: { k: 'failed' } }), G('rig-b', { depth: 1, project: 'violet' }), G('device clock', { clock: 'no map · own origin' })];
  const down = ['sound', 'can', 'spec', 'phase', 'gpio', 'mode'].map((k, i) => ({ ...L[k], depth: 0, rows: null, name: L[k].name }));
  return `<h1>${name}</h1><p>${what}</p>${v === 'a' ? round2() : ''}
  <h2>Every kind</h2>${kinds(v)}
  <h2>Every state</h2><div class="grid" style="grid-template-columns:repeat(5,234px)">${STATES.map(([t, k]) => cap(t, one(v, { ...L[k], depth: 0 }, 232) + '<div style="height:4px"></div>' + one(v, { ...L[k], depth: 0 }, 232, { h: FOLD }))).join('')}</div>
  <h2>Groups</h2><div class="row">${cap('open · folded, its lanes’ most pressing state · folded, one failed · nested, another project · a clock without a map', `<div class="panel">${groups.map(g => lane(v, g, 232, 0)).join('')}</div>`)}
  ${cap('narrow column, 170 px', `<div class="panel">${['sound', 'spec', 'can', 'adc', 'err'].map(k => lane(v, { ...L[k], hover: false }, 170, 0)).join('')}</div>`)}
  ${cap('narrowest, 128 px', `<div class="panel">${['sound', 'spec', 'can', 'adc', 'err'].map(k => lane(v, { ...L[k], hover: false }, 128, 0)).join('')}</div>`)}
  ${cap('very small lanes: 32, 20, 16 px', `<div class="panel">${[32, 20, 16].map(h => lane(v, L.sound, 232, 0, { h }) + lane(v, { ...L.can, depth: 0 }, 232, 0, { h })).join('')}</div>`)}</div>
  <h2>Time running down</h2><div class="panel" style="display:inline-flex">${down.map((l, i) => headDown(v, l, { w: [150, 130, 190, 190, 150, 110][i], h: 74 })).join('')}</div>`;
}

function sessions() {
  return `<h1>One session, three designs</h1><p>The same thirteen lanes. The spectrogram has the pointer on its head. Heads are 232 px wide, as on a wide window.</p>
  <div class="row">${['a', 'b', 'c'].map(v => `<div><h2 style="margin-top:6px">${DESIGN[v][0]}</h2><p class="cap" style="max-width:520px;min-height:32px">${DESIGN[v][1]}</p>${session(v, SESSION, 232, 300)}</div>`).join('')}</div>`;
}

function round2() {
  const st = [['live', 'live', 'good, on the pointer’s card only'], ['computing', 'computing 62 %', 'info: today’s pie, with the glow'], ['stale', 'stale', 'warn'], ['unsaved', 'unsaved', 'warn, and a hatched edge'], ['failed', 'failed', 'crit'], ['missing', 'missing', 'crit: a source; an open head has the badge'], ['nodata', 'no data yet', 'off, no glow']];
  const hov = [L.comments, L.sound, L.spec, { ...L.can, depth: 0 }, L.gpio, L.mode].map(l => ({ ...l, hover: true }));
  return `<div class="row" style="gap:44px;align-items:flex-start"><div><h2>The light</h2><table>${st.map(([k, w, n]) => `<tr><td>${led({ k, p: .62 }, 8)}</td><td>${led({ k, p: .62 }, 16)}</td><td>${w}</td><td class="cap">${n}</td></tr>`).join('')}</table>
  <p class="cap" style="max-width:330px;margin-top:8px">vhrd_egui’s StatusLight: its dot, two glow rings and status colours; right at 2×. Done and recorded lanes have no light. The colour never stands alone: the word is under the name, or in the value’s place on one line.</p></div>
  <div><h2>Gear and i: one spot</h2><div class="panel">${hov.map(l => lane('a', l, 232, 0)).join('')}${hov.slice(1, 4).map(l => lane('a', l, 232, 0, { h: FOLD })).join('')}</div><p class="cap" style="max-width:240px;margin-top:8px">Every lane as if under the pointer. The kind’s icon turns into the fold arrow, where a group has its own.</p></div>
  <div><h2>Folding is a setting</h2><div class="pop" style="width:270px"><div class="cap">Timeline</div>${opt('box', true, 'Lanes fold to one line')}<div class="o"><span style="padding-left:18px">Height of a folded lane</span><small><span class="chip"><span>22 px</span></span></small></div></div>
  <p class="cap" style="max-width:270px;margin:8px 0">Off: lanes have no fold arrow, groups still fold.</p><div class="panel">${[L.sound, L.spec, { ...L.can, depth: 0 }, L.rate, L.unsaved, L.failed, L.nodata, L.gpio].map(l => lane('a', l, 232, 0, { h: FOLD })).join('')}</div></div></div>`;
}

const PANEL_ICON = '<svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" stroke-width="1.3" style="display:block"><rect x="1.5" y="2" width="11" height="10" rx="1.5"/><path d="M5 2v10"/></svg>';
function ruled(v, w, bw, inner) {
  const ticks = [...Array(Math.floor(bw / 75))].map((_, i) => div('tick', at(i * 75 + 4, 6) + 'position:absolute', `${i} s`) + div('', at(i * 75, 14, 1, 8) + 'position:absolute;background:var(--ink4)')).join('');
  return `<div class="panel" style="position:relative"><div class="lane">${div('head', `width:${w}px;height:23px`, div('', at(w < 60 ? 15 : 6, 4) + 'color:var(--ink2)', PANEL_ICON) + (w > 200 ? div('fact', at(25, 4), 'host · 4 s') : ''))}${div('body', `width:${bw}px;height:23px`, `<div style="position:relative">${ticks}</div>`)}</div>${inner}</div>`;
}
function strip() {
  const S = SESSION.concat(L.failed), plain = S.map(l => ({ ...l, hover: false })), top = 23 + L.comments.h + L.sound.h, W = STRIP;
  const all = (v, w, bw) => ruled(v, w, bw, plain.map(l => lane(v, l, w, bw)).join(''));
  const card = `<div style="position:absolute;left:${W.icons + 4}px;top:${top}px;box-shadow:0 6px 18px #000a;border:1px solid var(--line)">${head('a', { ...L.spec, hover: true }, { w: 232, h: L.spec.h, hover: true })}</div>`;
  const icons = all('s', W.icons, 300).replace(/<\/div>$/, card + '</div>');
  const two = (l, o) => `<div class="row" style="gap:8px">${[W.names, W.icons].map(w => `<div class="panel">${lane('s', { ...l, depth: 0, hover: false }, w, 0, o)}</div>`).join('')}</div>`;
  const down = (v, h) => ['sound', 'can', 'spec', 'phase', 'gpio', 'mode'].map((k, i) => { const l = { ...L[k], depth: 0, rows: null }, w = [150, 130, 190, 190, 150, 110][i]; return v === 'a' ? headDown('a', l, { w, h }) : head('s', l, { w, h }); }).join('');
  return `<h1>The strip</h1><p>Design A with only the essentials. The switch in the corner beside the ruler steps full heads, names, icons, as the side panels’ switch does. Dragging the column’s edge below 128 px does the same. With the pointer on a strip the full head opens over the lane, and every control on it works.</p>
  <div class="row"><div>${cap('full head, 232 px', all('a', 232, 300))}</div><div>${cap('strip of names, 96 px: kind, name, light', all('s', W.names, 300))}</div>
  <div>${cap('strip of icons, 44 px, as the shell’s left rail; the pointer opens the full head', icons)}</div></div>
  <h2>Every kind</h2><div class="grid" style="grid-template-columns:repeat(6,170px);gap:14px 20px">${KINDS.map(([t, k]) => cap(t, two(L[k]))).join('')}</div>
  <h2>Every state</h2><div class="grid" style="grid-template-columns:repeat(6,170px);gap:14px 20px">${STATES.map(([t, k]) => cap(t, two(L[k], { h: 42 }) + '<div style="height:4px"></div>' + two(L[k], { h: FOLD }))).join('')}</div>
  <h2>Time running down</h2><div class="row">${cap('full heads, 74 px', `<div class="panel" style="display:inline-flex">${down('a', 74)}</div>`)}</div><div class="row" style="margin-top:12px">${cap('strip, 22 px', `<div class="panel" style="display:inline-flex">${down('s', 23)}</div>`)}</div>`;
}

const opt = (kind, sel, text, note = '', dis = '') => `<div class="o ${sel ? 'sel' : ''} ${dis ? 'dis' : ''}"><b class="${kind}${sel && kind === 'box' ? ' on' : ''}"></b><span>${text}</span><small>${dis || note}</small></div>`;
const CH = [
  ['1 channel', null], ['2, named', { n: 2, mode: 'one', pick: 0, names: ['L', 'R'] }], ['3, all shown', { n: 3, mode: 'all', pick: 0, names: ['x', 'y', 'z'], colours: ['verm', 'green', 'blue'] }],
  ['3, one shown', { n: 3, mode: 'one', pick: 1, names: ['x', 'y', 'z'], colours: ['verm', 'green', 'blue'] }], ['8, one shown', { n: 8, mode: 'one', pick: 4 }], ['8, all shown', { n: 8, mode: 'all', pick: 0 }], ['64, one shown', { n: 64, mode: 'one', pick: 36 }], ['64, a row each', { n: 64, mode: 'each', pick: 0 }],
];
const RG = [
  ['Off: a fixed range', { mode: 'fixed' }], ['To min and max', { mode: 'fit' }], ['To round values', { mode: 'round' }], ['Round, symmetric', { mode: 'round', sym: true }], ['Fit, log', { mode: 'fit', log: true }], ['Heat map, all levels', { levels: 'all' }], ['Heat map, top 90 dB', { levels: '90 dB' }],
];
const bare = s => `<div class="line" style="min-height:18px">${s || '<span class="cap">nothing to switch: no control</span>'}</div>`;
const table = (list, f) => `<table><tr><th></th>${['a', 'b', 'c'].map(v => `<th style="min-width:210px">${DESIGN[v][0]}</th>`).join('')}</tr>${list.map(([t, x]) => `<tr><td>${t}</td>${['a', 'b', 'c'].map(v => `<td>${bare(f(v, x))}</td>`).join('')}</tr>`).join('')}</table>`;
function controls() {
  const axes = [['fixed', { mode: 'fixed' }, ['1', '0', '-1'], .3, 0], ['fit', { mode: 'fit' }, ['0.31', '', '-0.18'], .94, 0], ['round', { mode: 'round' }, ['0.4', '', '-0.2'], .8, 0], ['round ±', { mode: 'round', sym: true }, ['0.4', '0', '-0.4'], .62, 0]];
  return `<h1>The two new controls</h1><p>Both stand on the head, and in the lane’s menu under the same names.</p>
  <div class="row" style="gap:48px"><div><h2>Channel switch, a series of N</h2>${table(CH, channel)}
  <p class="cap" style="margin-top:8px;max-width:760px">A click picks a channel. Shift-click adds one beside it (series only). ‹ › step, the middle opens the list. The wheel over the control steps too.</p></div>
  <div><h2>Range of the value axis</h2>${table(RG, range)}</div></div>
  <h2>What a click opens, the same in all three designs</h2><div class="row" style="gap:28px">
  ${cap('channels of a 16-channel series', `<div class="pop" style="width:290px">${opt('dot', false, 'All on one scale')}${opt('dot', false, 'A row each')}${opt('dot', true, 'One channel')}<hr><div style="display:grid;grid-template-columns:repeat(8,1fr);gap:3px">${[...Array(16)].map((_, k) => `<span class="chip" style="justify-content:center;${k === 2 ? 'background:var(--ink);color:var(--bg)' : ''}">${k + 1}</span>`).join('')}</div></div>`)}
  ${cap('channels of a spectrogram', `<div class="pop" style="width:330px">${opt('dot', false, 'All on one scale', '', 'a heat map draws one')}${opt('dot', false, 'A row each', '', 'a heat map draws one')}${opt('dot', true, 'One channel')}<hr><div style="display:flex;gap:3px"><span class="chip"><span class="on">L</span></span><span class="chip"><span>R</span></span></div></div>`)}
  ${cap('range of a series', `<div class="pop" style="width:330px"><div class="cap">Follow the samples in view</div>${opt('dot', false, 'Off', 'keeps −1 … 1')}${opt('dot', false, 'To min and max', '−0.18 … 0.31')}${opt('dot', true, 'To round values', '−0.4 … 0.4')}<hr>${opt('box', true, '± Same scale up and down')}${opt('box', false, 'Log scale', '', 'values go below 0')}</div>`)}
  ${cap('levels of a heat map', `<div class="pop" style="width:260px">${opt('dot', true, 'All levels', '−112 … −20 dB')}${[120, 90, 60].map(d => opt('dot', false, `Top ${d} dB`)).join('')}</div>`)}</div>
  <h2>One signal under each range mode (design A)</h2><div class="row">${axes.map(([t, r, a, amp]) => cap(t, `<div class="panel">${rangeDemo(r, a, amp)}</div>`)).join('')}</div>`;
}
function rangeDemo(r, a, amp) {
  const l = { ...L.sound, name: 'torque', facts: '1 kHz · N·m', state: null, ch: null, range: r, axis: a.map((t, i) => [i / 2, t]).filter(x => x[1]), draw: null }, h = 74, w = 150;
  // the signal runs -0.18 to 0.31; place it on the axis the mode gives
  const hi = parseFloat(a[0]), lo = parseFloat(a[2]); let d = '';
  for (let x = 0; x <= w; x += 2) { const v = .065 + .245 * Math.sin(x / 13); d += `${x ? 'L' : 'M'}${x} ${(3 + (hi - v) / (hi - lo) * (h - 7)).toFixed(1)}`; }
  return `<div class="lane">${head('a', l, { w: 190, h })}${div('body', `width:${w}px;height:${h}px`, `<svg width="${w}" height="${h}"><path d="${d}" fill="none" stroke="var(--sky)" stroke-width="1.4"/></svg>`)}</div>`;
}

const FAULTS = [
  ['sound', 'Scopewright, demo. The gear and i sit left of the scale here, at the edge on the next lane. The name is cut to “Sound sp…” with a free line below it. The level range hangs in the corner, 3 px from the edge; everything else starts at 8.'],
  ['heat', 'Scopewright, demo. The kind marks are font glyphs of unlike size and weight; the heat map’s is a tall grey block. The level range “0 to 9” has no unit and no place.'],
  ['can', 'Scopewright, demo. The status light is centred higher than the name. The two buttons repeat on every lane, brighter than anything the lane says about itself.'],
  ['gpio', 'Scopewright, demo. Bit names stand in the data, over the first pulses, while the head beside them is empty.'],
  ['rec', 'Scopewright, recording. Group names are a larger, bolder font than their lanes and the pinned lane. Names start at three different places.'],
  ['rate', 'Scopewright, a derived rate. Comments has no light, so its name starts further left. Beside a scale the buttons move left.'],
  ['badges', 'eventfull. The source badge is on the name’s line or under it, by its length. It is the only bordered box, and louder than the name.'],
  ['chips', 'eventfull. Overlaid tracks: chips start beside the name and wrap to the edge, left of the name. “phase” is written twice.'],
  ['bands', 'eventfull. A project band pushes the mark and the name right.'],
  ['narrow', 'eventfull, time down. The names are gone (“◆…”), the chips stay.'],
  ['log', 'eventfull. “log” in the accent red, which elsewhere means live, error or selected. The name touches the scale.'],
];
const today = () => `<h1>Today</h1><p>Heads cut from pictures the apps’ own UI tests render, 2× size. Sources are in the README.</p><div class="grid" style="grid-template-columns:repeat(2,520px 300px);gap:18px 20px">${FAULTS.map(([f, t]) => `<img src="today/${f}.png" style="image-rendering:pixelated;zoom:2;max-width:260px;border:1px solid var(--line)"><p class="cap" style="font-size:12px">${t}</p>`).join('')}</div>`;

const PAGE = { today, strip, sessions, controls, a: () => variant('a'), b: () => variant('b'), c: () => variant('c') };
const here = document.documentElement.dataset.page;
document.body.innerHTML = `<div class="cap nav" style="margin-bottom:12px">${[['a', 'A Columns (picked)'], ['strip', 'Strip'], ['controls', 'Channel and range controls'], ['today', 'Today'], ['sessions', 'Round 1: three designs'], ['b', 'B Strip'], ['c', 'C Words']].map(([p, t]) => `<a style="color:var(--${p === here ? 'ink' : 'ink3'});margin-right:16px" href="${p}.html${light ? '?light' : ''}">${t}</a>`).join('')}<a style="color:var(--ink3)" href="${light ? '?' : '?light'}">${light ? 'dark' : 'light'}</a></div>` + PAGE[here]();
