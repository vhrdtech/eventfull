// Reading every lane from the ruler, the pinned card while lanes move, and how numbers are written. Data and names are made up.

// ---- values on the ruler. A lane's val: { t: text, y: its top in the lane, head: in the head, dx, mute }
const val = (x, y, t, o = {}) => `<span class="val ${o.mute ? 'mute' : ''}" style="${o.right != null ? `right:${o.right}px` : `left:${x}px`};top:${y}px">${esc(t)}</span>`;
function valued(lanes, { w, hw = 160, px, h, time, cut, extra = '', rul }) {
  let y = 24, s = '';
  for (const n of lanes) {
    const lh = n.h ?? n.l.h, v = n.val;
    if (v) s += v.head ? val(0, y + (lh - 13) / 2, v.t, { right: w + 5, mute: v.mute }) : val(hw + px + (v.dx ?? 6), y + (v.y ?? 0), v.t, v);
    y += lh;
  }
  return scene({ w, hw, px, lanes, on: 0, py: -15, h: h ?? y, ruler: rul ?? RUL(100, i => `0:03.${395 + i * 5}`, '', [px, px + 86]), extra: s + rulerTag(hw + px + 6, time ?? '0:03.401 4') + extra });
}
const states = (list) => () => list.map(([x, w, t, c]) => box(x, 13, w, 16, c, t)).join('');
const THIN = { l: H('bits', 'pwm.enable', { colour: 'verm', h: 18 }), d: w => dig(w, 3, 11, 'verm', [40, 92, 130, 206, 244, 300, 338, 420, 470, 520, 610, 700]) };
const FOLDED = { l: G('motor', { folded: true, n: 3, h: 22 }), d: w => [30, 90, 140, 210, 260, 350, 410, 470, 560, 640, 720].filter(x => x < w).map(x => box(x, 6, 22, 10, 'slate')).join('') };
const OFFLANE = { l: H('series', 'temp', { colour: 'teal', facts: '10 Hz', h: 42 }), d: (w, h) => hatch(0, w, h) };
const PH = (w, h) => wave(w, h / 2, 21, 'blue', 26) + wave(w, h / 2, 21, 'violet', 26, 2.09) + wave(w, h / 2, 21, 'green', 26, 4.19);
const canD = SES.can.d, line1 = (px, c = 'blue', f = 33, a = 19) => (w, h) => wave(w, h / 2, a, c, f) + dot(px, wy(px, h / 2, a, f), c);

const rulerHover = () => valued([
  { ...SES.can, val: { t: '0x123  wheel_speed  412.5 rpm', y: 0 } },
  { ...SES.i2c, val: { t: '0x68 R 71  who_am_i', y: 0 } },
  { ...SES.mode, val: { t: 'run', y: 0 } },
  { l: CUR, d: line1(320), val: { t: ' 1.024 A', y: 48 } },
  { ...THIN, val: { t: 'low', head: 1 } },
  { ...SES.spec, val: { t: '3 656 Hz  −31.4 dB', y: 71 } },
  { ...OFFLANE, val: { t: '–  not recorded', y: 14, mute: 1 } },
  FOLDED,
], { w: 780, px: 320, rul: RT, time: '0:03.401 400' });

const downValues = () => { // time runs down: lanes are columns, the ruler is at the left
  const X = [70, 200, 330, 460], N = ['can0', 'mode', 'supply', 'pwm'], HH = 40, y = 150;
  let g = X.map(x => `<path d="M${x} 0V260" stroke="var(--line)"/>`).join('') + `<rect width="560" height="${HH}" fill="var(--surface)"/><path d="M0 ${HH}H560" stroke="var(--line)"/>` + N.map((t, i) => T(X[i] + 6, 14, t)).join('');
  g += [70, 110, 190, 230].map((v, i) => T(6, v + 4, `0:03.${['400', '405', '415', '420'][i]}`, 'ink3')).join('');
  g += box(82, 60, 106, 26, 'orange', '0x0A0') + box(82, 136, 106, 28, 'orange', '0x123', { hot: 1 }) + box(82, 200, 106, 26, 'orange', '0x0A0') + box(212, 44, 106, 70, 'green', 'idle') + box(212, 116, 106, 142, 'purple', 'run');
  let d = ''; for (let t = HH; t < 260; t += 2) d += `${t > HH ? 'L' : 'M'}${(362 + 16 * Math.sin(t / 22)).toFixed(1)} ${t}`;
  g += `<path d="${d}" fill="none" stroke="var(--blue)" stroke-width="1.3"/>` + dot(362 + 16 * Math.sin(y / 22), y, 'blue') + `<path d="M472 40V90H530V128H472V190H530V260" fill="none" stroke="var(--verm)" stroke-width="1.3"/><path d="M0 ${y}H560" stroke="var(--ink3)"/>`;
  const v = (x, yy, t) => val(x, yy, t);
  return `<div class="scene" data-fixed style="width:560px;height:260px"><svg width="560" height="260">${g}</svg>${v(76, 23, '0x123, 8 B')}${v(206, 23, 'run')}${v(393, y + 5, ' 1.024 A')}${v(480, y + 5, 'low')}<span class="tag" style="left:2px;top:${y - 7}px;background:var(--ink);color:var(--bg)">0:03.410</span>${pointer(50, y)}</div>`;
};
const valueCases = () => `<div ${G3}>
  ${kase('<b>Resting on a lane.</b> Only that lane’s card. No other lane writes anything.', scene({ px: 140, on: 0, ruler: RUL(100, i => `0:03.${395 + i * 5}`, '', [140, 230]), extra: rulerTag(306, '0:03.401 4'), lanes: [{ l: SPEC.can, d: canBody(1), h: 42 }, { l: with_(CUR, { h: 62 }), d: line1(140, 'blue', 23, 18) }], c: { ...canCard, rows: canCard.rows.slice(0, 2) } }))}
  ${kase('<b>Items.</b> The value stands in the free strip over them, else under them. Between two items it is a dash.', valued([{ l: SPEC.can, d: canBody(-1), h: 42, val: { t: '0x123  412.5 rpm', y: 0 } }, { l: SPEC.i2c, d: states([[12, 84, '0x68 W 75', 'green'], [226, 84, '0x68 R 71', 'green']]), h: 42, val: { t: '–', y: 14, mute: 1 } }, { l: SPEC.state, d: states([[6, 90, 'idle', 'green'], [98, 280, 'run', 'purple']]), h: 42, val: { t: 'run', y: 0 } }], { w: 400, px: 110 }))}
  ${kase('<b>Lines.</b> The value goes where the line is not: right of the pointer’s column, then left of it, at the top or the foot.', valued([{ l: with_(CUR, { h: 62 }), d: line1(110, 'blue', 23, 18), val: { t: ' 1.684 A', y: 1 } }, { l: H('series', 'phase', { colour: 'blue', facts: '3 ch · 20 kHz', axis: [[0, '15 A'], [1, '−15']], h: 90 }), d: (w, h) => `<svg y="0" width="${w}" height="72">${PH(w, 72)}</svg>`, val: { t: 'u  8.41  v −11.96  w  3.55 A', y: 76 } }], { w: 400, px: 110 }))}
  ${kase('<b>A lane under 22 px, or without a free place.</b> The value stands at the right end of its head and covers no data.', valued([{ ...THIN, val: { t: 'low', head: 1 } }, { l: H('states', 'mode', { colour: 'green', h: 18 }), d: () => box(2, 2, 90, 14, 'green', 'idle') + box(94, 2, 300, 14, 'purple', 'run'), val: { t: 'run', head: 1 } }, { l: H('series', 'supply', { colour: 'blue', h: 18 }), d: (w, h) => wave(w, h / 2, 6, 'blue', 20), val: { t: '1.284 A', head: 1 } }, { l: H('events', 'uart0.rx', { colour: 'violet', h: 18 }), d: () => box(20, 2, 60, 14, 'violet', 'OK') + box(100, 2, 120, 14, 'violet', 'T=21.4'), val: { t: 'T=21.4', head: 1 } }], { w: 400, px: 110 }))}
  ${kase('<b>No value there.</b> A dash, with the reason where there is one. The dash is as wide as the number, so nothing moves.', valued([{ ...OFFLANE, val: { t: '–  not recorded', y: 14, mute: 1 } }, { l: with_(CUR, { h: 62 }), d: (w, h) => clip(0, 90, h, wave(90, h / 2, 18, 'blue', 23)) + hatch(90, w - 90, h), val: { t: '–  computing', y: 24, mute: 1 } }], { w: 400, px: 130 }))}
  ${kase('<b>A folded group.</b> It has no single value, so it writes none. Unfolded, each lane has its own.', valued([FOLDED, { l: G('motor', { n: 2, h: 22 }), d: () => '' }, { l: H('states', 'mode', { colour: 'green', h: 42 }), d: states([[6, 90, 'idle', 'green'], [98, 280, 'run', 'purple']]), val: { t: 'run', y: 0 } }, { l: with_(CUR, { h: 62, name: 'current' }), d: line1(110, 'blue', 23, 18), val: { t: ' 1.684 A', y: 1 } }], { w: 400, px: 110 }))}
  ${kase('<b>A heat map.</b> It has no free place. The strongest point of the column stands at the lane’s foot, the only label over data.', valued([{ l: HEATL, d: (w, h) => cells(w, h, spec0), val: { t: '3 656 Hz  −31.4 dB', y: 71 } }], { w: 400, px: 110 }))}
  ${kase('<b>A lane half in view.</b> The value stays in the part one sees. Lanes out of view are not read at all.', valued([{ l: SPEC.can, d: canBody(-1), h: 42, val: { t: '0x123  412.5 rpm', y: 0 } }, { l: with_(CUR, { h: 90 }), d: (w, h) => wave(w, 32, 18, 'blue', 23) + dot(110, wy(110, 32, 18, 23), 'blue'), val: { t: ' 1.684 A', y: 1 } }], { w: 400, px: 110, h: 24 + 42 + 52 }))}
  ${kase('<b>Time running down.</b> The same rule turned: beside the line where there is room, else in the lane’s head.', downValues())}
  </div>`;

// ---- a pinned card while the lanes move under it. dx: how far the item lies from its first place
const PIN = { pin: 1, m: 'orange', t: '0x123', rows: [['at', '0:03.400 120', '', { l: 1 }], ['lasts', '118', 'µs'], ['wheel_speed', '412.5', 'rpm'], ['torque', '−3.20', 'N·m']] };
function pinned(cap, x, o = {}) {
  const w = 300, hw = 160, cx = 246, cy = 124, to = o.edge ? hw : hw + x, ty = o.edge ? 45 : 54;
  const step = o.far ? 2 : 1, first = o.first ?? 395;
  const lanes = [{ l: SPEC.can, h: 42, d: o.body ?? (() => [[-150, '0x0A0', 44], [-94, '0x7E8', 56], [x - 28 - 0, '0x123', 56, 1], [x + 58, '0x0A0', 44], [x + 142, '0x7E8', 56]].map(([a, t, ww, hot], i) => box(i < 2 ? a + x : a, 13, ww, 16, 'orange', t, { hot })).join('')) }, { l: SPEC.state, h: 42, d: o.mode ?? (() => box(x - 220, 13, 160, 16, 'green', x > 60 ? 'idle' : '') + box(x - 58, 13, 500, 16, 'purple', x > 40 ? 'run' : '')) }, { l: with_(CUR, { h: 112 }), d: (ww, h) => wave(ww, 30, 18, 'blue', 23 / step, -x / 23) }];
  const lead = `<svg style="position:absolute;left:0;top:0;z-index:4" width="${hw + w}" height="222"><path d="M${to + (o.edge ? 10 : 0)} ${ty}L${cx} ${cy + 12}" stroke="var(--ink)" stroke-dasharray="3 2" fill="none"/>${o.edge ? `<path d="M${hw + 2} 45l9-6v12z" fill="var(--ink)"/>` : `<circle cx="${to}" cy="${ty}" r="2.500" fill="var(--ink)"/>`}</svg>` + (o.edge ? `<span class="val" style="left:${hw + 14}px;top:24px">0x123, 7 ms earlier</span>` : '');
  return kase(cap, scene({ w, hw, lanes, h: 262, ruler: RUL(100, i => `0:03.${String(first + i * 5 * (o.far ? 10 : 1)).padStart(3, '0')}`), extra: lead, cards: [{ at: `${cx},${cy}`, c: PIN }] }));
}
const pinSequence = () => `<div class="row pins" style="gap:20px;align-items:flex-start">
  ${pinned('<b>1. Pinned.</b> ' + key('P') + ' over an item. The card stays, and a thin line leads to its item.', 110)}
  ${pinned('<b>2. Scrolled a little.</b> The card has not moved. The line’s end went with the item.', 40, { first: 398 })}
  ${pinned('<b>3. The item is out of view.</b> The line ends at the edge on that side with an arrow. “Go to” brings the item back.', -90, { edge: 1, first: 408, body: () => box(30, 13, 44, 16, 'orange', '0x0A0') + box(112, 13, 56, 16, 'orange', '0x7E8') + box(210, 13, 44, 16, 'orange', '0x0A0'), mode: () => box(-10, 13, 330, 16, 'purple', '') + T(8, 25, 'run') })}
  ${pinned('<b>4. Zoomed out.</b> The item is a thin mark now. The line still ends on it, and the card reads the same.', 220, { far: 1, first: 300, body: w => { let g = ''; const r = rnd(4); for (let i = 4; i < w; i += 7) g += `<rect x="${i}" y="13" width="2" height="16" fill="var(--orange)" opacity="${.4 + r() * .4}"/>`; return g + '<rect x="219" y="11" width="3" height="20" fill="var(--ink)"/>'; }, mode: () => box(-10, 13, 222, 16, 'green', '') + T(8, 25, 'idle') + box(214, 13, 90, 16, 'purple', 'run') })}
  </div><p>Its values are those of its item and never change. It can be moved by its title. ${key('Esc')} or ✕ closes it. If the item itself leaves the recording, the card stays and says so.</p>`;

// ---- numbers: the same moments, one under the other. A moment is a line of text; {} marks what comes after the number
const F = '\u2007', film = (rows, cls) => `<div class="film ${cls}">${rows.map(r => `<div>${r}</div>`).join('')}</div>`;
const pair = (cap, before, after, why) => `<div class="case"><div class="cap">${cap}</div><div class="pair"><div><i>today</i>${film(before, 'bad')}</div><div><i>planned</i>${film(after, 'ok')}</div></div><p>${why}</p></div>`;
const next = t => `<span class="nx">${t}</span>`, un = t => `<span class="un">${t}</span>`;
const prefixPlot = () => { // a duration wandering around 1 ms, and the prefix each writer shows
  const v = i => 1 + .035 * Math.sin(i / 7) + .03 * Math.sin(i / 2.3) + (i > 150 ? (i - 150) * .0065 : 0), W = 860, X = i => 90 + i * 3.6, Y = a => 118 - (a - .8) * 170;
  let d = '', b = '', a = '', flips = 0, pm = null, held = 'µs', ah = 0, start = 0, s2 = 0; const seg = (y, x0, x1, t) => `<rect x="${X(x0)}" y="${y}" width="${Math.max(1, X(x1) - X(x0) - 1)}" height="16" fill="var(--${t === 'ms' ? 'blue' : 'orange'})" opacity=".45"/>` + (x1 - x0 > 7 ? T(X(x0) + 4, y + 12, t) : '');
  for (let i = 0; i <= 210; i++) {
    const y = v(i), m = y >= 1 ? 'ms' : 'µs'; d += `${i ? 'L' : 'M'}${X(i)} ${Y(y).toFixed(1)}`;
    if (pm && m !== pm) { b += seg(146, start, i, pm); start = i; flips++; } pm = m;
    if (held === 'µs' && y >= 1.2) { a += seg(172, s2, i, held); held = 'ms'; s2 = i; ah++; }
  }
  b += seg(146, start, 210, pm); a += seg(172, s2, 210, held);
  const h = (y, t, c) => `<path d="M90 ${Y(y)}H846" stroke="var(--${c})" stroke-dasharray="4 3"/>` + T(4, Y(y) + 4, t, 'ink3');
  return `<div class="scene" style="width:${W}px;height:200px"><svg width="${W}" height="200">${h(1.2, '1 200 µs', 'ink3')}${h(1, '1 000 µs', 'ink4')}${h(.8, '800 µs', 'ink3')}<path d="${d}" fill="none" stroke="var(--teal)" stroke-width="1.4"/>${T(4, 158, 'today', 'ink3')}${b}${T(4, 184, 'planned', 'ink3')}${a}</svg></div><p class="cap">The prefix flips ${flips} times today and changes ${ah === 1 ? 'once' : ah + ' times'} as planned. It goes to ms from 1 200 µs up, and back to µs under 800 µs.</p>`;
};
const row3 = r => `<tr>${r.map(c => `<td>${c}</td>`).join('')}</tr>`;
const fl = s => `<code>${s}</code>`;
const SURVEY = [
  ['<b>eventfull</b>', '', '', ''],
  ['Value at the cursor, lane scale', fl('series/scale.rs') + ' ' + fl('LaneDigits'), 'exact_units over the lane’s range', 'Good prefix and decimals. The sign and a tenth digit push, as the fixed width is off by default.'],
  ['Exact sample in a card', fl('series/cursor.rs') + ' ' + fl('value_text'), 'its own decimal writer', 'Decimals come and go with each sample: 1.2, 1.234, ~1.23.'],
  ['Decoded field, table cell', fl('decode/mod.rs') + ' ' + fl('float') + ', ' + fl('table/mod.rs'), 'exact_units per value, zeros cut', 'Prefix or power of ten per value: 4.00 mA, then −200 µA.'],
  ['Duration', fl('time_text.rs') + ' ' + fl('duration'), 'its own table of units', 'Flips between µs and ms at 1 000. Zeros are cut: 1 ms, then 1.01 ms.'],
  ['Distance, rate on the ruler', fl('ruler/text.rs') + ' ' + fl('fmt_dur') + ', ' + fl('fmt_hz'), 'two more tables of units', '“~” and “+” appear, cut zeros, unit per value.'],
  ['Heat map’s colour scale', fl('heatmap.rs') + ' ' + fl('level_range'), 'format!', 'Writes −0 for −0.3.'],
  ['Sample rate', fl('sheet.rs') + ' ' + fl('rate'), 'its own table of prefixes', 'Cut zeros. It seldom changes.'],
  ['Size', fl('card.rs') + ', ' + fl('overlay/mod.rs') + ', ' + fl('locations_ui/text.rs'), 'three writers', 'Rounded down, to the nearest, or three digits. One writes 1000.0 kB.'],
  ['Transport', fl('window/transport.rs'), 'width of the run’s length', 'Holds still. The model for the rest.'],
  ['Width button of the bottom bar', fl('window/width.rs'), 'width of its text', 'Each zoom step moves the four tools and the chip beside it.'],
  ['<b>Scopewright</b>', '', '', ''],
  ['Levels: peak, rms, held', fl('sw_audio_in_ui/recording.rs'), fl('words::signed'), 'No −0. From −9.8 to −10.1 the next two numbers move.'],
  ['Clock error, rate, residual', fl('recording.rs') + ' ' + fl('decimal') + ', ' + fl('millis_f'), 'format!', 'The sign and digits push the rest of the line.'],
  ['Take’s size', fl('sw_audio_in/take.rs') + ' ' + fl('size'), 'its own table of units', 'A fourth size writer. The width changes while recording.'],
  ['Spectrum’s readout', fl('sw_timeline_ui/spectrum/plot.rs'), 'format!', '998.0 Hz, then 1.002 kHz. Level and sign shift with it.'],
  ['Item rate of a stream', fl('sw_tree_ui/stream.rs'), 'format!', '9.9/s, then 10.2/s: the lost count moves.'],
  ['Share of memory', fl('sw_session_ui/keep/ram.rs'), 'format!', '9%, then 10%: bottom bar items move.'],
  ['Fields of an item', fl('sw_describe/lib.rs') + ' ' + fl('FieldValue'), 'shortest decimal', '0.1, then 0.30000000000000004: no digits are set.'],
  ['<b>vhrd_egui</b>', '', '', ''],
  ['Tiles, chips, bars', fl('ve_dash') + ' ' + fl('steady_width'), 'the caller’s text', 'Keeps the widest seen, so it still grows once, and a sign moves the digits inside.'],
];
const PAGES_VALUES = {
  numbers: () => `<h1>Numbers</h1><p>A number that changes must not move: not its digits, not its unit, not what stands beside it. Each picture shows the same readout at moments one after the other, today’s text and the planned text.</p>
  <div class="grid" style="grid-template-columns:repeat(3,560px);gap:24px 22px">
  ${pair('<b>Crossing 0.</b> A current falls through 0.', [`12.0 mA${next('peak 1.28 A')}`, `4.00 mA${next('peak 1.28 A')}`, `−200 µA${next('peak 1.28 A')}`, `0.00 A${next('peak 1.28 A')}`, `−12.0 mA${next('peak 1.28 A')}`], [`${F}0.012 A${next('peak 1.284 A')}`, `${F}0.004 A${next('peak 1.284 A')}`, `${F}0.000 A${next('peak 1.284 A')}`, `${F}0.000 A${next('peak 1.284 A')}`, `−0.012 A${next('peak 1.284 A')}`], 'The lane’s range is ±2 A, so its prefix is A with three decimals. The sign has its own place. −0.0002 is written 0.000, without a sign.')}
  ${pair('<b>From 999 µs to 1.000 ms, in a lane.</b> The lane’s range sets the prefix.', [`998 µs${next('open')}`, `999 µs${next('open')}`, `1 ms${next('open')}`, `999 µs${next('open')}`, `1.01 ms${next('open')}`], [`0.998 ms${next('open')}`, `0.999 ms${next('open')}`, `1.000 ms${next('open')}`, `0.999 ms${next('open')}`, `1.005 ms${next('open')}`], 'The lane goes up to 2 ms, so every value is in ms. One step is always the last digit.')}
  ${pair('<b>The same without a range.</b> A single live duration, as in the bottom bar.', [`998 µs${next('8 items')}`, `1 ms${next('8 items')}`, `999 µs${next('8 items')}`, `1.2 ms${next('8 items')}`, `1.31 ms${next('8 items')}`], [`${F}\u2008998 µs${next('8 items')}`, `1 001 µs${next('8 items')}`, `${F}\u2008999 µs${next('8 items')}`, `1.200 ms${next('8 items')}`, `1.312 ms${next('8 items')}`], 'The prefix changes with a margin of a fifth, so it changes once and not at each crossing.')}
  ${pair('<b>Three levels in a row.</b> Peak, rms and held of an audio input.', [`−9.8 −18.2 −6.1`, `−10.1 −18.4 −6.1`, `−9.9 −9.7 −6.1`, `−100.0 −120.0 −6.1`, `0.0 −3.0 0.0`], [`${F}${F}−9.8${F}${F}−18.2${F}${F}${F}−6.1`, `${F}−10.1${F}${F}−18.4${F}${F}${F}−6.1`, `${F}${F}−9.9${F}${F}${F}−9.7${F}${F}${F}−6.1`, `−100.0${F}−120.0${F}${F}${F}−6.1`, `${F}${F}${F}0.0${F}${F}${F}−3.0${F}${F}${F}${F}0.0`], 'Three integer digits and one decimal, because the range is −120 to 0 dB. Each column stays under its name.')}
  ${pair('<b>The spectrum’s readout.</b> The pointer moves over 1 kHz.', ['991.0 Hz, −31.4 dBFS', '998.0 Hz, −9.8 dBFS', '1.002 kHz, −8.7 dBFS', '1.013 kHz, −10.2 dBFS'], [`${F}0.991 kHz${F}${F}−31.4 dBFS`, `${F}0.998 kHz${F}${F}${F}−9.8 dBFS`, `${F}1.002 kHz${F}${F}${F}−8.7 dBFS`, `${F}1.013 kHz${F}${F}−10.2 dBFS`], 'The axis ends at 24 kHz, so the readout is in kHz. Frequency and level each have their own place.')}
  ${pair('<b>No value.</b> The pointer leaves the recorded stretch and comes back.', [`1.284 A${next('0x123')}`, `${next('0x123')}`, `NaN A${next('0x123')}`, `−1.284 A${next('0x123')}`], [`${F}1.284 A${next('0x123')}`, `${F}${F}${F}${F}${F}– A${next('0x123')}`, `${F}${F}${F}${F}${F}– A${next('0x123')}`, `−1.284 A${next('0x123')}`], 'A dash at the last digit’s place, in the number’s width. The unit stays. The reason stands beside it or in the card.')}
  </div>
  <h2>A prefix with a margin</h2>${prefixPlot()}
  <h2>Rules</h2><div class="row" style="gap:30px;align-items:flex-start"><table style="width:900px"><tr><th>What</th><th>Live readout: steady first</th><th>Still card: exact first</th></tr>
  ${[['Where', 'heads, ruler, value labels, transport, bottom bar, panels', 'a card on one item, a pinned card, a table cell, a copy'],
    ['Decimals', 'set per field, from the lane’s range and the digits asked for', 'as many as the value has, at most what its source can tell apart'],
    ['Prefix', 'one for the lane or the field', 'the lane’s; without a lane, the value’s own'],
    ['Change of prefix', 'up from 1 200, down under 0.8 of the larger unit', 'never: the value does not change'],
    ['Width', 'place for the sign and for the range’s integer digits', 'none kept, only rows aligned on the decimal mark'],
    ['Range grows', 'the width grows at once, and shrinks when the range is set anew', 'does not apply'],
    ['Zero', '0 with the field’s decimals; never −0', 'the same'],
    ['No value', 'a dash in the number’s width, the unit stays', 'the reason in words'],
    ['Cut value', 'no “~”: the digits already say how fine it is', '“~” before a value that was rounded'],
    ['Updates', 'at most 4 a second while nothing is dragged', 'does not apply']].map(row3).join('')}</table></div>
  <h2>One code path</h2><p>Every quantity goes through ${fl('exact_units::format')}. It is the only crate all three can use: eventfull and Scopewright have it already, vhrd_egui can take it and cannot take eventfull.</p>
  <div class="row" style="gap:30px;align-items:flex-start"><table style="width:900px"><tr><th>Needed</th><th>In ${fl('exact_units::format')}</th></tr>
  ${[['A place for the sign, integer digits padded', `there: ${fl('width')}`], ['One prefix, decimals and width for a range', `there: ${fl('over')}, ${fl('over_step')}`], ['No sign on a value rounding to 0, a real minus', `there: always, ${fl('Minus::Sign')}`], ['Number and unit apart, for columns and axes', `there: ${fl('number')}, ${fl('unit')}`], ['No unit; units a person reads', `there: ${fl('NoUnit')}, ${fl('readable')}`],
    ['Margin on a change of prefix', '<b>missing</b>: a format that takes the one before it and keeps its prefix inside the margin'], ['Width that only grows with a live range', '<b>missing</b>: with the margin, in the same step'], ['No value as a dash in the same width', '<b>missing</b>: NaN is written “NaN”, narrower'], ['A unit’s place, so “s” is as wide as “ms”', '<b>missing</b>: only the number is padded'], ['A thin space between thousands', '<b>missing</b>: eventfull and Scopewright each have their own']].map(row3).join('')}</table>
  <table style="width:900px"><tr><th>Piece</th><th>Where</th></tr>
  ${[['A field: unit, digits, range, live or still; it remembers its prefix and width', `${fl('exact_units::format')}, new ${fl('Field')}`], ['A field on screen: number at the right, unit in its place, the dash', `vhrd_egui ${fl('ve_dash')}: a readout, used by its tiles and chips`], ['A lane’s field, log axes, what a source can tell apart', `eventfull ${fl('LaneDigits')}, over ${fl('Field')}`], ['Clock times and dates', `eventfull ${fl('time_text.rs')}: they are no quantities. Durations go through ${fl('Field')}`], ['Unit and digits of an item’s fields', `Scopewright ${fl('sw_describe')}: the describer gives them, ${fl('Field')} writes them`], ['Text that is no number', `${fl('steady_width')}, as today`]].map(row3).join('')}</table></div>
  <h2>Every place that writes a number</h2><table style="width:1720px"><tr><th>What</th><th>Where</th><th>Written by</th><th>How it jumps</th></tr>${SURVEY.map(r => r[1] ? row3(r) : `<tr><td colspan="4">${r[0]}</td></tr>`).join('')}</table>`,
};
