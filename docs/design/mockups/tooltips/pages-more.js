// The pages about no data, dense lanes, heads, the ruler, placement and time, today, and the index. Data and names are made up.
const CUR = H('series', 'supply', { colour: 'blue', facts: '20 kHz', axis: [[0, '2 A'], [1, '0']], h: 62 });
const with_ = (l, o) => ({ ...l, ...o });
const spec0 = (x, y) => Math.exp(-(((y - .55 - .2 * Math.sin(x / 60)) / .09) ** 2)) * .95 + .1 + .1 * Math.sin(x * 7.3 + y * 91) ** 2;
const HEATL = H('heat', 'vibration', { facts: 'FFT 1024', axis: [[.06, '8 kHz'], [.95, '0']], h: 84 });
const clip = (x, w, h, g) => `<svg x="${x}" y="0" width="${w}" height="${h}">${g}</svg>`;
const three = '3,560px', G3 = `class="grid" style="grid-template-columns:repeat(${three});gap:20px 22px"`;
const E_ = (cap, l, d, px, c, o = {}) => kase(cap, scene({ px, w: 370, hw: 190, lanes: [{ l, d }], c, ...o }).replace(/computing 25 %/g, 'computing'));

// ---- one session, for the big pictures. t: the pointer's x; rows: which lanes
const SES = {
  can: { l: with_(SPEC.can, { h: 42 }), d: () => [[14, '0x0A0', 46], [110, '0x7E8', 56], [204, '0x0A0', 46], [300, '0x123', 60], [394, '0x0A0', 46], [470, '0x7E8', 56], [584, '0x0A0', 46], [690, '0x123', 60]].map(([x, t, w]) => box(x, 13, w, 16, 'orange', t, { hot: x === 300 })).join('') },
  i2c: { l: SPEC.i2c, d: () => box(40, 13, 90, 16, 'green', '0x68 W 75') + box(260, 13, 90, 16, 'green', '0x68 R 71') + box(560, 13, 90, 16, 'green', '0x68 W 6B') },
  mode: { l: SPEC.state, d: () => box(2, 12, 226, 18, 'green', 'idle') + box(230, 12, 430, 18, 'purple', 'run') + box(662, 12, 110, 18, 'verm', 'fault') },
  cur: { l: CUR, d: (w, h) => wave(w, h / 2, 19, 'blue', 33) + dot(320, wy(320, h / 2, 19, 33), 'blue') },
  spec: { l: HEATL, d: (w, h) => cells(w, h, spec0) },
  phase: { l: H('series', 'phase', { colour: 'blue', facts: '20 kHz', axis: [[0, '15 A'], [1, '-15']], h: 62 }), d: (w, h) => [['blue', 0], ['violet', 2.1], ['green', 4.2]].map(([c, p]) => wave(w, h / 2, 20, c, 21, p) + dot(320, wy(320, h / 2, 20, 21, p), c)).join('') },
};
const RT = RUL(100, i => `0:03.${395 + i * 2}`);
const session0 = (o, keys = ['can', 'i2c', 'mode', 'cur', 'spec', 'phase']) => scene({ w: 780, hw: 160, ruler: RT, px: 320, lanes: keys.map(k => SES[k]), h: 24 + keys.reduce((a, k) => a + SES[k].l.h, 0), ...o });
const TAGS = [['can', '0x123  wheel_speed 412.5 rpm', 28], ['i2c', '0x68 R 71', 28], ['mode', 'run', 28], ['cur', '1.284 A', 6], ['spec', '3 656 Hz  −31.4 dB', 8], ['phase', 'u 8.41  v −11.96  w 3.55 A', 6]];
const topOf = (keys, k) => 24 + keys.slice(0, keys.indexOf(k)).reduce((a, x) => a + SES[x].l.h, 0);
const KEYS = ['can', 'i2c', 'mode', 'cur', 'spec', 'phase'];
const tags = () => TAGS.map(([k, t, dy]) => `<span class="tag" style="left:${160 + 320 + 12}px;top:${topOf(KEYS, k) + dy}px">${esc(t)}</span>`).join('') + `<span class="tag" style="left:${160 + 326}px;top:4px;background:var(--ink);color:var(--bg)">0:03.401 400</span>`;
const rulerTag = (x, t, c = '') => `<span class="tag" style="left:${x}px;top:4px;${c || 'background:var(--ink);color:var(--bg)'}">${t}</span>`;
const ALLROWS = [['can0', '0x123, 8 B', '', { l: 1, c: 'orange' }], ['i2c1', '0x68 R 71', '', { l: 1, c: 'green' }], ['mode', 'run', '', { l: 1, c: 'purple' }], ['supply', '1.284', 'A', { c: 'blue' }], ['vibration', '3 656 Hz, −31.4 dB', '', { l: 1, c: 'mag' }], ['phase u', '8.41', 'A', { c: 'blue' }], ['phase v', '−11.96', 'A', { c: 'violet' }], ['phase w', '3.55', 'A', { c: 'green' }]];

const small = o => scene({ w: 400, hw: 160, px: 130, ...o });
const best = '<span class="pick">recommended</span>';
const variants = (n, q, list) => `<h2 class="q"><b>Q${n}</b>${q}</h2><div class="v3">${list.map(([t, pic, why]) => `<div style="width:560px"><h3>${t}</h3>${pic}<p>${why}</p></div>`).join('')}</div>`;
const DENSE = (w, h) => { let g = ''; const r = rnd(11); for (let x = 4; x < w - 4; x += 3) if (Math.sin((x + 60) / 31) > -.55) g += `<rect x="${x}" y="13" width="2" height="16" fill="var(--${r() > .8 ? 'verm' : 'orange'})" opacity="${.45 + r() * .5}"/>`; return g + T(172, 11, '×38', 'ink2'); };
const kinds = rows => `<div class="g" style="grid-template-columns:auto auto auto">${rows.map(([n, c, k, b]) => `<span class="n"><b class="sq" style="background:var(--${c})"></b>${n}</span><span class="x">${k}</span><span class="u"><b class="bar" style="width:${b}px;background:var(--${c})"></b></span>`).join('')}</div>`;
const denseCard = { m: 'orange', t: '38 frames', v: '3 ids', tm: ['0:03.398 … 0:03.412', '14 ms'], html: kinds([['0x0A0', 'orange', '24', 60], ['0x123', 'orange', '12', 30], ['0x7E8, refused', 'verm', '2', 5]]) + `<div class="dl" style="margin-top:4px"><i>nearest</i> 0:03.400 120 0x123</div>`, f: 'the list; double-click zooms in' };

const PAGES_MORE = {
  index: () => {
    const base = { lanes: [{ l: SPEC.can, d: canBody(1), h: 42 }, { l: SPEC.uart, d: () => box(20, 13, 90, 16, 'violet', 'T=21.4') + box(220, 13, 90, 16, 'violet', 'H=48'), h: 42 }], px: 116, line: true };
    const full = { ...canCard, f: null, rows: [['at', '0:03.400 120', '', { l: 1 }], ['lasts', '118', 'µs'], ['after cursor', '1.204', 'ms'], 'Signals', ...canCard.rows.slice(0, 2), ['counter', '14', ''], 'Frame', ['format', 'standard, FD', '', { l: 1 }], ['data', X8, '', { l: 1 }]] };
    const V = o => small({ ...base, h: 330, ...o });
    const tall = o => small({ h: 250, px: 116, lanes: [{ l: SPEC.can, d: canBody(1), h: 42 }, { l: with_(CUR, { h: 62 }), d: (w, h) => wave(w, h / 2, 18, 'blue', 23) + dot(116, wy(116, h / 2, 18, 23), 'blue') }, { l: SPEC.state, d: () => box(2, 12, 86, 18, 'green', 'idle') + box(90, 12, 300, 18, 'purple', 'run'), h: 42 }], ...o });
    const time = (dl, tm, rows) => flat({ ...canCard, tm, dl, rows: rows ?? canCard.rows.slice(0, 2), f: canCard.f });
    return `<h1>Tooltips over lanes, heads and the ruler</h1><p>One card for everything on the timeline. Resting on something shows at most eight short lines beside the pointer. A key pins the card with all its fields. Another key reads every lane at one time. The five questions are below; the other pages draw every case.</p>
    <div class="row" style="gap:26px"><div class="case"><div class="cap"><b>Resting on an item.</b> The card lies under its lane, beside the pointer’s column.</div>${session0({ on: 0, c: canCard, extra: rulerTag(486, '0:03.401 400') })}</div>
    <div class="case"><div class="cap"><b>After ${key('V')}.</b> Every lane writes its value at the pointer’s time.</div>${session0({ on: 3, extra: tags() })}</div></div>
    ${variants(261, 'How does one see all the fields?', [
      [`A · A key pins it ${best}`, V({ c: { pin: 1, ...full, tm: null, dl: null } }), `${key('P')} pins the card with all fields. It stays, it can be moved and its text copied. The quick card never grows by itself.`],
      ['B · A longer rest', V({ c: { ...full, tm: null, dl: null, k: 'rest', f: '0.8 s opened this; it closes with the pointer' } }), 'The card grows after 0.8 s. No key to learn, but it covers more lanes while one still reads.'],
      ['C · All at once, as today', V({ c: { ...full, tm: null, dl: null } }), 'Nothing to learn. Every rest covers a third of the window.']])}
    ${variants(262, 'Where does the card lie?', [
      [`A · Under its lane, beside the pointer’s column ${best}`, tall({ c: canCard }), 'The lane it describes stays free, and so does the pointer’s time in every lane.'],
      ['B · Beside the pointer, as today', tall({ cards: [{ c: canCard, x: 0, a: 0, b: 0, at: '288,34' }] }), 'Closest to the eye. It covers what comes next in the same lane.'],
      ['C · In a fixed corner', tall({ cards: [{ c: canCard, x: 0, a: 0, b: 0, at: '291,100' }] }), 'Never moves, so it is calm. The eye travels, and that corner’s lanes are always covered.']])}
    ${variants(263, 'How are several lanes read at one time?', [
      [`A · A value on each lane, after ${key('V')} ${best}`, tall({ on: 1, noptr: 0, extra: [[0, 28, '0x123 412.5 rpm', 12], [0, 46, '1.284 A', 12], [0, 132, 'run', 12]].map(([, y, t, dx]) => `<span class="tag" style="left:${160 + 116 + dx}px;top:${y}px">${t}</span>`).join('') }), 'Each value stands beside its own line. It covers a little of every lane, only while on.'],
      ['B · One card with a row per lane', tall({ on: 1, c: { m: { icon: 'layers' }, t: '3 lanes', tm: ['0:03.401 400'], dl: [['+2.484 ms', 'cursor']], rows: [ALLROWS[0], ALLROWS[3], ALLROWS[2]] } }), 'Easy to compare and to copy. With twenty lanes it is taller than the window.'],
      ['C · In the heads, in place of the scale', tall({ on: 1, extra: [[24, '0x123'], [66, '1.284 A'], [118, 'run']].map(([y, t]) => `<span class="tag" style="right:${400 + 6}px;top:${y}px;background:var(--ink);color:var(--bg)">${t}</span>`).join('') }), 'Covers no data. The scale is hidden, 46 px fit about six digits, and the eye travels to the left edge.']])}
    ${variants(264, 'How is time written in the quick card?', [
      [`A · Two lines ${best}`, time(canCard.dl, canCard.tm), 'When and how long, then how far from the cursor and from the last one like it. Always in the same place.'],
      ['B · A named row each', time(null, null, [['at', '0:03.400 120', '', { l: 1 }], ['lasts', '118', 'µs'], ['after cursor', '1.204', 'ms'], ['after last', '10.002', 'ms'], ...canCard.rows.slice(0, 2)]), 'Clearest to a new user. Four rows of time stand before the data. The pinned card has this form anyway.'],
      ['C · Only the distance', time([['+1.204 ms', 'cursor'], ['+10.002 ms', 'last 0x123']], null), 'Shortest. The ruler shows the pointer’s time, not the item’s start, so that must be asked for.']])}
    ${variants(265, 'What does a group too dense to tell apart show?', [
      [`A · Counts by kind, and the nearest one ${best}`, small({ px: 130, lanes: [{ l: SPEC.can, d: DENSE, h: 42 }], c: denseCard }), 'Answers what is in there. The refused two are visible among 38.'],
      ['B · A list of the nearest, as today', small({ px: 130, lanes: [{ l: SPEC.can, d: DENSE, h: 42 }], c: { m: 'orange', t: '38 frames', tm: ['0:03.398 … 0:03.412', '14 ms'], rows: ['0x0A0', '0x123', '0x0A0', '0x0A0', '0x7E8', '0x0A0'].map((t, i) => [`0:03.${400 + i} 1${i}0`, t, '', { l: 1 }]), f: '15 before, 17 after' } }), 'Exact times. Long, and it does not say what the other 32 are.'],
      ['C · A lens', small({ px: 130, lanes: [{ l: SPEC.can, d: DENSE, h: 42 }], c: { m: 'orange', t: '38 frames', tm: ['0:03.398 … 0:03.412', '14 ms'], html: `<svg width="290" height="46" style="margin-top:6px;border:1px solid var(--line);display:block">${box(4, 14, 60, 18, 'orange', '0x0A0')}${box(76, 14, 60, 18, 'orange', '0x123', { hot: 1 })}${box(150, 14, 56, 18, 'orange', '0x0A0')}${box(214, 14, 70, 18, 'verm', '0x7E8')}</svg>`, f: 'double-click zooms in' } }), 'Shows the order and the gaps. It moves fast under the pointer, and it is one more thing to draw.']])}`;
  },

  empty: () => {
    const live = { k: 'live' };
    return `<h1>No data under the pointer</h1><p>An empty stretch always says why, in the state words the head’s light uses, and what would change it. The card has the state’s light in place of a colour. A value from elsewhere is never shown as if it were here.</p>
  <div ${G3}>
  ${E_('<b>Not recording.</b> The track was off. Since when, until when, and why.', with_(CUR, { state: live }), (w, h) => clip(0, 96, h, wave(w, h / 2, 16, 'blue', 23)) + `<rect x="96" width="190" height="${h}" fill="var(--stripe)"/>` + clip(286, 120, h, wave(120, h / 2, 16, 'blue', 23)) + T(106, 35, 'not recorded', 'ink3'), 190, { m: { led: { k: 'nodata' } }, t: 'Not recorded', tm: ['0:02.100 … 0:03.980', '1.880 s'], why: 'Recording was stopped by hand. The value before was 1.302 A.', f: 'go to either end' })}
  ${E_('<b>Nothing happened.</b> The track was recording. This is an answer, not a fault.', SPEC.uart, () => box(10, 13, 80, 16, 'violet', 'READY') + box(320, 13, 70, 16, 'violet', 'T=21.4'), 190, { m: { icon: 'events', c: 'violet' }, t: 'No line here', tm: ['0:03.402 100'], dl: [['1.2 ms', 'after READY'], ['0.9 ms', 'before T=21.4']], why: 'The track was recording.' })}
  ${E_('<b>Still computing.</b> How far, at what speed, and how long it will take.', with_(HEATL, { facts: '', state: { k: 'computing', p: .62 } }), (w, h) => clip(0, 190, h, cells(190, h, spec0)) + `<rect x="190" width="210" height="${h}" fill="var(--stripe)"/>`, 260, { m: { led: { k: 'computing', p: .62 } }, t: 'Computing', v: '62 %', why: 'Reaches this point in about 8 s.', rows: [['done', '1 240 of 2 000', 's']], f: 'settings, stop' })}
  ${E_('<b>Computing, no known end.</b> It says so and shows no number.', with_(CUR, { name: 'speed.lp', colour: 'green', facts: '', axis: [[0, '600'], [1, '0']], state: { k: 'computing', p: .25 } }), (w, h) => clip(0, 120, h, wave(w, h / 2, 16, 'green', 31)) + `<rect x="120" width="280" height="${h}" fill="var(--stripe)"/>`, 210, { m: { led: { k: 'computing', p: .25 } }, t: 'Computing', why: 'How far is not known. Results so far end at 0:03.398.', f: 'its input, stop' })}
  ${E_('<b>Failed.</b> The reason in one sentence, then what to do.', with_(HEATL, { facts: '', state: { k: 'failed' } }), (w, h) => hatch(0, w, h), 210, { m: { led: { k: 'failed' } }, t: 'Failed', vc: 'error', why: 'The disk was full after 0:02.900.', rows: [['needed', '1.4', 'GB'], ['free', '0.2', 'GB']], f: 'full message, run again' })}
  ${E_('<b>Stale.</b> There is a value. The card shows it and says that its input moved on.', with_(CUR, { name: 'speed.lp', colour: 'green', facts: '50 Hz', axis: [[0, '600'], [1, '0']], state: { k: 'stale' } }), (w, h) => wave(w, h / 2, 16, 'green', 31), 130, { m: { led: { k: 'stale' } }, t: 'speed.lp', v: '408 rpm', tm: ['0:03.400'], why: 'Stale: speed changed since this was computed.', f: 'what changed, run again' })}
  ${E_('<b>Before the project.</b> The distance to its start.', CUR, (w, h) => `<rect width="150" height="${h}" fill="var(--surface)"/><path d="M150 0l4 6-4 6 4 6-4 6 4 6-4 6 4 6-4 6 4 6-4 6v6" fill="none" stroke="var(--ink4)"/>` + clip(154, 250, h, wave(250, h / 2, 16, 'blue', 23)), 70, { m: { icon: 'clock' }, t: 'Before the project', tm: ['−0:00.412'], why: 'It starts at 0:00.000, on 21 Dec 2026 at 14:02:11.', k: 'Home', f: 'fits the whole project' })}
  ${E_('<b>After now, while recording.</b> After a finished project the card names its end.', with_(CUR, { state: live }), (w, h) => clip(0, 200, h, wave(200, h / 2, 16, 'blue', 23)) + `<path d="M200 0v${h}" stroke="var(--led-good)"/><rect x="201" width="199" height="${h}" fill="var(--surface)"/>`, 290, { m: { led: live }, t: 'Not yet', tm: ['0:03.912'], why: 'Now is 0:03.500. Data will come here in 0.4 s.' })}
  ${E_('<b>Missing source.</b> Which file, where it was, and what brings it back.', H('events', 'bench.rx', { colour: 'violet', facts: '', state: { k: 'missing' }, h: 42 }), (w, h) => hatch(0, w, h, 'led-crit', -1), 210, { m: { led: { k: 'missing' } }, t: 'Source missing', rows: [['project', 'bench-2026-12-20', '', { l: 1 }], ['was on', 'drive LAB-3, not connected', '', { l: 1 }]], why: 'Its items show again when the drive is back.', f: 'look for it, full path' })}
  ${E_('<b>Dropped, pruned, damaged.</b> The three lost-data cases differ in their first word.', CUR, (w, h) => hatch(0, 180, h) + clip(180, 220, h, wave(220, h / 2, 16, 'blue', 23)), 60, { m: { led: { k: 'stale' } }, t: 'Dropped', tm: ['until 0:03.399'], why: 'The oldest data was dropped to stay within the memory limit.', rows: [['limit', '512', 'MB']], f: 'when it was dropped, the setting' })}
  ${E_('<b>Not read yet.</b> Only after 300 ms without data, so a fast disk never shows it.', CUR, (w, h) => `<rect width="${w}" height="${h}" fill="var(--stripe)"/>`, 150, { m: { icon: 'clock' }, t: 'Reading', tm: ['0:03.400'], why: 'This stretch is being read from the disk.' })}
  ${E_('<b>An expected lane.</b> Its track is known but has never had data.', with_(CUR, { name: 'plug', facts: '', axis: null, state: { k: 'nodata' }, h: 42 }), () => T(12, 25, 'no data yet', 'ink4'), 180, { m: { led: { k: 'nodata' } }, t: 'No data yet', why: 'Starts when the device sends its first sample.', rows: [['from', 'power meter, port 2', '', { l: 1 }]] })}
  </div>`;
  },

  dense: () => `<h1>Dense, overlapping and linked items</h1><p>The card says how many items lie under the pointer before it says anything about one of them.</p>
  <div ${G3}>
  ${E_('<b>Many kinds.</b> Counts by kind, most first, errors always kept. Then the nearest item.', SPEC.can, DENSE, 130, denseCard)}
  ${E_('<b>One kind.</b> No list of one row: count, rate, and the gap between them.', H('events', 'encoder.edge', { colour: 'teal', facts: 'edges', h: 42 }), w => { let g = ''; for (let x = 4; x < w; x += 3) g += `<path d="M${x} 13v16" stroke="var(--teal)" opacity=".7"/>`; return g; }, 130, { m: 'teal', t: '412 edges', v: '29.4 kHz', tm: ['0:03.398 … 0:03.412', '14 ms'], rows: [['gap, least', '31.2', 'µs'], ['mean', '34.0', 'µs'], ['most', '88.5', 'µs']], f: 'list, where the longest gap is' })}
  ${E_('<b>Items with a level.</b> The strongest replaces the nearest.', H('events', 'bursts', { colour: 'olive', facts: 'over −40 dB', h: 42 }), w => { let g = ''; const r = rnd(3); for (let x = 4; x < w; x += 4) { const a = 3 + r() * 9; g += `<rect x="${x}" y="${21 - a}" width="3" height="${2 * a}" fill="var(--olive)" opacity=".7"/>`; } return g; }, 130, { m: 'olive', t: '17 bursts', tm: ['0:03.1 … 0:03.7', '0.6 s'], rows: [['strongest', '−8.1', 'dB'], ['weakest', '−38.8', 'dB']], f: 'list; double-click zooms in' })}
  ${kase('<b>Rows that overlap.</b> The top one under the pointer leads. The others are one line.', scene({ px: 150, py: 24, lanes: [{ l: H('events', 'tasks', { colour: 'sky', facts: '3 at once', h: 62 }), d: () => box(20, 3, 200, 17, 'sky', 'read sensor') + box(90, 22, 190, 17, 'purple', 'filter', { hot: 1 }) + box(130, 41, 90, 17, 'green', 'log') }], c: { m: 'purple', t: 'filter', v: '2 of 3', tm: ['0:03.396 200', '7.1 ms'], dl: [['−2.7 ms', 'cursor']], rows: [['also here', 'read sensor, log', '', { l: 1 }]], f: 'all three with their times' } }))}
  ${kase('<b>Nested items.</b> The path down to the one under the pointer, its own time and its share.', scene({ px: 170, py: 44, lanes: [{ l: H('events', 'calls', { colour: 'orange', facts: 'nested', h: 62 }), d: () => box(20, 3, 340, 17, 'orange', 'control_loop') + box(60, 22, 200, 17, 'orange', 'read_adc') + box(110, 41, 110, 17, 'orange', 'dma_wait', { hot: 1 }) }], c: { m: 'orange', t: 'dma_wait', v: '3rd level', tm: ['0:03.400 120', '18.2 µs'], dl: [['+1.204 ms', 'cursor']], rows: [['in', 'control_loop › read_adc', '', { l: 1 }], ['share', '34.1', '%']], f: 'every level with its time' } }))}
  ${kase('<b>An arrow.</b> The pointer on an arrow names both ends and the time between them.', scene({ px: 175, py: 28, line: false, lanes: [{ l: H('events', 'requests', { colour: 'blue', facts: 'rpc', h: 42 }), d: () => box(60, 13, 74, 16, 'blue', 'read 12') }, { l: H('events', 'replies', { colour: 'green', facts: 'rpc', h: 42 }), d: () => box(230, 13, 74, 16, 'green', 'ok 12') }], extra: `<svg style="position:absolute;left:160px;top:0;z-index:2" width="400" height="84"><path d="M134 21C190 21 170 63 226 63" fill="none" stroke="var(--ink)" stroke-width="2"/><path d="M223 59l7 4-7 4z" fill="var(--ink)"/></svg>`, cards: [{ at: '347,88', c: { m: { icon: 'sync' }, t: 'answers', v: '1.310 ms', rows: [['from', 'read 12', '', { l: 1, c: 'blue' }], ['to', 'ok 12', '', { l: 1, c: 'green' }]], f: 'go to either end' } }] }))}
  </div>
  <h2>The list, pinned</h2><p>${key('P')} on a group opens the list. Every item can be reached; none is only counted. A click on a row goes to it.</p>
  ${flat({ pin: 1, m: 'orange', t: '38 frames', html: `<div class="g" style="grid-template-columns:auto auto auto auto;column-gap:18px">${[['start', 'after last', 'id', 'data'], ['0:03.398 412', '', '0x0A0', '00 14'], ['0:03.398 920', '+0.508 ms', '0x0A0', '00 15'], ['0:03.400 120', '+1.200 ms', '0x123', '01 A2 FF 10 …'], ['0:03.400 655', '+0.535 ms', '0x0A0', '00 16'], ['0:03.401 002', '+0.347 ms', '0x7E8', 'refused']].map((r, i) => r.map((t, j) => i ? `<span class="x l" ${t === 'refused' ? 'style="color:var(--error)"' : ''}>${t}</span>` : `<span class="n">${t}</span>`).join('')).join('')}</div>`, f: 'scroll for the other 33', k: 'wheel' })}`,

  heads: () => {
    const hd = (l, o, cx, cy, c, cap, w = 232, H_ = 150) => kase(cap, `<div class="scene" data-fixed style="width:560px;height:${H_}px"><div style="position:absolute;left:0;top:0">${o.strip ? head('s', l, { w, h: l.h }) : head('a', l, { w, h: l.h, hover: o.hover })}</div>${pointer(cx, cy)}${card(c, `data-at="${w + 6},4"`)}</div>`);
    const snd = with_(L.can, { depth: 0, name: 'powertrain.can0.frames', facts: 'CAN · 500 kbit/s · FD 2 Mbit/s · 3 611 frames', h: 62 });
    const gearL = with_(L.phase, { depth: 0 });
    const btn = (t, ks, off) => flat({ t, v: ks, why: off });
    return `<h1>Heads</h1><p>A head’s card lies in the lanes, beside the head, so no head is covered. It opens after 500 ms, then follows the pointer from part to part at once. One card per part under the pointer: the name, the light, the facts, a control, the scale.</p>
  <div ${G3}>
  ${hd(snd, {}, 90, 8, { m: { icon: 'events', c: 'orange' }, t: 'powertrain.can0.frames', tm: ['CAN frames'], rows: [['from', 'adapter A, channel 0', '', { l: 1 }], ['in view', '749 of 3 611', 'frames'], ['last', '0:03.500 114', '', { l: 1 }]], k: 'i', f: 'where it comes from' }, '<b>A cut name.</b> The full name, then what the track is.')}
  ${hd(snd, {}, 90, 28, { t: 'CAN', rows: [['speed', '500', 'kbit/s'], ['data phase', '2', 'Mbit/s'], ['frames', '3 611', '']] }, '<b>The facts line.</b> Each fact with its name, uncut. The host gives the pairs.')}
  ${hd(with_(L.sound, { name: 'motor.sound' }), {}, 172, 14, { m: { led: { k: 'live' } }, t: 'Live', why: 'Being recorded for 3 min 12 s.', rows: [['behind', '18', 'ms'], ['lost', '0', 'samples']] }, '<b>The light, live.</b> The word, then what one would ask next.')}
  ${hd(with_(L.spec, { h: 84 }), {}, 172, 14, { m: { led: { k: 'computing', p: .62 } }, t: 'Computing', v: '62 %', why: 'About 8 s left.', rows: [['input', 'motor.sound', '', { l: 1 }]] }, '<b>The light, computing.</b>')}
  ${hd(with_(L.rate, { h: 62 }), {}, 172, 14, { m: { led: { k: 'stale' } }, t: 'Stale', why: 'rx changed 2 min ago, after this was computed.', k: 'click', f: 'computes it again' }, '<b>The light, stale.</b> The way out is part of the card.')}
  ${hd(with_(L.unsaved, { h: 42 }), {}, 172, 14, { m: { led: { k: 'unsaved' } }, t: 'Not saved', why: 'Kept in memory only, 1.2 MB. Closing the project loses it.', k: 'click', f: 'saves or discards it' }, '<b>The light, not saved.</b>')}
  ${hd(gearL, { hover: 1 }, 158, 14, { t: 'What this lane shows', why: 'Track, source, clock, settings and sizes.' }, '<b>A button.</b> Its name in the menu’s words, and its key where it has one.')}
  ${hd(gearL, {}, 40, 28, { m: 'blue', t: 'u', v: 'shown', why: 'A click shows only u. With Shift it toggles u.' }, '<b>The channel switch.</b> What a click does here.')}
  ${hd(gearL, {}, 210, 14, { t: 'Scale', v: 'A', rows: [['shows', '−15 … 15', '', { l: 1 }], ['in view', '−14.80 … 14.77', '', { l: 1 }], ['range', 'round, symmetric', '', { l: 1 }]], k: 'L', f: 'log; drag moves, wheel zooms' }, '<b>The scale.</b> What it shows and what the data needs.')}
  ${hd(with_(snd, { h: 42 }), { strip: 1 }, 22, 16, { m: { icon: 'events', c: 'orange' }, t: 'powertrain.can0.frames', v: 'live', vc: 'led-good', why: 'CAN · 500 kbit/s', rows: [['rate', '1 240', '/s']] }, '<b>The narrow strip.</b> Name, state word, facts and the value the full head would show.', 44)}
  ${hd(with_(L.phase, { depth: 0, h: 22, brief: '±15 A' }), {}, 70, 10, { m: { icon: 'series', c: 'blue' }, t: 'phase.current', v: 'live', vc: 'led-good', rows: [['now u', '8.41', 'A', { c: 'blue' }], ['now v', '−11.96', 'A', { c: 'violet' }], ['now w', '3.55', 'A', { c: 'green' }]], k: 'click', f: 'on the arrow unfolds it' }, '<b>A folded lane.</b> What the fold hides, with the values now.')}
  ${hd(G('uart[0]', { folded: true, n: 3, state: { k: 'failed' } }), {}, 60, 10, { m: { icon: 'open' }, t: 'uart[0]', v: '3 lanes', html: `<div class="g" style="grid-template-columns:auto auto 1fr">${[['rx', 'live', 'live', '310 lines'], ['tx', 'done', '', '120 lines'], ['errors', 'failed', 'failed', 'port was closed']].map(([n, k, w, t]) => `<span class="n">${led({ k: k === 'done' ? 'nodata' : k }, 7)}${n}</span><span class="x l" style="font-family:Sans;color:${w ? ledInk({ k }) : 'var(--ink3)'}">${w || 'recorded'}</span><span class="x l">${t}</span>`).join('')}</div>`, k: 'click', f: 'unfolds it' }, '<b>A folded group.</b> A row per lane with its light. The head’s light is the most pressing one.')}
  </div>
  <h2>A folded group’s overview, in the lanes</h2><div class="row"><div>
  ${scene({ px: 150, lanes: [{ l: with_(G('uart[0]', { folded: true, n: 3, state: { k: 'live' } }), {}), h: 24, bg: 'var(--stripe)', d: () => [...Array(22)].map((_, i) => `<rect x="${8 + i * 18}" y="${3 + (i % 3) * 6}" width="${8 + (i * 7) % 9}" height="4" fill="var(--${['violet', 'sky', 'verm'][i % 3]})"/>`).join('') }], c: { m: { icon: 'open' }, t: 'uart[0]', v: '3 lanes', tm: ['0:03.400', '12 ms a point'], rows: [['rx', 'T=21.4 H=48', '', { l: 1, c: 'violet' }], ['tx', 'nothing here', '', { l: 1, c: 'sky' }], ['errors', '1, framing', '', { l: 1, c: 'verm', tone: 'error' }]], k: 'click', f: 'opens rx and selects it' } })}</div>
  <div><div class="cap" style="margin-bottom:6px">Buttons and controls that are off: the same card, the reason in words, and what would turn it on</div><div class="row" style="gap:12px">${btn('Previous error', 'Shift+E')}${btn('Log scale', 'L', 'Off: the values go below 0.')}${btn('Compute again', '', 'Off: its input is still being recorded. It turns on when the recording stops.')}</div></div></div>`;
  },

  ruler: () => {
    const R = o => scene({ w: 400, hw: 160, ruler: RUL(100, i => `0:03.${395 + i * 5}`, '', o.hide), lanes: [{ l: SPEC.can, d: canBody(-1), h: 42 }], ...o });
    const flag = (x, c, t) => `<svg style="position:absolute;left:${160 + x - 6}px;top:0;z-index:3" width="13" height="24"><path d="M1 9h11v8l-5.500 6-5.500-6z" fill="var(--${c})"/></svg><div style="position:absolute;left:${160 + x}px;top:20px;bottom:0;width:1px;background:var(--${c})"></div>`;
    const band = (a, b) => `<div style="position:absolute;left:${160 + a}px;width:${b - a}px;top:0;bottom:0;background:var(--blue);opacity:.16;border-left:1px solid var(--blue);border-right:1px solid var(--blue)"></div>`;
    const bar = (inner, x, c, cap) => kase(cap, `<div class="scene" data-fixed style="width:560px;height:170px"><div style="position:absolute;left:0;right:0;bottom:0;height:28px;background:var(--surface);border-top:1px solid var(--line);display:flex;align-items:center;gap:14px;padding:0 10px;font:11px Mono;color:var(--ink2)">${inner}</div>${pointer(x, 150)}${card(c, `data-x="${x - 6}" data-a="140" data-b="170" data-side="up"`)}</div>`);
    const tr = '<span>⏮</span><span style="color:var(--ink)">▶</span><span>◼</span><span style="color:var(--ink4)">⟲</span><span>0:03.300 / 0:12.480</span><span>1×</span>';
    const ro = '<span>cursor 0:03.398 916</span><span style="color:var(--blue)">Δ 80.864 ms · 12.37 Hz</span><span style="margin-left:auto">fit ▾</span>';
    const N = { noptr: 0, on: 0, py: -14 };
    return `<h1>Ruler, playhead, markers, selection, transport</h1><p>The pointer’s time always stands on the ruler, over the hover line, in the ruler’s own form. A tick’s label that would lie under it is left out. A card opens only on a thing: a flag, a band’s edge, the project’s end.</p>
  <div ${G3}>
  ${kase('<b>The pointer’s time.</b> On the ruler at once, without delay. Its digits are those the zoom can tell apart.', R({ px: 170, hide: [176, 250], extra: rulerTag(336, '0:03.401 4') }))}
  ${kase('<b>With the cursor in view.</b> The distance to the cursor beside it, as long as both are on screen.', R({ px: 230, hide: [[54, 66], [236, 370]], extra: flag(60, 'accent') + `<div style="position:absolute;left:220px;width:170px;top:22px;height:2px;background:var(--accent)"></div>` + rulerTag(396, '0:03.401 4 <span style="opacity:.7">+2.484 ms</span>') }))}
  ${kase('<b>A second clock.</b> Its time under the first, with its name.', R({ px: 170, hide: [176, 250], extra: rulerTag(336, '0:03.401 4') + `<span class="tag" style="left:336px;top:22px">device 81 224.8 ms</span>` }))}
  ${kase('<b>The cursor.</b> Its exact time and what it can do.', R({ px: 120, hide: [112, 128], ...N, line: false, extra: flag(120, 'accent'), c: { m: 'accent', t: 'Cursor', tm: ['0:03.398 916 200'], dl: [['14:02:14.398 916', 'wall time']], k: 'drag', f: 'moves it' } }))}
  ${kase('<b>The playhead.</b> Where it is, how fast, and where it will stop.', R({ px: 200, hide: [192, 208], ...N, line: false, extra: flag(200, 'green'), c: { m: 'green', t: 'Playhead', v: '1×', tm: ['0:03.402 5'], rows: [['started at', '0:03.300', '', { l: 1 }], ['stops at', 'the selection’s end', '', { l: 1 }]], k: 'Space', f: 'pauses' } }))}
  ${kase('<b>A marker.</b> Its name in full and its neighbours. Many under one flag are counted by name.', R({ px: 150, hide: [142, 158], ...N, line: false, extra: flag(150, 'mag'), c: { m: 'mag', t: 'motor start, second try', tm: ['0:03.400 0'], dl: [['+212.4 ms', 'boot'], ['+1.1 ms', 'cursor']], k: 'click', f: 'goes there; F2 renames it' } }))}
  ${kase('<b>The selection.</b> Its length first, then its ends. Counts per lane are in the pinned card.', R({ px: 240, py: 20, extra: band(90, 260), c: { m: 'blue', t: 'Selection', v: '8.500 ms', tm: ['0:03.398 5 … 0:03.407 0'], rows: [['as a rate', '117.6', 'Hz'], ['holds', '3 frames in 1 lane', '', { l: 1 }]], f: 'counts, means and least to most, per lane' } }))}
  ${kase('<b>A selection’s edge, while it is dragged.</b> The length follows the hand; nothing opens after a delay.', R({ px: 260, hide: [260, 400], line: false, extra: band(90, 260) + rulerTag(426, '0:03.407 0 <span style="opacity:.7">8.500 ms</span>') }))}
  ${kase('<b>The project’s end.</b> Its length and why it ends here.', scene({ ruler: RUL(100, i => i < 2 ? `0:12.${4 + i * 4}` : ''), px: 236, py: -14, line: false, lanes: [{ l: SPEC.can, h: 42, d: (w, h) => box(20, 13, 56, 16, 'orange', '0x123') + `<path d="M236 0l4 6-4 6 4 6-4 6 4 6-4 6 4 6" fill="none" stroke="var(--ink4)"/><rect x="241" width="160" height="${h}" fill="var(--surface)"/>` }], c: { m: { icon: 'clock' }, t: 'End of the project', tm: ['0:12.480 000'], why: 'The recording was stopped here, on 21 Dec 2026 at 14:02:23.', rows: [['length', '12.48', 's']] } }))}
  ${bar(tr, 66, { t: 'Stop', why: 'Goes back to 0:03.300, where the last play began.' }, '<b>A transport button.</b> Its name, its key where it has one, and what it will do now.')}
  ${bar(tr, 92, { t: 'Loop the selection', v: 'Ctrl+L', why: 'Off: nothing is selected. Drag on the ruler to select a stretch.' }, '<b>A button that is off.</b> It stays in its place, grey, and says what would turn it on.')}
  ${bar(ro, 210, { m: 'blue', t: 'Selection', v: '80.864 ms', rows: [['from', '0:03.300 000', '', { l: 1 }], ['to', '0:03.380 864', '', { l: 1 }], ['as a rate', '12.37', 'Hz']], k: 'click', f: 'copies it' }, '<b>A readout of the bottom bar.</b> What the number is, in full digits.')}
  </div>`;
  },

  rules: () => {
    const two = (c, o = {}) => scene({ lanes: [{ l: SPEC.can, d: canBody(1), h: 42 }, { l: SPEC.i2c, d: () => box(30, 13, 84, 16, 'green', '0x68 W 75') + box(220, 13, 84, 16, 'green', '0x68 R 71'), h: 42 }], px: 110, c, ...o });
    const sm = { ...canCard, rows: canCard.rows.slice(0, 2) };
    const frame = (t, h, l) => `<div class="panel" style="padding:8px 10px;width:190px"><div class="cap" style="margin-bottom:5px">${t}</div>${h}<div class="cap" style="margin-top:8px">${l}</div></div>`;
    const theme = cls => `<div class="${cls}" style="background:var(--bg);padding:16px;border:1px solid var(--line);color:var(--ink)">${flat(canCard)}<div style="height:10px"></div>${flat({ m: { led: { k: 'failed' } }, t: 'Failed', why: 'The disk was full after 0:02.900.', f: 'full message, run again' })}</div>`;
    return `<h1>Placement, time and change</h1>
  <h2>Where the card lies</h2><div ${G3}>
  ${kase('<b>1.</b> Under its lane by 4 px and right of the pointer’s column by 12 px.', two(sm))}
  ${kase('<b>2.</b> No room on the right: left of the column.', two(sm, { px: 330, lanes: [{ l: SPEC.can, d: canBody(4), h: 42 }, { l: SPEC.i2c, d: () => box(30, 13, 84, 16, 'green', '0x68 W 75') + box(220, 13, 84, 16, 'green', '0x68 R 71'), h: 42 }] }))}
  ${kase('<b>3.</b> No room under the lane: over it.', scene({ h: 200, lanes: [{ l: with_(HEATL, { h: 104 }), d: (w, h) => cells(w, h, spec0) }, { l: SPEC.state, d: () => box(2, 12, 110, 18, 'green', 'idle') + box(114, 12, 200, 18, 'purple', 'run'), h: 42 }, { l: SPEC.can, d: canBody(1), h: 42 }], on: 2, px: 110, c: sm }))}
  ${kase('<b>4.</b> A lane as tall as the window: in the lane, 24 px beside the pointer’s column, at the end away from the pointer.', scene({ h: 240, lanes: [{ l: with_(HEATL, { h: 240 }), d: (w, h) => cells(w, h, spec0) }], px: 110, py: 40, cards: [{ at: '294,120', c: { m: { icon: 'heat' }, t: 'vibration', v: '−31.4 dB', tm: ['0:03.392', '21.3 ms wide'], rows: [['frequency', '6 640', 'Hz']], f: 'peak in this column' } }] }))}
  ${kase('<b>5.</b> Time running down: the same rule turned. Beside its lane, below the pointer’s row.', `<div class="scene" data-fixed style="width:560px;height:240px"><svg width="560" height="240"><path d="M60 0V240M180 0V240M300 0V240" stroke="var(--line)"/>${T(6, 60, '0:03.400', 'ink3')}${T(6, 140, '0:03.405', 'ink3')}${T(6, 220, '0:03.410', 'ink3')}${box(72, 30, 96, 26, 'orange', '0x0A0')}${box(72, 84, 96, 26, 'orange', '0x123', { hot: 1 })}${box(72, 170, 96, 26, 'orange', '0x0A0')}${box(192, 20, 96, 36, 'green', '0x68 W')}<path d="M0 98H560" stroke="var(--ink3)"/></svg>${pointer(130, 98)}${card(sm, 'data-at="184,110"')}</div>`)}
  ${kase('<b>6.</b> Pinned cards lie on top, can be dragged by their title, and keep a line to their item.', two({ pin: 1, m: 'orange', t: '0x123', rows: [['at', '0:03.400 120', '', { l: 1 }], ['wheel_speed', '412.5', 'rpm'], ['torque', '−3.20', 'N·m']] }, { px: null, extra: '<svg style="position:absolute;left:0;top:0;z-index:4" width="560" height="200"><path d="M276 30L322 92" stroke="var(--ink3)" stroke-dasharray="2 2"/></svg>', c: null, cards: [{ at: '322,92', c: { pin: 1, m: 'orange', t: '0x123', rows: [['at', '0:03.400 120', '', { l: 1 }], ['wheel_speed', '412.5', 'rpm'], ['torque', '−3.20', 'N·m']] } }] }))}
  </div>
  <h2>When it shows</h2><table style="max-width:1200px"><tr><th>Moment</th><th>What happens</th></tr>
  <tr><td>Pointer moves over a lane</td><td>The hover line and the ruler’s time follow at once. No card.</td></tr>
  <tr><td>It rests 200 ms on a lane, 500 ms on a head or a button</td><td>The card shows, without a fade.</td></tr>
  <tr><td>It moves to a neighbour within 150 ms</td><td>The card changes in place, without a new delay.</td></tr>
  <tr><td>It moves within one item</td><td>The card stays still. In a series or a heat map it moves with the column.</td></tr>
  <tr><td>Press, wheel, a key that moves the view, a menu opens</td><td>The card closes at once. It comes back after a new rest.</td></tr>
  <tr><td>${key('P')} / ${key('Esc')}</td><td>Pins the card under the pointer / closes the last pinned one.</td></tr>
  <tr><td>${key('V')}</td><td>Values on every lane, on until pressed again. The card then stays closed.</td></tr></table>
  <h2>Live data under a resting pointer</h2><div class="row" style="gap:14px">
  ${frame('0 ms', flat({ m: 'violet', t: 'T=21', mono: 1, v: 'open', tm: ['0:03.400 1', '&nbsp;0.4 ms'] }), 'The item is still being received.')}
  ${frame('250 ms later', flat({ m: 'violet', t: 'T=21.4 H=', mono: 1, v: 'open', tm: ['0:03.400 1', '&nbsp;1.1 ms'] }), 'Text and length change four times a second at most.')}
  ${frame('It ends', flat({ m: 'violet', t: 'T=21.4 H=48', mono: 1, v: '11 B', tm: ['0:03.400 1', '&nbsp;1.3 ms'] }), '“open” becomes the length. The card never gets smaller.')}
  ${frame('The lane scrolls on', flat({ m: 'violet', t: 'T=21.4 H=48', mono: 1, v: '11 B', tm: ['0:03.400 1', '&nbsp;1.3 ms'] }), 'The card keeps its item until the pointer moves or the item leaves the window.')}
  </div>
  <h2>Width and what is cut</h2><div class="row" style="gap:14px;align-items:flex-start">
  ${kase('A long path keeps its two ends', flat({ m: 'sky', t: 'powertrain › … › wheel_speed', v: '412.5 rpm', tm: ['0:03.400 1'], f: 'full path' }))}
  ${kase('Bytes are cut in the middle, with the size in the title', flat({ m: 'sky', t: 'cs0', v: '68 B', rows: [['out', '03 00 10 00 00 00 … 00 00', '', { l: 1 }]], f: 'all 68 bytes' }))}
  ${kase('Text wraps, four lines at most', flat({ m: 'slate', t: 'motor', v: 'info', txt: 'Calibration finished after three tries. Offsets are 0.012 A, 0.009 A and −0.004 A. The first two tries were stopped because the supply was below 11 V. The third began after …', f: 'the whole text' }))}
  ${kase('A value never is cut: its unit is scaled', flat({ m: 'blue', t: 'supply', v: '12.84 mA', tm: ['0:03.400 1'], rows: [['raw', '1 052', 'counts']] }))}</div>
  <h2>Dark and light, side by side</h2><div class="row">${theme('dark')}${theme('light')}</div>`;
  },

  today: () => {
    const F = [
      ['packet', 'eventfull gallery. Thirteen rows at once. “type” repeats the title; three rows are raw ticks. No length of time, no distance to the cursor.'],
      ['flags', 'eventfull. Flags as raw 0x1, an item called “setup item 0”, start and end in full with no difference.'],
      ['heat', 'Scopewright. A cut name, five signs in a row and a loose level range. What they mean opens as egui’s plain text, over the next head.'],
      ['dense', 'Scopewright. ×749 on a dense group. Its card lists the 16 nearest items, never what kinds are inside.'],
      ['cut', 'Scopewright. Bits as rows. The card names one “[3]” and says “true”, not high and not for how long.'],
      ['inspector', 'eventfull. The packet card with fields, bits and bytes: the model for the pinned form.'],
    ];
    const Y = ['y', 'yes'], N = ['no', 'none'], S = ['part', 'plain text'];
    const R = [
      ['Events, spans, commands, sound events', ...Y, 'Id and data are written twice. No length, no distance to the cursor. Raw flags.'],
      ['UART', ...Y, 'A sentence about the estimated end stands in a value.'], ['I2C, CAN', ...Y, 'Title and rows repeat each other.'], ['SPI', ...N, 'No describer, so bytes only.'],
      ['Packets with nested fields', ...Y, 'All rows at once; good inspector on selection.'], ['Series', ...Y, 'Lines of “name value”: no columns, colours, least, mean or most.'],
      ['Heat map, spectrogram', ...Y, '“level x” without a unit column; no cell size; does not say what a zoomed-out point means.'], ['Digital lines and rows', ...Y, '“true” in place of high; no length of the level.'],
      ['Histogram', ...Y, '“0.5 – 0.5: 4”: no names, no share.'], ['Dense group', ...Y, 'Up to 16 rows of time and title.'], ['Holes', ...Y, 'Good texts. Two full times, no length.'],
      ['Not recorded, not computed yet, failed, stale, before and after the project', ...N, 'The lane shows a look. No card says why.'], ['Expected lane, compared run', ...N, 'Only the lane’s own look.'], ['Arrows between events', ...N, 'No arrows yet either.'],
      ['Comments', ...Y, 'Its own card.'], ['Blocks of an edit', ...Y, 'Start and end only.'],
      ['Head: name, facts, light, i, gear, controls', ...S, 'egui’s own box, another font, over the next head.'], ['Folded group', ...S, 'Names only, no state.'], ['Narrow strip', ...['part', 'full head'], 'The head opens over the lane.'], ['Scale', ...N, 'Nothing opens.'],
      ['Ruler: pointer’s time', ...N, 'Only the bottom bar shows a time, the cursor’s.'], ['Playhead, cursor, selection, project’s ends', ...N, 'Nothing opens.'], ['Transport, bottom bar', ...S, 'Good texts with keys and the reason for off.'],
    ];
    return `<h1>Today</h1><p>Crops of pictures the two apps’ own UI tests render. No committed picture shows a card open in Scopewright.</p>
    <div class="grid" style="grid-template-columns:repeat(3,560px);gap:18px 22px;align-items:start">${F.map(([f, t]) => `<div><img class="shot" src="today/${f}.png"><p class="cap" style="font-size:12px;margin-top:5px">${t}</p></div>`).join('')}</div>
    <h2>Every place</h2><table style="width:1400px"><tr><th style="width:430px">Place</th><th style="width:110px">Card today</th><th>What is off</th></tr>${R.map(([p, c, w, n]) => `<tr><td>${p}</td><td class="${c}">${w}</td><td>${n}</td></tr>`).join('')}</table>
    <p style="margin-top:10px">The time has two forms: 00:00:03.300 on the ruler and 0:00:03.400 on a card. The new card writes it as the ruler does.</p>`;
  },
};
