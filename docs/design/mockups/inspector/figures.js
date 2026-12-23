// Figures drawn from the numbers in data.js. Mockup only: nothing here is the app's code. Icons and lights come from ../track-heads/heads.js.
const light = new URLSearchParams(location.search).has('light');
document.documentElement.className = light ? 'light' : 'dark';
const HEAT = light ? [[255, 247, 243], [252, 197, 192], [247, 104, 161], [174, 1, 126], [73, 0, 106]] : [[0, 0, 4], [59, 15, 112], [140, 41, 129], [222, 73, 104], [254, 159, 109]];
const DUR = 45.27, S = 1e9;
const V = c => `var(--${c})`;
const n0 = x => String(Math.round(x)).replace(/\B(?=(\d{3})+$)/g, '\u2009').replace('-', '−');
const fx = (x, d) => x.toFixed(d).replace('-', '−');
const size = b => b < 1e3 ? [String(b), 'B'] : b < 1e6 ? [fx(b / 1e3, 1), 'kB'] : [fx(b / 1e6, 2), 'MB'];
const sz = b => size(b).join(' ');
const svg = (w, h, s) => `<svg width="${w}" height="${h}">${s}</svg>`;
const T = (x, y, s, c = 'ink3', o = '') => `<text x="${x}" y="${y}" fill="${V(c)}" ${o}>${esc(s)}</text>`;
const R = (x, y, w, h, c, o = '') => `<rect x="${x.toFixed(2)}" y="${y.toFixed(2)}" width="${Math.max(0, w).toFixed(2)}" height="${Math.max(0, h).toFixed(2)}" fill="${V(c)}" ${o}/>`;
const ln = (d, c, o = '') => `<path d="${d}" fill="none" stroke="${V(c)}" ${o}/>`;
const END = 'text-anchor="end"', MID = 'text-anchor="middle"', SANS = 'class="s"';
const legend = l => `<div class="lg">${l.map(([c, t]) => `<span><i style="background:${V(c)}"></i>${t}</span>`).join('')}</div>`;

// time under a figure of width w, its ends written
const axis = (w, y, x0 = 0) => [0, 10, 20, 30, 40].filter(t => t < 40 || w > 600).map(t => ln(`M${x0 + t / DUR * w} ${y}v4`, 'ink4') + T(x0 + t / DUR * w + (t ? 0 : 1), y + 14, t ? t : '0 s', 'ink3', t ? MID : '')).join('') + T(x0 + w, y + 14, '45.27 s', 'ink3', END);

// the recording's envelope: least, most and rms of 1 200 columns; the scale keeps the loudest sample at the edge, or cuts at `full`
function wave(w, h, full = 32768) {
  const k = D.wave.length / w, m = h / 2, y = v => m - Math.max(-1, Math.min(1, v / full)) * (m - 1); let a = '', r = '';
  for (let x = 0; x < w; x++) {
    let lo = 0, hi = 0, q = 0; for (let i = Math.floor(x * k); i < Math.min(D.wave.length, Math.max(Math.floor(x * k) + 1, (x + 1) * k)); i++) { const [l, u, s] = D.wave[i]; lo = Math.min(lo, l); hi = Math.max(hi, u); q = Math.max(q, s); }
    a += `M${x + .5} ${y(hi).toFixed(1)}V${(y(lo) + .6).toFixed(1)}`; r += `M${x + .5} ${y(q).toFixed(1)}V${y(-q).toFixed(1)}`;
  }
  return ln(a, 'blue', 'opacity=".55"') + ln(r, 'blue');
}
// the grid's cells averaged over 480 × 120 pixels, painted on a canvas once and used as a picture
let heatUrl;
function heat(w, h, x = 0, y = 0) {
  if (!heatUrl) {
    const c = document.createElement('canvas'), g = c.getContext('2d'); c.width = D.hw; c.height = D.hh; const im = g.createImageData(D.hw, D.hh);
    for (let r = 0; r < D.hh; r++) for (let k = 0; k < D.hw; k++) {
      let q = D.heat.charCodeAt(r * D.hw + k); if (q === 122) q = 92; // the backslash is kept as z
      const v = Math.max(0, Math.min(.999, (q - 40 - 6) / 46)) * 4, i = Math.floor(v), f = v - i, o = ((D.hh - 1 - r) * D.hw + k) * 4;
      for (let j = 0; j < 3; j++) im.data[o + j] = HEAT[i][j] + (HEAT[i + 1][j] - HEAT[i][j]) * f; im.data[o + 3] = 255;
    }
    g.putImageData(im, 0, 0); heatUrl = c.toDataURL();
  }
  return `<image href="${heatUrl}" x="${x}" y="${y}" width="${w}" height="${h}" preserveAspectRatio="none"/>`;
}
// bursts as items: every one a bar from its start to its end, its height its peak on a log scale
const bursts = (w, h) => D.bursts.map(([t, d, p]) => { const k = Math.max(.06, (Math.log10(p) + 2.45) / 2.45); return R(t / 1e3 / DUR * w, h - k * h, Math.max(.7, d / 1e3 / DUR * w), k * h, 'orange', 'opacity=".75"'); }).join('');
const perSecond = (w, h) => { const m = Math.max(...D.rate); return D.rate.map((v, i) => R(i / DUR * w, h - v / m * h, w / DUR - 1, v / m * h, 'orange')).join(''); };

// a distribution over a log axis, with marks at the middle value and the 95th percentile
function dist(f, w, h, c = 'orange') {
  const m = Math.max(...f.hist.h), n = f.hist.h.length, at = v => (Math.log(v) - Math.log(f.hist.lo)) / (Math.log(f.hist.hi) - Math.log(f.hist.lo)) * w;
  return f.hist.h.map((v, i) => R(i / n * w, h - Math.sqrt(v / m) * (h - 2), w / n - .6, Math.sqrt(v / m) * (h - 2), c, 'opacity=".8"')).join('') + ln(`M0 ${h - .5}H${w}`, 'line') + ln(`M${at(f.p50).toFixed(1)} 0V${h}`, 'ink') + ln(`M${at(f.p95).toFixed(1)} 0V${h}`, 'ink3', 'stroke-dasharray="2 2"');
}

// ---- the file: who owns each 6.5 kB of it, in 2 880 cells
const OWN = [['ink2', 'records and types'], ['blue', 'sound'], ['mag', 'spectrogram'], ['violet', 'its summaries'], ['orange', 'bursts'], ['orange', ''], ['ink4', 'index'], ['ink2', '']];
const MINE = { events: [4, 5], series: [1], grid: [2, 3] };
function strip(w, h, kind) { // the file as one line, this track's part in its colour
  let s = R(0, 0, w, h, 'line'), n = D.map.length;
  for (let i = 0; i < n;) { let j = i; while (j < n && D.map[j] === D.map[i]) j++; const k = +D.map[i], mine = MINE[kind].includes(k); if (mine) s += R(i / n * w, 0, Math.max(1.5, (j - i) / n * w), h, OWN[k][0]); i = j; }
  if (kind === 'events') s += R(18224382 / D.file * w, 0, 2, h, 'orange');
  return s;
}
function fileMap(w, rows, rh, kind) { // the file as lines of text: 1.05 MB a row
  const per = D.map.length / rows; let s = '';
  for (let r = 0; r < rows; r++) {
    const m = D.map.slice(r * per, (r + 1) * per);
    for (let i = 0; i < per;) { let j = i; while (j < per && m[j] === m[i]) j++; const k = +m[i], o = MINE[kind].includes(k) ? 1 : .28; s += R(60 + i / per * w, r * (rh + 3), (j - i) / per * w, rh, OWN[k][0], `opacity="${k === 6 || k === 0 || k === 7 ? .8 : o}"`); i = j; }
    s += T(52, r * (rh + 3) + rh - 3, fx(r * D.file / rows / 1e6, 1), 'ink3', END);
  }
  return s;
}

function pieces(kind) { // this track's chunks in the file: [first byte, bytes, start in s]
  if (kind === 'series') return D.series.map(b => [b[0], b[1], b[2] / S]);
  if (kind === 'events') return [[18224382, 31771, .50377]];
  const cell = D.file / D.map.length, own = [...D.map].flatMap((c, i) => c === '2' ? [i] : []), all = D.tiles.reduce((a, t) => a + t[3], 0); let n = 0;
  return D.tiles.map(t => { const a = own[Math.floor(n / all * own.length)] * cell; n += t[3]; return [a, own[Math.min(own.length - 1, Math.floor(n / all * own.length) - 1)] * cell + cell - a, t[0] / S]; }); // a column's 129 chunks lie together
}
function fileTimes(w, rows, rh, kind, hot) { // the chunks' numbers and times written into fileMap
  const row = D.file / rows, X = b => 60 + (b % row) / row * w, Y = b => Math.floor(b / row) * (rh + 3);
  return pieces(kind).map(([a, n, t], i) => {
    const x = X(a), y = Y(a), tight = 60 + w - x < 62; let s = '';
    if (kind === 'events') return T(x - 6, y + rh - 5, '0.5 to 45.2 s', 'ink', END);
    if (i === hot) for (let b = a; b < a + n;) { const e = Math.min(a + n, (Math.floor(b / row) + 1) * row); s += `<rect x="${X(b).toFixed(1)}" y="${Y(b) + .5}" width="${((e - b) / row * w).toFixed(1)}" height="${rh - 1}" fill="var(--ink)" fill-opacity=".45" stroke="var(--ink)" stroke-width="1.5"/>`; b = e; }
    if (n / row * w < 70) return s + R(x, y, 1.5, rh, 'bg'); // no room for its label: the line alone, the rest on hover
    const lx = tight ? 65 : x + 6, ly = y + rh - 5 + (tight ? rh + 3 : 0);
    return s + R(x, y, 1.5, rh, 'bg') + T(lx, ly, i + 1, 'bg', 'style="font-weight:700"') + T(lx + (i > 8 ? 20 : 14), ly, `${fx(t, 1)} s`, 'bg');
  }).join('');
}
