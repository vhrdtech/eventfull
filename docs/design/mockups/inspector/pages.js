// The pages of the track inspector mockups. Each number comes from data.js or from the readers' output it was made from.
const TR = {
  events: { icon: 'events', c: 'orange', name: 'sound bursts', ty: 'events · Burst', bytes: 31771 },
  series: { icon: 'series', c: 'blue', name: 'sound', ty: 'series · i16', bytes: 6160816 },
  grid: { icon: 'heat', c: 'mag', name: 'sound spectrogram', ty: 'grid · frequency × time · i16 dB', bytes: 11649278 },
};
const top_ = (k, extra = '') => `<div class="top">${icon(TR[k].icon, V(TR[k].c), 18)}<div><div class="nm">${TR[k].name}</div><div class="ty">${TR[k].ty}</div></div><div class="st">${mark({ k: 'done' })}closed${extra}</div></div>`;
const close = `<span style="margin-left:14px;color:var(--ink3)">✕</span>`;
const keys = l => `<div class="keys">${l.map(([v, u, t]) => `<div><b>${v}<i>${u}</i></b><span>${t}</span></div>`).join('')}</div>`;
const go = (n, v, hot) => `<div class="go ${hot ? 'hot' : ''}"><span class="n">${n}</span><span class="v">${v}</span><span class="c">›</span></div>`;
const share = (k, w = 230) => `<div style="display:flex;gap:10px;align-items:center">${svg(w - 110, 8, strip(w - 110, 8, k))}<span class="mono">${sz(TR[k].bytes)}</span></div>`;
const table = (heads, rows, cls = '') => `<table class="tb ${cls}"><tr>${heads.map(h => `<th class="${h[0] === '>' ? 'r' : ''}">${h.replace('>', '')}</th>`).join('')}</tr>${rows.map(r => `<tr>${r.map(c => Array.isArray(c) ? `<td class="${c[1]}">${c[0]}</td>` : `<td>${c}</td>`).join('')}</tr>`).join('')}</table>`;

// ---- level 2: the overview
const F6 = ['peak', 'rise', 'energy', 'centroid', 'ratio', 'cut'];
const PIC = {
  events: w => svg(w, 92, bursts(w, 72) + ln(`M0 72.5H${w}`, 'line') + axis(w, 73)),
  series: w => svg(w, 92, wave(w, 72) + axis(w, 73)),
  grid: w => svg(w, 92, heat(w, 72) + axis(w, 73)),
};
const KEYS = {
  events: [['1 211', '', 'items'], ['26.8', '/s', 'on average'], ['4.25', 'ms', 'mean length']],
  series: [['192', 'kS/s', '8 691 840 samples'], ['1.000', '', 'largest magnitude, of 1'], ['1', '', 'channel']],
  grid: [['375', '/s', '16 975 time steps'], ['513', '', 'frequency, 0 to 96 kHz'], ['−113.7', 'dB', 'mean of all cells']],
};
const TYPE = {
  events: F6.map(f => `<span class="badge">${f}</span>`).join(' '),
  series: '<span class="mono">i16</span> <span class="dim">no unit in the track</span>',
  grid: '<span class="mono">i16</span> <span class="dim">in steps of 0.1 dB</span>',
};
const FROM = {
  events: '<span class="mono">sound</span> <span class="dim">by eventfull_bursts 0.129.1</span>',
  series: '<span class="dim">by wav_import 0.1.0, no input</span>',
  grid: '<span class="mono">sound</span> <span class="dim">by eventfull_spectrogram 0.129.1</span>',
};
const USED = { series: '<span class="mono">sound bursts</span>, <span class="mono">sound spectrogram</span>' };
const rowsOf = (k, hot) => go('Type', TYPE[k], hot === 'type') + go('Storage', share(k, 330)) + go('Made from', FROM[k]) + (USED[k] ? go('Read by', USED[k]) : '') + go('Time', '<span class="mono">0 to 45.27 s</span> <span class="dim">clock “file”, 1 ns a tick, no gaps</span>');
const footer = `<div class="foot"><span>A line opens the inspector there.</span><span class="b">Inspect</span></div>`;
const ov = (k, o = {}) => `<div class="ov">${top_(k, close)}<div class="pic">${PIC[k](430)}</div>${keys(KEYS[k])}${rowsOf(k, o.hot)}${footer}</div>`;
const ovB = k => `<div class="ov">${top_(k, close)}<div style="height:10px"></div>${keys(KEYS[k])}<table class="tb" style="margin:0 14px;width:430px">${[['Longest item', '132.77 ms'], ['Shortest item', '0.43 ms'], ['Longest quiet', '252.18 ms'], ['Fields', '6'], ['On disk', '31.8 kB'], ['In the file', '0.17 %'], ['Made from', 'sound'], ['Producer', 'eventfull_bursts 0.129.1'], ['Clock', 'file, 1 ns']].map(([a, b]) => `<tr><td class="dim">${a}</td><td class="m r">${b}</td></tr>`).join('')}</table>${footer}</div>`;

// ---- level 3: the inspector window
const RAIL = {
  events: [['Overview', '1 211 items'], ['Contents', '6 fields'], ['Type', 'Burst, wire w4.15'], ['Storage', '31.8 kB, 1 chunk'], ['Made from', '1 input'], ['Time', '45.27 s, no gaps']],
  series: [['Overview', '45.27 s'], ['Contents', '8 691 840 samples'], ['Type', 'i16, 1 channel'], ['Storage', '6.16 MB, 17 chunks'], ['Made from', 'no input, 2 readers'], ['Time', '45.27 s, no gaps']],
  grid: [['Overview', '45.27 s'], ['Contents', '8 708 175 cells'], ['Type', 'i16 dB, 1 axis'], ['Storage', '11.65 MB, 2 709 chunks'], ['Made from', '1 input'], ['Time', '45.27 s, no gaps']],
};
const win = (k, on, main, w) => `<div class="win" ${w ? `style="width:${w}px"` : ''}>${top_(k, `<span class="b" style="margin-left:16px">Show in lanes</span>${close}`)}<div class="in"><div class="rail">${RAIL[k].map(([n, s]) => `<div class="${n === on ? 'on' : ''}">${n}<small>${s}</small></div>`).join('')}</div><div class="main">${main}</div></div></div>`;
const W = 942;

// -- Contents
const FU = { peak: ['', 4], rise: ['ms', 3, 1e3], energy: ['ns', 1, 1e9], centroid: ['Hz', 0], ratio: ['', 1], dur: ['ms', 2], gap: ['ms', 2] };
const val = (f, v) => { const [, d, k = 1] = FU[f]; return v * k >= 1e4 ? n0(v * k) : fx(v * k, d); };
const fieldRow = (f, name = f) => [[name, 'm'], [svg(300, 26, dist(D.F[f], 300, 26)), ''], ...['min', 'p50', 'p95', 'max'].map(s => [val(f, D.F[f][s]), 'm r']), [FU[f][0], 'u']];
const contentsEvents = () => `<h3>Along time</h3>${svg(W, 118, bursts(W, 60) + ln(`M0 60.5H${W}`, 'line') + `<g transform="translate(0 66)">${perSecond(W, 32)}</g>` + axis(W, 99))}
  <small>Above: every item, as high as its peak, on a log scale. Below: items a second, most ${Math.max(...D.rate)}.</small>
  <h3>Every field<small class="dim">log scale; line: middle value, dashed: 95 % are below</small></h3>
  ${table(['', 'how the values spread', '>least', '>middle', '>95 %', '>most', ''], [fieldRow('dur', 'length'), fieldRow('gap', 'quiet between'), ...F6.slice(0, 5).map(f => fieldRow(f)), [['cut', 'm'], [`<span class="dim">false in all 1 211 items</span>`, ''], ['', ''], ['', ''], ['', ''], ['', ''], ['', '']]])}`;
function sampleHist(w, h) { const m = Math.log10(Math.max(...D.hist) + 1); return D.hist.map((v, i) => v ? R(i / 256 * w, h - Math.log10(v + 1) / m * h, w / 256 - .4, Math.log10(v + 1) / m * h, 'blue') : '').join('') + ln(`M0 ${h + .5}H${w}`, 'line') + T(0, h + 14, '−1') + T(w / 2, h + 14, '0', 'ink3', MID) + T(w, h + 14, '1', 'ink3', END); }
function loudest(w, h) { const z = D.zoom, y = v => h / 2 - v / 32768 * (h / 2 - 1); return ln(`M0 ${h / 2}H${w}`, 'line') + ln(z.map((v, i) => `${i ? 'L' : 'M'}${(i / (z.length - 1) * w).toFixed(1)} ${y(v).toFixed(1)}`).join(''), 'blue', 'stroke-width="1.2"') + T(0, h + 14, '3.4085 s') + T(w, h + 14, `${fx(z.length / 192, 2)} ms wide`, 'ink3', END); }
const contentsSeries = () => `<h3>Along time<small class="dim">least, most and rms of each column, full scale</small></h3>${svg(W, 142, wave(W, 122) + axis(W, 123))}
  <h3>The quiet part<small class="dim">the same, 32 times higher</small></h3>${svg(W, 92, wave(W, 72, 1024) + axis(W, 73))}
  <div class="cols"><div><h3>Around the loudest sample</h3>${svg(300, 122, loudest(300, 104))}</div><div><h3>Every sample by value<small class="dim">log count</small></h3>${svg(300, 122, sampleHist(300, 104))}</div>
  <div style="flex:1"><h3>In all</h3>${table(['', '>', ''], [['most', ['27 970', 'm r'], ['0.854', 'm r']], ['least', ['−32 768', 'm r'], ['−1.000', 'm r']], ['mean', ['0.25', 'm r'], ['0.00001', 'm r']], ['rms', ['84.5', 'm r'], ['−51.8 dB', 'm r']], ['at the limit', ['2', 'm r'], ['samples', 'u']]])}</div></div>`;
function spectrum(w, h) { const y = v => (-30 - v) / 110 * h, p = j => D.bins.map((b, i) => `${i ? 'L' : 'M'}${(i / 512 * w).toFixed(1)} ${y(b[j]).toFixed(1)}`).join(''); return [-40, -60, -80, -100, -120].map(v => ln(`M0 ${y(v)}H${w}`, 'grid') + T(w, y(v) - 2, `${fx(v, 0)} dB`, 'ink3', END)).join('') + ln(p(1), 'ink3') + ln(p(0), 'mag', 'stroke-width="1.4"') + ln(`M0 ${h}H${w}`, 'line') + [0, 24, 48, 72, 96].map(f => T(f / 96 * w, h + 13, f ? `${f}${f === 96 ? ' kHz' : ''}` : '0', 'ink3', f === 96 ? END : f ? MID : '')).join(''); }
function levels(w, h) { const m = Math.max(...D.db.map(x => x[1])), a = D.db[0][0], b = D.db.at(-1)[0] + 2; return D.db.map(([v, n]) => R((v - a) / (b - a) * w, h - n / m * h, w / (b - a) * 2 - .5, n / m * h, 'mag')).join('') + ln(`M0 ${h + .5}H${w}`, 'line') + T(0, h + 13, fx(a, 0) + ' dB') + T(w, h + 13, fx(b, 0) + ' dB', 'ink3', END); }
const contentsGrid = () => `<h3>Along time<small class="dim">0 to 96 kHz, bottom to top; mean of the cells under each point</small></h3>${svg(W, 170, heat(W, 150) + axis(W, 151))}
  <div style="display:flex;gap:8px;align-items:center;margin-top:4px;font:10px Mono;color:var(--ink3)">−134 dB <div class="heat" style="width:160px"></div> −88 dB</div>
  <div class="cols"><div><h3>Along frequency</h3>${svg(560, 168, spectrum(560, 150))}${legend([['mag', 'mean over time'], ['ink3', 'most at any time']])}</div><div><h3>Every cell by value<small class="dim">2 dB a bar</small></h3>${svg(340, 168, levels(340, 150))}</div></div>`;

// -- Type
const DOC = {
  peak: 'The largest magnitude of a sample in the burst, at full scale 1.', rise: 'From the burst’s start to its peak sample.',
  energy: 'The squared signal integrated over the burst, its square at full scale 1: its mean square times its duration.',
  centroid: 'The power-weighted mean frequency of the burst’s spectrum: over 0 Hz to half the rate for a real signal, signed from minus to plus half the rate for a complex one.',
  ratio: 'The largest ratio of the short-term to the long-term mean square in the burst; 0 where the detector does not use the ratio or its long-term mean was not ready yet.',
  cut: 'Whether the burst was cut: at the detector’s longest burst, or where the input’s samples end or break off.' };
const UNIT = { rise: 's', energy: 's', centroid: 'Hz' };
function itemBytes() { // one stored item, byte by byte
  const w = 42; let x = 0, s = ''; for (const f of F6) { const n = f === 'cut' ? 1 : 4; s += `<rect x="${x + .5}" y="18.5" width="${n * w - 1}" height="26" fill="${V('orange')}" fill-opacity=".16" stroke="${V('orange')}"/>` + T(x + n * w / 2, 35, f, 'ink', MID); for (let i = 0; i < n; i++) s += T(x + (i + .5) * w, 12, x / w + i, 'ink4', MID); x += n * w; }
  return svg(W, 46, s) ;
}
const typeEvents = () => `<h3>Burst<small class="dim">eventfull_core, wire w4.15</small></h3><p>A burst of a series, the item of a bursts track: its start is the first sample the detector’s onset holds at, its end one past the last sample before the signal stayed quiet for the detector’s minimum gap.</p>
  ${table(['field', 'type', 'unit', 'what it is', 'in this track'], F6.map(f => [[`${f}`, 'm'], [f === 'cut' ? 'bool' : 'f32', 'm dim'], [UNIT[f] ?? '–', 'm dim'], [DOC[f], 'w'], [f === 'cut' ? '<span class="dim">always false</span>' : svg(130, 24, dist(D.F[f], 130, 24)), '']]))}
  <h3>One item in the file<small class="dim">21 bytes before compression; start and end are kept apart, as columns</small></h3>${itemBytes()}
  <h3>Around the type</h3>${table(['', '', ''], [['Kind', 'spans: each item has a start and an end', ''], ['Flags', 'none in this track', ''], ['Definition', 'saved in the file with the names, texts and units above', ['63.2 kB', 'm r']]])}
  <div class="quiet">No field says since which version it exists: all six came with the type.</div>`;
const tabs = on => `<div class="tabs">${['Structure', 'ww_self'].map(t => `<span class="${t === on ? 'on' : ''}">${t}</span>`).join('')}</div>`;
// the record as ww_self holds it; numbers are places in its list of types
const NAMED = {"68": ["Fixed", "04898ee661cc974645aee709601a1553"], "70": ["prefix::One", "812092d611e5853ee4a1cda649e9a8cd"], "71": ["Unbounded", "f3a109dc97f1cc38d2cc49ee7b42440f"], "82": ["units::Ratio", "f45da556b1f7f12e2d6688dc5d5a4289"], "83": ["units::Second", "fab48275759dcaa60548490370a0bd04"], "84": ["units::Times", "58b34d5ebfd1a4d235e22cb900df34d0"], "85": ["units::Hertz", "5f2f4917cd1fdfa53deead602a66dd92"]};
const RAW = "(ident: Some(\"energy\"), default: None, since: None, ty: Instance(type_idx: 68, args: [\n    Type(Instance(type_idx: 84, args: [\n        Type(OutOfLine(type_idx: 82)),\n        Type(OutOfLine(type_idx: 83)),\n    ])),\n    Type(OutOfLine(type_idx: 70)),\n    Type(NumericAny(Base(F32))),\n    Type(OutOfLine(type_idx: 71)),\n]), docs: [\n    \"The squared signal integrated over the burst, its square at full scale 1: its mean square times its duration.\",\n], slot: None, series_opaque: false)";
const no = i => `<span class="dim">${i}</span>`;
const typeSelf = () => {
  const q = u => [`Instance ${no(68)} ⟨${u}, ${no(70)}, F32, ${no(71)}⟩`, 'm'], t = i => no(i), F = [['peak', q(t(82)), 'Fixed<Ratio, One, f32>'], ['rise', q(t(83)), 'Fixed<Second, One, f32>'], ['energy', q(`Instance ${no(84)} ⟨${no(82)}, ${no(83)}⟩`), 'Fixed<Times<Ratio, Second>, One, f32>'], ['centroid', q(t(85)), 'Fixed<Hertz, One, f32>'], ['ratio', q(t(82)), 'Fixed<Ratio, One, f32>'], ['cut', ['Bool', 'm'], 'bool']];
  return `<h3>${no(81)} &nbsp;Struct Burst<small class="dim">size Unsized, crate 0, no generics, not sparse, no path</small></h3>
  ${table(['field', 'type as kept', 'reads as', 'default', 'since', 'slot'], F.map(([n, k, r]) => [[n, 'm'], k, [r.replace(/</g, '&lt;'), 'm dim'], ['–', 'm dim'], ['–', 'm dim'], ['–', 'm dim']]))}
  <div class="cols"><div style="flex:1.25"><h3>Types it names</h3>${table(['', 'name', 'crate', 'kept as', 'signature'], Object.entries(NAMED).map(([i, [n, s]]) => [[no(i), 'm'], [n, 'm'], [`${no(4)} exact_units`, 'm'], 'name and signature', [`${s.slice(0, 8)}…${s.slice(-4)}`, 'm dim']]))}
  <h3>The definition around it</h3>${table(['', ''], [['ww_self', ['0.14.0', 'm']], ['Types', ['176', 'm']], ['Crates', ['0 eventfull_core 0.129.1, w4.15<br>1 eventfull_time 0.129.1, w1.1<br>2 ww_version 0.2.0, w1.0<br>3 ww_tape 0.30.1, w2.0<br>4 exact_units 0.1.2', 'm']]])}</div>
  <div style="flex:1"><h3 style="display:flex;align-items:center">energy, as text<span class="b" style="margin-left:auto">Copy all</span></h3><pre class="raw">${RAW}</pre></div></div>
  <div class="quiet">Nothing here is worded by the app: every name and number is the record’s own. A number leads to its entry.</div>`; };
const small = (t, rows) => `<div style="width:520px"><h3 style="margin:0 0 6px;font:600 13px Sans">${t}</h3>${table(['', '', ''], rows)}</div>`;

// -- Storage
const CH = { series: () => D.series.map(b => [b[2] / S, b[3] / S, b[1]]), grid: () => D.tiles.map(t => [t[0] / S, t[1] / S, t[3]]), events: () => [[.50377, 45.2347, 31647]] };
function alongTime(k, h = 92, hot = -1) { // chunks at their time, as high as their bytes; the summaries as levels over them
  const c = CH[k](), m = Math.max(...c.map(x => x[2])), X = 96, w = W - X, x = t => X + t / DUR * w; let s = '', y = 0;
  const lv = { series: [], events: [['summary', '1 node', 124, 1]], grid: [['level 3', '512 steps', 15867, 34], ['level 2', '256 steps', 17931, 67], ['level 1', '128 steps', 48891, 133], ['level 0', '64 steps', 618039, 266]] }[k];
  for (const [n, , b, cells] of lv) { s += T(X - 10, y + 12, n, 'ink3', END); for (let i = 0; i < cells; i++) s += R(X + i / cells * w, y + 2, w / cells - 1, 12, k === 'grid' ? 'violet' : 'orange', 'opacity=".7"'); y += 18; }
  if (lv.length) y += 6;
  s += T(X - 10, y + 12, 'chunks', 'ink3', END) + T(X - 10, y + h, sz(Math.round(m)), 'ink4', END).replace(`y="${y + h}"`, `y="${y + 26}"`);
  c.forEach(([a, b, n], i) => { const hh = n / m * h; s += `<rect x="${x(a) + .5}" y="${y + h - hh}" width="${x(b) - x(a) - 1.5}" height="${hh}" fill="${V(TR[k].c)}" fill-opacity="${i === hot ? .8 : .28}" stroke="${V(i === hot ? 'ink' : TR[k].c)}"/>`; if (x(b) - x(a) > 26) s += T((x(a) + x(b)) / 2, y + h - 6, i + 1, 'ink', MID); });
  y += h; return svg(W, y + 18, s + axis(w, y + 1, X));
}
const tileMap = () => { const w = W - 96, h = 129; let s = '', per = (n, i, j) => n / (j === 128 ? 1 : 4) / D.steps[i], all = D.tl.flatMap((c, i) => c.slice(0, 128).map((n, j) => per(n, i, j))).sort((a, b) => a - b), lo = all[Math.floor(all.length * .1)], hi = all[Math.floor(all.length * .78)]; D.tl.forEach((c, i) => c.forEach((n, j) => { const a = D.tiles[i][0] / S, b = D.tiles[i][1] / S, k = Math.max(0, Math.min(1, (per(n, i, j) - lo) / (hi - lo))); s += R(96 + a / DUR * w, h - 1 - j, (b - a) / DUR * w - .8, 1, 'mag', `opacity="${(.12 + .88 * k).toFixed(2)}"`); })); return svg(W, h + 18, T(86, 10, '96 kHz', 'ink3', END) + T(86, h, '0', 'ink3', END) + s + axis(w, h + 1, 96)); };
const ratio = (raw, st, c) => svg(150, 14, R(0, 1, 150, 5, 'ink4') + R(0, 8, Math.max(1.5, st / raw * 150), 6, c));
const PARTS = {
  events: [['starts', 9688, 4649, 'starts'], ['ends', 9688, 3835, 'durations'], ['lengths', 4844, 130, 'lengths'], ['items', 25431, 22893, 'lz4']],
  series: [['samples', 17383680, 6158189, 'delta']], grid: [['cells', 17416350, 10571999, 'delta']],
};
const packed = k => table(['part', '>plain', '>stored', '>smaller', 'plain above stored', 'codec'], PARTS[k].map(([n, a, b, cod]) => [[n, 'm'], [sz(a), 'm r'], [sz(b), 'm r'], [fx(a / b, 2) + ' ×', 'm r'], ratio(a, b, TR[k].c), [cod, 'm dim']]));
const OWNERS = [['sound spectrogram', 'mag', 11649278, 'grid'], ['sound', 'blue', 6160816, 'series'], ['index', 'ink4', 804888], ['types and records', 'ink2', 203039], ['sound bursts', 'orange', 31771, 'events']];
const owners = k => table(['the file, 18.85 MB', '>', '>', ''], OWNERS.map(([n, c, b, t]) => [[`<span style="display:inline-flex;align-items:center;gap:7px;${t === k ? 'font-weight:700' : 'color:var(--ink2)'}"><i class="sw" style="background:${V(c)}"></i>${n}</span>`, 'm'], [sz(b), 'm r'], [fx(b / D.file * 100, 1) + ' %', 'm r'], svg(70, 8, R(0, 0, Math.max(1.5, b / D.file * 110), 8, c, `opacity="${t === k ? 1 : .5}"`))]));
const inFile = k => `<h3>In the file<small class="dim">one piece, closed; this track’s blocks in colour</small></h3>${svg(W, 34, strip(W, 14, k) + D.index.map(([a]) => ln(`M${a / D.file * W} 14v5`, 'ink3')).join('') + T(0, 30, '0') + D.index.slice(0, 4).map(([a], i) => T(a / D.file * W, 30, i ? '' : 'index checkpoint', 'ink3', MID)).join('') + T(W, 30, '18.85 MB', 'ink3', END))}`;
const storageA = k => `<h3>Along time<small class="dim">${{ series: '17 chunks, each as high as its bytes', grid: '21 columns of 129 chunks, each column as high as its bytes', events: 'all 1 211 items in one chunk' }[k]}</small></h3>${alongTime(k)}
  ${k === 'grid' ? `<h3>Along frequency<small class="dim">the 2 709 chunks, stronger colour: more bytes a cell</small></h3>${tileMap()}` : ''}${inFile(k)}
  <div class="cols" style="margin-top:6px"><div style="flex:1.45"><h3>How it packs</h3>${packed(k)}</div><div style="flex:1"><h3>Beside the others</h3>${owners(k)}</div></div>
  <div class="quiet">${k === 'events' ? 'Bytes a field takes: not known, the six fields are packed together.' : 'Kept on disk only; nothing damaged, pruned or dropped.'}</div>`;
const storageB = k => `<h3>The file, read like a page<small class="dim">1.05 MB a line; this track in full colour</small></h3>${svg(W, 18 * 20, fileMap(W - 60, 18, 17, k))}${legend([['blue', 'sound'], ['mag', 'spectrogram'], ['violet', 'its summaries'], ['orange', 'bursts'], ['ink4', 'index'], ['ink2', 'types and records']])}
  <div class="cols"><div style="flex:1.45"><h3>How it packs</h3>${packed(k)}</div><div style="flex:1"><h3>Beside the others</h3>${owners(k)}</div></div>`;
const LEAD = { series: '17 chunks', grid: '21 columns of 129 chunks', events: 'all 1 211 items in one chunk' };
const storageC = (k, hot) => `<h3>The file, read like a page<small class="dim">1.05 MB a line; each chunk of this track with its number and the time it starts at</small></h3>${svg(W, 18 * 20, fileMap(W - 60, 18, 17, k) + fileTimes(W - 60, 18, 17, k, hot))}${legend([['blue', 'sound'], ['mag', 'spectrogram'], ['violet', 'its summaries'], ['orange', 'bursts'], ['ink4', 'index'], ['ink2', 'types and records']])}
  <h3 style="margin-top:20px">Along time<small class="dim">${LEAD[k]}, each as high as its bytes</small></h3>${alongTime(k, k === 'grid' ? 92 : 46, hot)}
  ${k === 'grid' ? `<h3>Along frequency<small class="dim">the 2 709 chunks, stronger colour: more bytes a cell</small></h3>${tileMap()}` : ''}
  <div class="cols"><div style="flex:1.45"><h3>How it packs</h3>${packed(k)}</div><div style="flex:1"><h3>Beside the others</h3>${owners(k)}</div></div>
  <div class="quiet">${k === 'events' ? 'Bytes a field takes: not known, the six fields are packed together.' : 'Kept on disk only; nothing damaged, pruned or dropped.'}</div>`;
const signs = () => { // how a chunk looks when it is not simply on disk
  const b = (x, o) => `<rect x="${x + .5}" y="6.5" width="58" height="40" ${o}/>`, bl = 'stroke="var(--blue)" fill="var(--blue)"', t = [['on disk', b(0, `${bl} fill-opacity=".28"`)], ['in memory too', b(0, `${bl} fill-opacity=".75"`)], ['being written', b(0, 'stroke="var(--led-good)" fill="var(--led-good)" fill-opacity=".2" stroke-dasharray="4 3"')], ['nothing recorded', ln('M0 46.500h59', 'ink4', 'stroke-dasharray="2 3"')], ['dropped or pruned', b(0, 'stroke="var(--ink4)" fill="none" stroke-dasharray="2 3"') + ln('M8 38 50 14', 'ink4')], ['damaged', b(0, 'stroke="var(--led-crit)" fill="var(--led-crit)" fill-opacity=".14"') + ln('M22 18l14 14M36 18 22 32', 'led-crit', 'stroke-width="1.6"')]];
  return `<div class="cols">${t.map(([n, g]) => `<div style="width:110px">${svg(62, 50, g)}<small style="color:var(--ink2)">${n}</small></div>`).join('')}</div>`;
};

// -- Made from
function chain(sel) {
  const node = (x, y, w, t, sub, k, who) => `<g transform="translate(${x} ${y})"><rect x=".5" y=".5" width="${w}" height="${k ? 58 : 44}" rx="5" fill="var(--surface)" stroke="var(--ink4)"/>${k ? `<path d="M.5 27.500h${w}" stroke="var(--line)"/><g transform="translate(9 7)">${icon(TR[k].icon, V(TR[k].c))}</g>` : ''}<text x="${k ? 29 : 11}" y="18" fill="var(--ink)" style="font:${k ? '700 12px Mono' : '600 12px Sans'}">${t}</text>${T(11, k ? 46 : 35, sub, 'ink3')}${k === sel && k ? R(6, 57, w - 11, 2, 'accent') : ''}</g>`;
  const e = d => ln(d, 'ink3', 'stroke-width="1.5" marker-end="url(#ar)"');
  return svg(W, 206, `<defs><marker id="ar" viewBox="0 0 8 8" refX="7" refY="4" markerWidth="7" markerHeight="7" orient="auto"><path d="M0 0l8 4-8 4z" fill="var(--ink3)"/></marker></defs>` +
    node(0, 84, 130, 'wav_import', '0.1.0', '') + node(190, 77, 190, 'sound', '8 691 840 samples', 'series') + node(450, 14, 186, 'eventfull_spectrogram', '0.129.1', '') + node(450, 154, 186, 'eventfull_bursts', '0.129.1', '') + node(700, 7, 236, 'sound spectrogram', '16 975 × 513 cells', 'grid') + node(700, 147, 236, 'sound bursts', '1 211 items', 'events') +
    e('M131 106H189') + e('M381 106H415V36H449') + e('M381 106H415V176H449') + e('M637 36H699') + e('M637 176H699') + T(420, 96, 'all of it', 'ink3', SANS));
}
const SET = [['channel', '0', '', 'The input’s channel read, from 0.'], ['short', '250', 'µs', 'The time constant of the envelope.'], ['long', '500', 'ms', 'The time constant of the background.'], ['level', '−70 on, −76 off', 'dB', 'The envelope’s level relative to full scale: the energy threshold.'], ['ratio', '6 on, 3 off', 'dB', 'The envelope over the background, as a power ratio.'], ['gap', '5', 'ms', 'How long the envelope stays under a criterion’s off before a burst ends.'], ['longest', '1', 's', 'The longest burst: one this long is cut there.'], ['fft', '256', '', 'Points of the frames whose powers average into a burst’s spectrum.']];
const madeFrom = () => `<h3>How this track came to be</h3>${chain('events')}
  <div class="cols"><div style="flex:1.5"><h3>eventfull_bursts was set to</h3>${table(['setting', '>', '', ''], SET.map(([a, b, u, t]) => [[a, 'm'], [b, 'm r'], [u, 'u'], [t, 'w']]))}</div>
  <div style="flex:1"><h3>What it read</h3>${table(['', ''], [['Track', ['sound', 'm']], ['Of run', ['fabd973e', 'm']], ['Part', 'all of it'], ['Channel', ['0', 'm']]])}<h3>What it wrote</h3>${table(['', ''], [['Run', ['a6538129', 'm']], ['Track', ['f71abb80bff3e098', 'm']], ['Items', ['1 211', 'm']]])}</div></div>
  <div class="quiet">Not in the file: the producer’s commit, and when it ran.</div>`;

// ---- level 1, and the three levels side by side
const hover = () => `<div style="position:relative;width:400px;height:192px;border:1px solid var(--line)"><div class="lane" style="height:74px"><div class="head" style="width:150px;height:74px"><div style="left:8px;top:8px">${icon('events', V('orange'))}</div><div class="name" style="left:28px;top:8px">sound bursts</div><div class="fact" style="left:28px;top:24px">Burst</div><div style="right:6px;top:6px;color:var(--ink)">${icon('info')}</div></div><div class="body" style="width:250px;height:74px">${svg(250, 74, `<g transform="translate(-300 8)">${bursts(4000, 58)}</g>`)}</div></div>
  <div style="position:absolute;left:170px;top:82px;width:212px;background:var(--raised);border:1px solid var(--ink4);border-radius:2px;padding:7px 10px;font:12px/17px Sans"><div style="display:flex;gap:7px;align-items:center;font:600 13px Sans"><i class="sw" style="background:var(--orange)"></i>Burst<span class="mono" style="margin-left:auto;font-weight:700">1.0000</span></div><div class="mono dim" style="display:flex;justify-content:space-between"><span>3.409 302 s</span><span>45.51 ms</span></div>${[['rise', '0.188', 'ms'], ['energy', '73.1', 'µs'], ['centroid', '9 237', 'Hz']].map(([a, b, c]) => `<div style="display:grid;grid-template-columns:70px 60px auto;gap:6px"><span class="dim">${a}</span><span class="mono r">${b}</span><span class="mono dim">${c}</span></div>`).join('')}</div></div>`;
const mini = (t, s) => `<div style="width:300px;height:190px;border:1px solid var(--ink4);border-radius:4px;background:var(--surface);position:relative;overflow:hidden">${s}</div>`;
const placeMini = dock => mini('', svg(300, 190, [0, 1, 2, 3].map(i => R(0, i * 47, 60, 46, 'surface') + ln(`M60 ${i * 47 + 24}q15 -${12 + i * 5} 30 0t30 0 30 0 30 0 30 0 30 0 30 0 30 0`, 'blue', 'opacity=".6"') + ln(`M0 ${i * 47 + 46.5}H300`, 'line')).join('') + (dock ? R(180, 0, 120, 190, 'raised') + ln('M180.5 0V190', 'ink4') + T(190, 16, 'sound', 'ink') + R(190, 30, 98, 50, 'blue', 'opacity=".3"') + R(190, 92, 98, 6, 'line') + R(190, 106, 98, 6, 'line') : [[96, 22], [150, 78]].map(([x, y], i) => `<rect x="${x}" y="${y}" width="136" height="96" fill="var(--raised)" stroke="var(--ink4)"/>` + T(x + 8, y + 15, i ? 'sound bursts' : 'sound', 'ink') + R(x + 8, y + 24, 120, 36, i ? 'orange' : 'blue', 'opacity=".3"') + R(x + 8, y + 70, 120, 6, 'line')).join(''))));
const railMini = () => mini('', svg(300, 190, R(0, 0, 300, 24, 'raised') + T(10, 16, 'sound bursts', 'ink') + ln('M70 24V190', 'line') + ['Overview', 'Contents', 'Type', 'Storage', 'Made from', 'Time'].map((n, i) => (i === 3 ? R(0, 32 + i * 22, 70, 20, 'raised') + R(0, 32 + i * 22, 2, 20, 'accent') : '') + T(8, 46 + i * 22, n, i === 3 ? 'ink' : 'ink3')).join('') + R(82, 36, 206, 60, 'orange', 'opacity=".3"') + R(82, 106, 206, 8, 'grid') + R(272, 106, 2, 8, 'orange') + [126, 142, 158].map(y => R(82, y, 120, 6, 'line') + R(214, y, 74, 6, 'line')).join('')));
const boardMini = () => mini('', svg(300, 190, R(0, 0, 300, 24, 'raised') + T(10, 16, 'sound bursts', 'ink') + [[10, 34, 184, 66, 'Contents'], [202, 34, 88, 66, 'Type'], [10, 108, 88, 72, 'Made from'], [106, 108, 184, 72, 'Storage']].map(([x, y, w, h, n]) => `<rect x="${x}" y="${y}" width="${w}" height="${h}" fill="none" stroke="var(--line)"/>` + T(x + 6, y + 13, n, 'ink3') + R(x + 6, y + 22, w - 12, h - 30, 'orange', 'opacity=".22"')).join('')));

// ---- today's window, with where each line comes from
const today = (k, title, line, rows) => `<div class="ov sheet"><div style="padding:9px 12px 0"><b style="font:600 13px Sans">${title}</b><div class="dim" style="font:12px Sans">${line}</div></div><div class="g">${rows.map(r => typeof r === 'string' ? `<div class="h">${r}</div>` : `<span class="n">${r[0]}</span><span>${r[1]}</span><span class="src ${r[2] === 'fixed words' ? 'hard' : ''}">${r[2]}</span>`).join('')}</div></div>`;
const T_COMMON = (id, num) => [['file', 'recording', 'track'], ['id', id, 'store'], ['number', num, 'track']];
const TODAY = () => today('events', 'sound bursts', 'events · eventfull_core Burst', ['Track', ['label', 'sound bursts', 'track'], ['kind', 'events of spans', 'fixed words'], ['items', 'eventfull_core Burst', 'track'], ['input', 'key 0xa0d', 'track'], ['input.file', 'recording', 'track'], ['producer', 'bursts', 'track'], ['id', 'f71abb80bff3e098', 'store'], ['number', '1', 'track'], 'Clock', ['clock', 'file', 'track'], ['rate', '1 000 000 000 ticks/s', 'track'], 'Content', ['items', '1 211', 'store'], ['from', '0.503 s', 'store'], ['to', '45.232 s', 'store'], ['on disk', '31.7 kB', 'store'], ['chunks', '1', 'store'], 'Runs', ['run a6538129', 'closed, 1 211 items, …', 'fixed words'], 'Written by', ['producer', 'eventfull_bursts 0.129.1', 'record'], ['inputs', '1 runs read', 'fixed words']])
  + today('grid', 'sound spectrogram', 'grid · i16 as exact_units dB', ['Track', ['label', 'sound spectrogram', 'track'], ['kind', 'grid of 513 frequency cells a time step', 'fixed words'], ['items', 'i16 as exact_units dB', 'track'], ['input.file', 'recording', 'track'], ['id', 'a87450794dfeab8f', 'store'], ['number', '1', 'track'], 'Clock', ['clock', 'file', 'track'], ['rate', '1 000 000 000 ticks/s', 'track'], ['period', '8000000/3 ticks', 'track'], ['unit', 'exact_units dB', 'track'], 'Content', ['time steps', '16 975', 'store'], ['from', '0.002 s', 'store'], ['to', '45.266 s', 'store'], ['<b style="color:var(--led-crit)">on disk</b>', '<b style="color:var(--led-crit)">0 B</b>', 'wrong: 11.65 MB'], 'Written by', ['producer', 'eventfull_spectrogram 0.129.1', 'record'], ['inputs', '1 runs read', 'fixed words']]);

const cap = (t, p) => `<p class="what">${t}</p><p>${p}</p>`;
const rec = '<span class="rec">recommended</span>';
const PAGE = {
  index: () => `<h1>Track inspector</h1><p>Three steps from a lane to everything known about its track. All texts and numbers come from one real project: a 45 s recording, its spectrogram and its bursts.</p>
    <div class="cols" style="margin-top:16px"><div>${cap('1. Rest on the lane', 'The hover card: one item.')}${hover()}</div><div>${cap('2. Press i in the head', 'The overview: the whole track at a glance.')}${ov('events', { hot: 'type' })}</div></div>
    <div style="margin-top:26px">${cap('3. Press a line, or Inspect', 'The inspector window, open at that line. It is a window of its own and stays while the lanes move.')}${win('events', 'Contents', contentsEvents())}</div>
    <div class="q"><b>Q282</b>How is the inspector laid out?</div><div class="cols"><div>${cap('A. Sections at the left ' + rec, 'One subject at a time, with room for its figure.')}${railMini()}</div><div>${cap('B. Everything on one board', 'All seen at once, each figure small.')}${boardMini()}</div></div>
    <div class="q"><b>Q285</b>Where does the inspector live?</div><div class="cols"><div>${cap('A. A window of its own ' + rec, 'It stays while the lanes move, and two can stand side by side.')}${placeMini(false)}</div><div>${cap('B. A docked panel', 'Always in the same place; it takes width from the lanes.')}${placeMini(true)}</div></div>`,
  overview: () => `<h1>Overview</h1><p>What the i button opens. The same places for every kind of track: picture, three numbers, one line per section. The kind only changes the picture and the numbers.</p>
    <div class="cols" style="margin-top:14px">${['events', 'series', 'grid'].map(k => `<div>${cap({ events: 'Events', series: 'Series', grid: 'Grid' }[k], { events: 'Every item where it happened.', series: 'The whole recording.', grid: 'The whole heat map.' }[k])}${ov(k)}</div>`).join('')}</div>
    <div class="q"><b>Q283</b>What comes first?</div><div class="cols"><div>${cap('A. The picture ' + rec, 'The track is recognised before a word is read.')}${ov('events')}</div><div>${cap('B. The numbers', 'More facts, nothing to recognise.')}${ovB('events')}</div></div>`,
  type: () => `<h1>Type</h1><p>What one item, sample or cell is. Names, texts and units are read from the type saved in the file, so a new type needs no code here.</p><div style="margin-top:14px">${win('events', 'Type', tabs('Structure') + typeEvents())}</div><div style="margin-top:26px">${cap('The second tab: ww_self', 'The type as the file keeps it, field by field, for whoever writes or debugs a type.')}${win('events', 'Type', tabs('ww_self') + typeSelf())}</div>
    <div class="cols" style="margin-top:26px">${small('A series: sound', [['Sample', ['i16', 'm'], 'signed, 16 bit'], ['Channels', ['1', 'm'], ''], ['Sample every', ['5.208 µs', 'm'], '15625/3 ticks, exactly'], ['Unit', ['–', 'm'], 'the track names none'], ['Summaries', ['–', 'm'], 'none kept in this track']])}${small('A grid: sound spectrogram', [['Cell', ['i16', 'm'], 'steps of 0.1 dB'], ['Frequency', ['513', 'm'], '0 to 96 kHz, every 187.5 Hz'], ['Column every', ['2.667 ms', 'm'], '8000000/3 ticks, exactly'], ['Chunk', ['4 × 1 016', 'm'], 'cells of frequency × time'], ['Summaries', ['least, most, sum', 'm'], 'from 64 columns up']])}</div>`,
  contents: () => `<h1>Contents</h1><p>What is in the track, one figure per kind.</p>${['events', 'series', 'grid'].map(k => `<div style="margin-top:18px">${win(k, 'Contents', { events: contentsEvents, series: contentsSeries, grid: contentsGrid }[k]())}</div>`).join('')}
    <div class="q"><b>Q286</b>When is the spread of a whole track computed?</div><p>The bars and the least, middle and most values need every item read. That is instant here and takes seconds in a track of hours.</p><div class="cols"><div style="width:420px">${cap('A. When Contents opens ' + rec, 'In the background: the figures fill in, with the part read so far and Cancel.')}</div><div style="width:420px">${cap('B. Only on a button', 'Nothing is read before it is asked for; the section opens half empty.')}</div></div>`,
  storage: () => `<h1>Storage</h1><p>Where the track’s bytes are, and what they cost.</p>${cap('Sound', 'The file leads, and carries the time: a chunk says when it starts. Chunk 7 is pointed at, and lights up in both pictures.')}${win('series', 'Storage', storageC('series', 6))}
    <div style="margin-top:26px">${cap('Spectrogram', 'It was computed after the recording, so its times start again at 0 further down the file. Under it the levels of its summaries.')}${win('grid', 'Storage', storageC('grid', -1))}</div>
    <div style="margin-top:26px">${cap('Bursts', 'One small chunk near the end of the file.')}${win('events', 'Storage', storageC('events', -1))}</div>
    <div class="q">A chunk’s states</div><p>This project has only the first. The others are drawn so that the shape tells them apart, not the colour alone.</p>${signs()}`,
  provenance: () => `<h1>Made from</h1><p>The chain from the first recording to this track, and the settings that shaped it. A box opens that track’s inspector. A thin red edge marks the track looked at. Settings read like this once a run saves their type (step B1).</p><div style="margin-top:14px">${win('events', 'Made from', madeFrom())}</div>`,
  today: () => `<h1>Today</h1><p>The window behind the i button now, its lines written by today’s rules for two of the same tracks. The right column says where each line comes from.<br>Left out: the rows of memory, which change from moment to moment, and the grid’s scale and runs.</p><div class="cols" style="margin-top:14px">${TODAY()}</div>`,
};
const NAV = [['index', 'Start'], ['overview', 'Overview'], ['contents', 'Contents'], ['type', 'Type'], ['storage', 'Storage'], ['provenance', 'Made from'], ['today', 'Today']];
const here = document.documentElement.dataset.page;
document.body.innerHTML = `<div class="cap nav" style="margin-bottom:12px">${NAV.map(([p, t]) => `<a class="${p === here ? 'here' : ''}" href="${p}.html${light ? '?light' : ''}">${t}</a>`).join('')}<a href="${light ? '?' : '?light'}">${light ? 'dark' : 'light'}</a></div>` + PAGE[here]();
