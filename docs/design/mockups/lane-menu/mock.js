// The lane menu's mockups, drawn from one description of each lane kind. No app code: a picture that answers clicks.
"use strict";

// ---- small helpers -------------------------------------------------------------------------------------------------
function el(tag, attrs = {}, ...kids) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (k === "on") e.addEventListener("click", v);
    else if (k === "hover") e.addEventListener("mouseenter", v);
    else if (k === "html") e.innerHTML = v;
    else if (v !== undefined && v !== false) e.setAttribute(k, v);
  }
  for (const kid of kids.flat(Infinity)) if (kid !== null && kid !== undefined && kid !== false) e.append(kid);
  return e;
}
const svg = (w, h, inner) => `<svg width="${w}" height="${h}" viewBox="0 0 ${w} ${h}" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round">${inner}</svg>`;
const pic = (name) => el("span", { html: PICS[name], style: "display:inline-flex" });
const PICS = {
  // draw as
  line: svg(22, 12, '<path d="M1 9 L6 3 L10 8 L15 2 L21 7"/>'),
  marks: svg(22, 12, '<path d="M3 2v8M8 2v8M11 2v8M18 2v8"/>'),
  bands: svg(22, 12, '<rect x="1" y="3" width="8" height="6" rx="1"/><rect x="12" y="3" width="9" height="6" rx="1" fill="currentColor"/>'),
  icons: svg(22, 12, '<circle cx="4" cy="6" r="3"/><path d="M4 6l2-2"/><circle cx="16" cy="6" r="3"/><path d="M16 6v-3"/>'),
  both: svg(22, 14, '<circle cx="4" cy="3.4" r="2.2"/><circle cx="11" cy="3.4" r="2.2"/><circle cx="18" cy="3.4" r="2.2"/><path d="M1 12l5-3 5 3 5-3 5 2"/>'),
  heat: svg(22, 12, '<path d="M2 2h3M8 2h3M14 2h6M2 6h6M11 6h3M17 6h3M2 10h3M8 10h6" stroke-width="2.4" stroke-linecap="butt"/>'),
  // channels
  auto: svg(22, 12, '<path d="M4 10L7 2l3 8M5 7.4h4"/><path d="M13 9l3-5 4 3"/>'),
  over: svg(22, 12, '<path d="M1 9L7 3l7 6 7-5"/><path d="M1 4l7 5 6-6 7 6" opacity=".5"/>'),
  stack: svg(22, 14, '<path d="M1 4.5l5-3 5 3 5-3 5 3"/><path d="M1 12.5l5-3 5 3 5-3 5 3" opacity=".5"/>'),
  // the cursor between two samples
  held: svg(30, 14, '<path d="M4 10h18" stroke-dasharray="1.5 2.5"/><circle cx="4" cy="10" r="2" fill="currentColor"/><circle cx="27" cy="3" r="1.6"/><path d="M16 0v14" stroke="#f24c44"/>'),
  interp: svg(30, 14, '<path d="M4 10L27 3"/><circle cx="4" cy="10" r="1.6"/><circle cx="27" cy="3" r="1.6"/><path d="M16 0v14" stroke="#f24c44"/><circle cx="16" cy="6.4" r="2" fill="currentColor"/>'),
  neigh: svg(30, 14, '<circle cx="4" cy="10" r="2" fill="currentColor"/><circle cx="27" cy="3" r="2" fill="currentColor"/><path d="M16 0v14" stroke="#f24c44"/>'),
  // analyses
  spectrogram: svg(22, 16, '<path d="M2 13h3M8 13h3M14 13h6M2 8h6M11 8h3M17 8h3M2 3h3M8 3h6" stroke-width="3" stroke-linecap="butt"/>'),
  spectrum: svg(22, 16, '<path d="M1 14h20M3 14V9M7 14V3M11 14v-4M15 14V6M19 14v-2"/>'),
  bursts: svg(22, 16, '<path d="M1 8h4l1-6 2 12 2-9 1 5 1-2h3l1-4 2 8 1-4h2"/>'),
  xy: svg(22, 16, '<path d="M4 1v13h16"/><path d="M7 11c0-9 11-9 9-3s-9 2-4-3"/>'),
  split: svg(22, 16, '<path d="M1 8h6M7 8l4-5h9M7 8l4 5h9"/>'),
  rate: svg(22, 16, '<path d="M1 14h3V9h4V4h4v6h4V7h5"/>'),
  table: svg(22, 16, '<rect x="2" y="2" width="18" height="12" rx="1.5"/><path d="M2 6h18M2 10h18M8 2v12"/>'),
  histogram: svg(22, 16, '<path d="M2 14h18M4 14v-3M8 14V6M12 14V2M16 14V8"/>'),
  filter: svg(22, 16, '<path d="M4 2h14l-5 6v5l-4 1.5V8z"/>'),
  comment: svg(22, 16, '<path d="M3 2h16v9H10l-4 3v-3H3z"/>'),
  // window shapes, the ends of the axis, the header's tools
  rect: svg(22, 12, '<path d="M2 11V2h18v9"/>'),
  hann: svg(22, 12, '<path d="M1 11c6 0 6-9 10-9s4 9 10 9"/>'),
  harris: svg(22, 12, '<path d="M1 11c8 0 8-9 10-9s2 9 10 9"/>'),
  up: svg(12, 14, '<path d="M6 13V2M2.5 5.5L6 2l3.5 3.5"/>'),
  down: svg(12, 14, '<path d="M6 1v11M2.5 8.5L6 12l3.5-3.5"/>'),
  pin: svg(14, 14, '<path d="M4.5 1.5h5M5.5 1.5v4L3.5 8.5h7l-2-3v-4M7 8.5v4.5"/>'),
  eye: svg(16, 14, '<path d="M1.5 7S4 2.8 8 2.8 14.5 7 14.5 7 12 11.2 8 11.2 1.5 7 1.5 7z"/><path d="M2.5 12.5l11-11"/>'),
  open: svg(16, 14, '<path d="M1.5 7S4 2.8 8 2.8 14.5 7 14.5 7 12 11.2 8 11.2 1.5 7 1.5 7z"/><circle cx="8" cy="7" r="1.8"/>'),
  lock: svg(14, 14, '<rect x="2.5" y="6" width="9" height="6.5" rx="1"/><path d="M4.5 6V4a2.5 2.5 0 015 0v2"/>'),
  size: svg(14, 14, '<path d="M2 2h10M2 12h10M7 4v6M5.3 5.5L7 3.8l1.7 1.7M5.3 8.5L7 10.2l1.7-1.7"/>'),
  trash: svg(14, 14, '<path d="M2.5 4h9M5.5 4V2.3h3V4M3.7 4l.6 8h5.4l.6-8"/>'),
  play: svg(14, 14, '<path d="M4 2.5l7 4.5-7 4.5z"/>'),
  caret: svg(18, 16, '<path d="M2 11l5-5 4 3 5-6"/><path d="M9 1v14" stroke="#f24c44"/>'),
  look: svg(18, 16, '<path d="M2 12L6 5l4 5 3-6 3 5"/><path d="M2 15h14"/>'),
  num: svg(18, 16, '<path d="M4 4l2-1.5V13M10.5 5a2.2 2.2 0 114 1.4L10.5 13h4.5"/>'),
  flask: svg(18, 16, '<path d="M7 2h4M8 2v4l-4.5 7.5h11L10 6V2"/>'),
  lane: svg(18, 16, '<rect x="2" y="3" width="14" height="4" rx="1"/><rect x="2" y="10" width="14" height="4" rx="1"/>'),
  knobs: svg(18, 16, '<path d="M2 4h14M2 8h14M2 12h14"/><circle cx="6" cy="4" r="1.7" fill="currentColor"/><circle cx="12" cy="8" r="1.7" fill="currentColor"/><circle cx="8" cy="12" r="1.7" fill="currentColor"/>'),
  arrow: svg(10, 10, '<path d="M3.5 1.5L7 5 3.5 8.5"/>'),
};

// eventfull's palette and colour maps
const HUES = [["blue", "#63b1fd"], ["orange", "#fdb12c"], ["green", "#75b46c"], ["purple", "#b94dfb"], ["olive", "#d5ec6e"], ["sky", "#3499ba"],
  ["vermilion", "#fe701b"], ["teal", "#78f1f8"], ["magenta", "#d266a1"], ["violet", "#9983e9"], ["brown", "#a3876e"], ["grey", "#b0bbc9"],
  ["fault red", "#ff2041"], ["fault pink", "#ff8b9a"], ["fault rose", "#fec4b5"]];
const MAPS = {
  magma: "#000004,#1c1044,#4f127b,#812581,#b5367a,#e55064,#fb8761,#fec287,#fcfdbf", "red-purple": "#fff7f3,#fcc5c0,#f768a1,#ae017e,#49006a",
  viridis: "#440154,#3e4a89,#26828e,#35b779,#b4de2c,#fde725", inferno: "#000004,#4b0c6b,#a52c60,#ed6925,#f7d03c,#fcffa4",
  plasma: "#0d0887,#7301a8,#bd3786,#ed7953,#fdc926,#f0f921", cividis: "#00204d,#575c6d,#8a8779,#c4b56c,#ffea46", grey: "#000,#fff",
};
const strip = (m) => `background:linear-gradient(90deg,${MAPS[m]})`;

// The stops the bursts' submenus offer today.
const BURSTS = { on: ["None", "6 dB", "9 dB", "12 dB", "15 dB", "18 dB", "24 dB"], off: ["0 dB", "3 dB", "6 dB", "9 dB", "12 dB"], short: ["100 µs", "250 µs", "500 µs", "1 ms", "2 ms", "5 ms"], long: ["100 ms", "250 ms", "500 ms", "1 s", "2 s", "5 s"], gap: ["1 ms", "2 ms", "3 ms", "5 ms", "10 ms", "20 ms", "50 ms"] };

// The settings of a computed lane that compute it again.
const RESULT_KEYS = ["fft", "overlap", "window", "engine", "fch", "on", "below", "short", "long", "gap"];

// ---- the lane kinds ------------------------------------------------------------------------------------------------
const S = "series", E = "events", G = "grid";
const KINDS = [
  { id: "series", title: "Series", name: "3V3 rail", sub: "series · f32 · V", shape: S, ch: 1, hue: 5, as: "line", value: "3.30127", today: "series.png" },
  { id: "series-of-n", title: "Series of N", name: "Mic", sub: "sound · i16 · 2 channels · 48 kHz", shape: S, ch: 2, sound: true, hue: 9, as: "line", value: "0.68213", today: "series-of-n.png" },
  { id: "heat-map", title: "Heat map", name: "Mic spectrogram", sub: "heat map · 2049 bins to 24 kHz", shape: G, hue: 0, as: "heat", value: "-37.2184", result: "spectrogram", today: "heat-map.png" },
  { id: "events", title: "Events", name: "app.log", sub: "events · log lines", shape: E, hue: 2, as: "marks", value: "12.8046" },
  { id: "states", title: "States", name: "link state", sub: "events · states", shape: E, states: true, hue: 7, as: "bands", value: "1.25000" },
  { id: "spans", title: "Spans", name: "Mic bursts", sub: "events · spans, overlapping", shape: E, rows: true, hue: 6, as: "bands", value: "0.25031", result: "bursts" },
  { id: "can", title: "I2C / CAN", name: "can0 frames", sub: "events · CAN frames · 500 kbit/s", shape: E, hue: 8, as: "marks", value: "24.1875", today: "can.png" },
  { id: "packets", title: "Video packets", name: "cam0 packets", sub: "events · H.264 packets", shape: E, rows: true, moves: true, hue: 3, as: "marks", value: "41.6670" },
  { id: "clips", title: "Edit track", name: "V1", sub: "edit track · 12 clips", shape: E, clips: true, hue: 1, as: "bands", value: "2.04000" },
  { id: "comments", title: "Comments (a view lane)", name: "Comments", sub: "view · 3 threads, 1 not placed", view: true, rows: true, hue: 11, as: "bands", value: "0" },
];
const plural = (k) => k.view ? "a view lane" : k.shape === S ? "a series" : k.shape === G ? "a heat map" : k.clips ? "an edit track" : "an events lane";

// Why an item does nothing on a lane: `never` for its kind, or `now` for its state. The words are the app's own where it has them.
function off(k, item, st) {
  const never = (why) => ({ never: true, why }), now = (why) => ({ never: false, why });
  if (k.view && ["form", "sizes", "channels", "time", "colour", "map", "levels", "flip", "digits", "from", "width", "cursor"].includes(item)) return never("A view lane draws the view's own content: it has no track.");
  switch (item) {
    case "form": return k.shape === G ? never("A heat map draws its levels as cells: only a series or an events lane draws as icons.")
      : k.clips ? never("Only a series or an events track draws as icons: an edit track draws its clips.") : null;
    case "sizes": return off(k, "form", st) ? never("Only a lane that draws as icons has an icon row.")
      : st.form !== 2 ? now("Only a lane drawn as icons and data has two rows: choose Both above.") : null;
    case "channels": return k.shape === E ? never("An events lane has no channels.") : k.shape === G ? never("A heat map draws its channels as cells.")
      : k.ch < 2 ? never("One value per sample: nothing to overlay or split.") : null;
    case "rows": return k.rows ? null : k.shape === E && !k.clips ? now("Its items do not overlap: the lane draws them in one row.") : never("Only items that overlap take rows.");
    case "time": return k.moves ? null : k.shape === S ? never("A series lane draws samples at their ticks.") : k.shape === G ? never("A heat map draws time steps at their ticks.")
      : never("Its items show at their start: their decoder gives no other time.");
    case "colour": return k.shape === G ? never("A heat map draws its levels in its colour map, not in a lane colour.") : null;
    case "map": case "flip": return k.shape === G ? null : never("Only a heat map draws levels in a colour map.");
    case "levels": return k.shape === G ? null : never("Only a heat map in decibels has a span of levels.");
    case "digits": return k.shape === G ? never("A heat map writes its levels to three digits.") : k.clips ? never("An edit track writes no values.") : null;
    case "from": return k.shape === S ? null : never(k.shape === G ? "A heat map writes its levels to three digits." : "An events lane counts a decoded float's digits at the float itself.");
    case "width": return k.shape === S ? null : never(k.shape === G ? "A heat map writes its levels to three digits." : "An events lane's decoder writes its own labels.");
    case "cursor": return k.shape === S ? null : never(k.shape === G ? "A heat map reads the level under the pointer, not at the cursor." : "An events lane has no value between its items.");
    case "sync": return k.clips ? null : never("Only an edit track holds clips a ripple can move.");
    default: return null;
  }
}
const NAMES = { form: "Draw as", sizes: "Row sizes", channels: "Channels", rows: "Rows", time: "Placed at", colour: "Colour", map: "Colour map", levels: "Levels", flip: "Low end",
  digits: "Digits", from: "Count over", width: "Width", cursor: "At cursor", sync: "Sync lock" };
const LOOK = ["form", "sizes", "channels", "rows", "time", "colour", "map", "levels", "flip"], NUMBERS = ["digits", "from", "width", "cursor"];

// What a host offers: each keeps its place, a row for samples and a row for events.
const ANALYSES = [
  ["spectrogram", "Spectrogram", S], ["spectrum", "Spectrum", S], ["bursts", "Bursts", S], ["xy", "XY with ▸", S], ["split", "Split", S],
  ["rate", "Rate", E], ["table", "Table", E], ["histogram", "Histogram", E], ["filter", "Filter", E], ["heat", "Heat map", E],
];
const TIPS = {
  spectrogram: "Computes this sound's spectrogram in the background, as a heat-map lane right under it.", spectrum: "Opens the Spectrum view of this sound: its level against frequency.",
  bursts: "Finds the bursts of this series (cracks, clicks, hits), as an events lane right under it.", xy: "Opens the XY view: this lane's first channel across, the one you pick up.",
  split: "Makes a track of each channel, saved with the project.", rate: "Counts this lane's events per window, as a series lane under it.", table: "Opens this lane's events as a table.",
  histogram: "Opens the distribution of a number, the durations or the gaps.", filter: "Keeps the events whose field is in a range, as a lane under it.", heat: "Counts the events per bin of a field and per window.",
};
function analysisOff(k, [id, , needs]) {
  if (k.view) return "A view lane has no track to analyse.";
  if (k.clips) return "An edit track holds clips, not samples or events.";
  if (k.shape !== needs) return needs === S ? "Needs samples: a series or a sound lane." : "Needs events: this lane has none.";
  if ((id === "spectrogram" || id === "spectrum") && !k.sound) return "Needs a sound: a series at a steady rate, in full scale.";
  if (id === "split" && k.ch < 2) return "This lane has one channel: nothing to split.";
  if (id === "filter" || id === "heat") return "Only the command session.analyses.start makes one today: it names the field and its range or bins.";
  return null;
}

// ---- the page's tooltip --------------------------------------------------------------------------------------------
const tip = el("div", { id: "tip" });
function tipped(e, text, why) {
  e.addEventListener("mousemove", (ev) => {
    ev.stopPropagation();
    tip.innerHTML = why ? `<b>Off:</b> ${why}${text ? `\n${text}` : ""}` : text;
    tip.style.display = "block";
    tip.style.left = `${Math.min(ev.clientX + 14, innerWidth - 312)}px`;
    tip.style.top = `${Math.min(ev.clientY + 16, innerHeight - tip.offsetHeight - 8)}px`;
  });
  e.addEventListener("mouseleave", () => { tip.style.display = "none"; });
  return e;
}

// ---- the controls, shared by the three designs ---------------------------------------------------------------------
class Menu {
  constructor(design, kind, preset = {}) {
    this.k = kind; this.design = design;
    this.st = { form: 0, channels: 0, rows: 8, all: false, time: 0, hue: kind.hue, own: false, map: "magma", span: 2, flip: false, digits: 3, from: 0, width: 0, cursor: 0, sync: true,
      pin: !!kind.view, sized: false, split: 32, more: false, fft: 4, overlap: 2, window: 1, engine: 0, fch: 0, on: 3, below: 2, long: 3, short: 3, gap: 1, open: null, tab: null, done: kind.id === "heat-map" ? 0.38 : 1, ...preset };
    this.root = el("div");
    this.draw();
  }
  set(change) {
    Object.assign(this.st, change);
    if (this.k.result && Object.keys(change).some((key) => RESULT_KEYS.includes(key))) this.compute();
    this.draw();
  }
  // A changed setting computes the lane again: the pie fills, as on the lane's head.
  compute() {
    clearInterval(this.timer);
    this.st.done = 0;
    this.timer = setInterval(() => {
      this.st.done = Math.min(1, this.st.done + 0.02);
      if (this.st.done >= 1) clearInterval(this.timer);
      this.root.querySelectorAll("[data-pie]").forEach((e) => e.replaceWith(e.dataset.pie === "words" ? this.words() : this.pie()));
    }, 60);
  }
  // The lane head's own mark: the share done fills clockwise from the top; a tick once it is done.
  pie() {
    const f = this.st.done, a = 2 * Math.PI * f, x = 5 + 5 * Math.sin(a), y = 5 - 5 * Math.cos(a);
    const inner = f >= 1 ? '<path d="M2 5.2L4 7.6 8 2.6" stroke="var(--ink3)" stroke-width="1.5" fill="none"/>'
      : `<circle cx="5" cy="5" r="4.25" fill="none" stroke="var(--ink4)" stroke-width="1.5"/><path d="M5 5V0A5 5 0 ${f > 0.5 ? 1 : 0} 1 ${x} ${y}Z" fill="var(--accent)"/>`;
    return tipped(el("span", { "data-pie": "mark", class: "pie", html: `<svg width="10" height="10" viewBox="0 0 10 10">${inner}</svg>` }), f >= 1 ? "done" : `computing: ${Math.round(100 * f)} %`);
  }
  words() { return el("span", { "data-pie": "words" }, this.st.done >= 1 ? "done; a change computes it again" : `computing: ${Math.round(100 * this.st.done)} %`); }
  draw() { tip.style.display = "none"; this.root.replaceChildren(this[this.design]()); }
  off(item) { return off(this.k, item, this.st); }

  row(item, label, control, text) {
    const o = item && this.off(item);
    return tipped(el("div", { class: `row${o ? " off" : ""}` }, el("div", { class: "lb" }, label), el("div", { class: "ct" }, control)), text, o && o.why);
  }
  seg(key, options, mono) {
    return el("div", { class: `seg${mono ? " mono" : ""}` }, options.map(([p, t, tipText], i) => {
      const cell = el("div", { class: this.st[key] === i ? "on" : "", on: () => this.set({ [key]: i }) }, p && pic(p), t);
      return tipText ? tipped(cell, tipText) : cell;
    }));
  }
  slide(key, stops) {
    const n = stops.length - 1, at = (100 * this.st[key]) / n;
    return el("div", { class: "slide", on: (e) => { const b = e.currentTarget.getBoundingClientRect(); this.set({ [key]: Math.max(0, Math.min(n, Math.round((n * (e.clientX - b.left)) / b.width))) }); } },
      el("div", { class: "rail" }), stops.map((_, i) => el("div", { class: "stop", style: `left:${(100 * i) / n}%` })), el("div", { class: "fill", style: `width:${at}%` }), el("div", { class: "h", style: `left:${at}%` }));
  }

  form() {
    const own = this.k.shape === S ? "Line" : this.k.shape === G ? "Cells" : this.k.as === "bands" ? "Bands" : "Marks";
    return this.row("form", "Draw as", this.seg("form", [[this.k.as, own, "As its kind draws it. The default."], ["icons", "Icons", "Small icons of the value at regular times, like a video's thumbnails."], ["both", "Both", "A row of icons over the data, on one time axis with one cursor."]]));
  }
  sizes() {
    const st = this.st, data = 117;
    return this.row("sizes", "Row sizes", el("div", { class: "split", on: (e) => { const b = e.currentTarget.getBoundingClientRect(); this.set({ split: Math.max(16, Math.min(110, Math.round((149 * (e.clientX - b.left)) / b.width))) }); } },
      el("div", { class: "a", style: `width:${(100 * st.split) / (data + 32)}%` }, `${st.split}`), el("div", { style: "flex:1" }, `data ${data + 32 - st.split} pt`)), "The icon row's and the data row's sizes: drag the line between them.");
  }
  channels() {
    return this.row("channels", "Channels", this.seg("channels", [["auto", "Auto", "Up to two overlaid, three or more a lane each. The default."], ["over", "Overlaid", "All channels in one lane on one scale."], ["stack", "Stacked", "One lane per channel, each on the same scale."]]));
  }
  rows() {
    const st = this.st, step = (d) => () => this.set({ rows: Math.max(1, st.rows + d), all: false });
    return this.row("rows", "Rows", [el("div", { class: "pm", on: step(-1) }, "−"), el("span", { class: "val" }, st.all ? "all" : `${st.rows}`), el("div", { class: "pm", on: step(1) }, "+"),
      el("span", { class: "note" }, st.all ? "" : "then fold"), el("div", { class: `link right${st.all ? " on" : ""}`, on: () => this.set({ all: !st.all }) }, "Show all")], "Rows past this many fold into the last one, which names what it holds.");
  }
  time() { return this.row("time", "Placed at", this.seg("time", [[null, "Shown", "Where each item shows: a packet at its frame's presentation time."], [null, "Decoded", "At each item's start: packets in the order they decode."]])); }
  colour() {
    const st = this.st, dot = ([n, c], i) => [i === 12 ? el("div", { class: "bar" }) : null, tipped(el("div", { class: `dot${st.hue === i && !st.own ? " on" : ""}`, style: `background:${c}`, on: () => this.set({ hue: i, own: false }) }), i === this.k.hue ? `${n}, picked by the lane's name: a click goes back to it` : n)];
    return this.row("colour", "Colour", el("div", { class: "dots" }, HUES.map(dot).flat(), el("div", { class: "bar" }), tipped(el("div", { class: `dot own${st.own ? " on" : ""}`, on: () => this.set({ own: true }) }), "A colour of its own: opens the picker")));
  }
  map() {
    return this.row("map", "Colours", el("div", { class: "maps" }, Object.keys(MAPS).map((m) => tipped(el("div", { class: this.st.map === m ? "on" : "", style: strip(m), on: () => this.set({ map: m }) }), m === "magma" ? "magma, the theme's: a click goes back to it" : m))));
  }
  levels() {
    const spans = [60, 80, 90, 120], st = this.st, at = (s) => 100 * (1 - s / 120);
    const low = at(spans[st.span]);
    const inner = [el("div", { class: "strip", style: `left:0;width:${low}%;background:#${MAPS[st.map].split(",")[0].slice(1)};outline:1px solid var(--line)` }), el("div", { class: "strip", style: `left:${low}%;${strip(st.map)}` }), el("div", { class: "h", style: `left:${low}%` })];
    const ticks = spans.map((s, i) => el("div", { class: `t${i === st.span ? " on" : ""}`, style: `left:${Math.max(4, at(s))}%`, on: () => this.set({ span: i }) }, `${s}`));
    return this.row("levels", "Levels", el("div", { class: "scale" }, inner, ticks, el("div", { class: "t", style: "right:0;transform:none" }, "dB below top")), "How far below the loudest level the colours reach: drag the handle, or click a stop. 90 dB is the default.");
  }
  flip() { return this.row("flip", "Low end", el("div", { class: "seg" }, [["up", "Bottom"], ["down", "Top"]].map(([p, t], i) => el("div", { class: this.st.flip === !!i ? "on" : "", on: () => this.set({ flip: !!i }) }, pic(p), t))), "Where the fixed axis starts: at the bottom, as a spectrogram, or on top, as a list."); }
  digits() {
    const st = this.st, text = this.k.value; let seen = 0;
    const chars = [...text].map((c) => {
      const digit = /\d/.test(c) && (seen > 0 || c !== "0"); if (digit) seen += 1; const n = seen;
      const cls = !digit ? (n < st.digits + 1 ? "in" : "") : n < st.digits ? "in" : n === st.digits ? "in last" : n === st.digits + 1 ? "cur" : "";
      return el("span", { class: cls, on: () => digit && this.set({ digits: n }) }, c);
    });
    return this.row("digits", "Digits", [el("div", { class: "pm", on: () => this.set({ digits: Math.max(1, st.digits - 1) }) }, "−"), el("div", { class: "digits" }, chars), el("div", { class: "pm", on: () => this.set({ digits: Math.min(17, st.digits + 1) }) }, "+")],
      `${st.digits} significant digits on the lane (red line), ${st.digits + 1} at the cursor (blue). Click a digit to end there.${st.digits === 3 ? " 3 is the default." : " A click on the third goes back to the default."}`);
  }
  from() { return this.row("from", "Count over", this.seg("from", [[null, "span 1000.100", "Over the range's span, so 1000.1 to 1000.3 reads 1000.100. The default."], [null, "bound 1000", "At the range's larger bound only: 1000.1 to 1000.3 reads 1000."]], true)); }
  width() { return this.row("width", "Width", this.seg("width", [[null, "7.5", "As wide as each value needs. The default."], [null, "␣␣7.5", "Fixed, unused digits as spaces: digits keep their place."], [null, "007.5", "Fixed, unused digits as zeros."]], true)); }
  cursor() { return this.row("cursor", "At cursor", this.seg("cursor", [["held", "", "Held: the last sample at or before the cursor, its age beside it. The default."], ["interp", "", "Interpolated: the line between the two samples at the cursor."], ["neigh", "", "Neighbours: both samples, before and after the cursor."]])); }

  tiles(which) {
    return el("div", { class: "tiles" }, ANALYSES.filter((a) => which(a)).map((a) => {
      const why = analysisOff(this.k, a);
      return tipped(el("div", { class: `tile${why ? " no" : ""}` }, pic(a[0]), a[1]), TIPS[a[0]], why);
    }));
  }
  ffts() { return Array.from({ length: 16 }, (_, i) => 256 * 2 ** i); }
  resultSay() {
    const st = this.st;
    if (this.k.result === "spectrogram") return `${this.ffts()[st.fft]} · ${["no", "50 %", "75 %", "87.5 %"][st.overlap]} overlap`;
    return `${BURSTS.on[st.on]} · ${BURSTS.gap[st.gap]} gap`;
  }
  result() {
    const st = this.st;
    if (this.k.result === "spectrogram") {
      const n = this.ffts()[st.fft], ms = (n / 48).toPrecision(3);
      return [
        this.row(null, "FFT size", [this.slide("fft", this.ffts()), el("span", { class: "val", style: "width:112px;text-align:right" }, `${n} · ${n > 48000 ? `${(n / 48000).toPrecision(3)} s` : `${ms} ms`}`)], `Frames of ${n} samples: ${n / 2 + 1} frequency bins, finer in frequency and coarser in time as it grows. 256 to 8388608 points.`),
        this.row(null, "Overlap", this.seg("overlap", [[null, "None"], [null, "50 %"], [null, "75 %"], [null, "87.5 %"]])),
        this.row(null, "Window", this.seg("window", [["rect", "", "Rectangular: the narrowest peaks, sidelobes at −13 dB."], ["hann", "", "Hann: sidelobes at −31 dB, the usual choice."], ["harris", "", "Blackman-Harris: wider peaks, sidelobes under −92 dB."]])),
        this.row(null, "Engine", this.seg("engine", [[null, "Fast", "rustfft: its last bits depend on the CPU. The default."], [null, "Exact", "The same bits on every machine, slower."]])),
        this.row(null, "Channel", this.seg("fch", [[null, "1"], [null, "2"]])),
      ];
    }
    const line = (key, label, stops, text) => this.row(null, label, [this.slide(key, stops), el("span", { class: "val", style: "width:52px;text-align:right" }, stops[st[key]])], text);
    return [
      this.row(null, "Preset", [el("div", { class: "seg" }, el("div", { style: "justify-content:space-between;padding:0 8px" }, "Clicks", el("span", {}, "▾")))], "Your presets, from the setting bursts.presets: Ice crackle and Clicks to start with."),
      line("on", "Starts at", BURSTS.on, "A burst starts this far over the background. None: no ratio, only a level starts one."),
      line("below", "Ends under", BURSTS.off, "And ends once under this."),
      line("short", "Short avg", BURSTS.short, "The envelope averages the signal's power over this time."),
      line("long", "Long avg", BURSTS.long, "The background averages the power over this time."),
      line("gap", "Min gap", BURSTS.gap, "Closer bursts are one."),
      this.row(null, "Channel", this.seg("fch", [[null, "1"], [null, "2"]])),
    ];
  }
  resultName() { return this.k.result === "spectrogram" ? "Spectrogram" : "Bursts"; }
  resultFoot() {
    return el("div", { class: "row", style: "gap:2px" }, tipped(el("div", { class: "link no" }, pic("play"), "Compute waiting"), "Computes this lane over the runs placed on its track that have no result yet.", "No run waits: each run on the track has its part."),
      tipped(el("div", { class: "link right" }, pic("trash"), `Remove ${this.resultName().toLowerCase()}`), "Stops computing it and takes its lane off the timeline; the source lane's Analyse makes it again."));
  }

  head() {
    const st = this.st, k = this.k;
    return el("div", { class: "head" }, el("div", { class: "mark", style: k.shape === G ? strip(st.map).replace("90deg", "0deg") : `background:${HUES[st.hue][1]}` }),
      el("div", { class: "who" }, el("div", { class: "name" }, k.result && this.pie(), k.name), el("div", { class: "sub" }, k.sub)),
      tipped(el("div", { class: `ib${st.pin ? " on" : ""}`, on: () => this.set({ pin: !st.pin }) }, pic("pin")), st.pin ? "Pinned above the scrolling lanes: a click unpins it." : "Pin: the lane stands above the scrolling lanes and stays while they scroll."),
      tipped(el("div", { class: "ib" }, pic("eye")), "Hide lane: left out until it is shown again, from Hidden in any lane's menu."));
  }
  foot() {
    const sync = this.off("sync");
    return el("div", { class: "foot" },
      tipped(el("div", { class: "link" }, pic("open"), "Hidden: 2 ▸"), "The lanes left out: hidden by you, or by the program that recorded them. A click on one shows it again."),
      tipped(el("div", { class: `link${this.st.sized ? "" : " no"}` }, pic("size"), "Reset size"), "The lane's size back to its default.", this.st.sized ? null : "The lane has its default size: a drag on its lower edge sets it."),
      tipped(el("div", { class: `link right${sync ? " no" : this.st.sync ? " on" : ""}`, on: () => sync || this.set({ sync: !this.st.sync }) }, pic("lock"), "Sync lock"), "A ripple delete on another edit track moves this lane's clips too.", sync && sync.why));
  }

  // A: one panel. What the lane's kind can never use is named, greyed, in one line at the bottom.
  a() {
    const k = this.k, st = this.st, has = (i) => !(this.off(i) || {}).never;
    const ours = (a) => k.shape === a[2] && !k.clips && !k.view, any = ANALYSES.some(ours);
    const look = LOOK.filter(has), nums = NUMBERS.filter(has);
    const never = [...(any || k.view ? [] : [["Analyse", analysisOff(k, ANALYSES[0]) || "A heat map holds levels, not samples or events."]]), ...[...LOOK, ...NUMBERS].filter((i) => !has(i)).map((i) => [NAMES[i], this.off(i).why])];
    return el("div", { class: "menu a" }, this.head(),
      k.view && el("div", { class: "group" }, el("div", { class: "row", style: "gap:2px" }, tipped(el("div", { class: "link" }, pic("comment"), "New comment"), "Opens the composer on the selection, else the cursor (C)."), tipped(el("div", { class: "link right" }, "1 not placed ▸"), "The threads with no place on the lane."))),
      k.result && el("div", { class: "group" }, el("div", { class: "gt" }, this.pie(), el("b", {}, this.resultName()), this.words()), this.result(), this.resultFoot()),
      any && el("div", { class: "group" }, el("div", { class: "gt" }, el("b", {}, "Analyse"),
        el("span", { class: "rst", on: () => this.set({ more: !st.more }) }, `${k.shape === S ? "for events" : "for samples"} ${st.more ? "▾" : "▸"}`)), this.tiles(ours), st.more && this.tiles((a) => !ours(a))),
      look.length > 0 && el("div", { class: "group" }, el("div", { class: "gt" }, el("b", {}, "Look")), look.map((i) => this[i]())),
      nums.length > 0 && el("div", { class: "group" }, el("div", { class: "gt" }, el("b", {}, "Numbers")), nums.map((i) => this[i]())),
      never.length > 0 && el("div", { class: "never" }, `Not for ${plural(k)}: `, never.map(([n, why], i) => [i ? " · " : "", tipped(el("span", { style: "cursor:help" }, n), "", why)]).flat()),
      this.foot());
  }

  // B: a short menu. Each row says what holds now and opens a flyout with its control; what does not apply stays greyed in its place.
  b() {
    const k = this.k, st = this.st;
    const items = [
      k.result && ["result", "knobs", this.resultName(), this.resultSay()],
      ["analyse", k.view ? "comment" : "flask", k.view ? "Comments" : "Analyse", k.view ? "new, 1 not placed" : "", !k.view && ANALYSES.every((a) => analysisOff(k, a)) && (analysisOff(k, ANALYSES[k.clips ? 0 : 0]))],
      null,
      ["form", k.as, "Draw as", [k.shape === S ? "line" : "as its kind", "icons", "icons and data"][st.form]],
      k.shape === G ? ["map", "heat", "Colours and levels", el("span", { style: `width:44px;height:9px;border-radius:2px;${strip(st.map)}` })] : ["colour", "look", "Colour", el("span", { class: "dot", style: `background:${HUES[st.hue][1]}` })],
      ["channels", "over", "Channels", ["auto", "overlaid", "stacked"][st.channels]],
      ["rows", "lane", "Rows and placing", st.all ? "all" : `fold after ${st.rows}`, this.off("rows") && this.off("time") && this.off("rows").why],
      null,
      ["digits", "num", "Numbers", k.shape === S ? `${st.digits} digits, ${["natural", "spaces", "zeros"][st.width]}` : `${st.digits} digits`],
      ["cursor", "caret", "At the cursor", ["held", "interpolated", "neighbours"][st.cursor]],
      null,
      ["lane", "size", "Lane", "2 hidden"],
    ].filter((i) => i !== false && i !== undefined);
    const fly = {
      result: () => [this.result(), this.resultFoot()], analyse: () => k.view ? [el("div", { class: "link" }, pic("comment"), "New comment"), el("div", { class: "link" }, "1 not placed ▸")] : this.tiles(() => true), form: () => [this.form(), this.sizes()],
      map: () => [this.map(), this.levels(), this.flip()], colour: () => this.colour(), channels: () => this.channels(), rows: () => [this.rows(), this.time()], digits: () => [this.digits(), this.from(), this.width()],
      cursor: () => this.cursor(), lane: () => el("div", { style: "margin:-6px -8px -8px" }, this.foot()),
    };
    let top = 45, flyout = null;
    const list = items.map((i) => {
      if (!i) { top += 9; return el("div", { class: "sep" }); }
      const [id, p, label, v, w] = i, o = w || (this.off(id) || {}).why, y = top;
      top += 25;
      if (st.open === id) flyout = el("div", { class: "fly", style: `top:${y - 8}px` }, fly[id]());
      const row = el("div", { class: `mi${st.open === id ? " open" : ""}${o ? " no" : ""}`, hover: () => st.open !== id && this.set({ open: o ? null : id }) }, el("span", { style: "width:22px;display:grid;place-items:center" }, pic(p)), label, el("span", { class: "v" }, o ? "" : v), el("span", { class: "ar" }, pic("arrow")));
      return o ? tipped(row, "", o) : row;
    });
    return el("div", { class: "withfly" }, el("div", { class: "menu b" }, this.head(), el("div", { class: "items" }, list), flyout));
  }

  // C: tabs. The panel keeps one size on every lane; each tab greys what does not apply in its place.
  c() {
    const k = this.k, st = this.st, allOff = (items) => items.every((i) => (this.off(i) || {}).never);
    const samples = ANALYSES.every((a) => analysisOff(k, a));
    const tabs = [["result", "knobs", "Settings", !k.result && "Only a lane an analysis computed has settings of its own."], ["analyse", k.view ? "comment" : "flask", k.view ? "Comments" : "Analyse", !k.view && samples && analysisOff(k, ANALYSES[0])],
      ["look", "look", "Look", false], ["numbers", "num", "Numbers", allOff(NUMBERS) && this.off("digits").why]];
    const tab = st.tab || (k.result ? "result" : k.view || k.clips ? "look" : "analyse");
    const paint = k.shape === G ? [this.map(), this.levels(), this.flip()] : [this.colour(), this.rows(), this.time()];
    const page = {
      result: () => [this.result(), this.resultFoot()], look: () => [this.form(), this.sizes(), this.channels(), paint], numbers: () => [this.digits(), this.from(), this.width(), this.cursor(), el("p", { class: "hint" }, "Ticks and ranges are round numbers, written exactly.")],
      analyse: () => k.view ? [el("div", { class: "link" }, pic("comment"), "New comment"), el("div", { class: "link" }, "1 not placed ▸")]
        : [this.tiles((a) => a[2] === (k.shape === E ? E : S)), el("p", { class: "hint" }, k.shape === E ? "Each result is a lane of its own under this one, or a view beside it." : "Each result is a lane of its own under this one. Rate, Table, Histogram, Filter and Heat map need events.")],
    };
    return el("div", { class: "menu c" }, this.head(), el("div", { class: "body" }, el("div", { class: "tabs" }, tabs.map(([id, p, label, why]) => {
      const e = el("div", { class: `tab${tab === id ? " on" : ""}${why ? " no" : ""}`, on: () => why || this.set({ tab: id }) }, pic(p), label);
      return why ? tipped(e, "", why) : e;
    })), el("div", { class: "page" }, page[tab]())), this.foot());
  }
}

// ---- the page ------------------------------------------------------------------------------------------------------
const DESIGNS = {
  a: ["A · One panel", "Everything on one panel, one click per change. Radio lists become picture segments, the palette one line, the digits a number you click. What the lane's kind can never use is named greyed in one line at the bottom, each name saying why on hover; what only the lane's state rules out stays greyed in its place."],
  b: ["B · Short menu, flyouts", "A classic menu of about ten rows. Each row says what holds now; its flyout holds the same controls as A. What does not apply is greyed in its place, so every row is always where it was. Hover a row to open its flyout."],
  c: ["C · Tabs", "A panel of one size on every lane kind, opened on the tab used last. Only one group shows at a time; what does not apply is greyed in its place, a whole tab too."],
};
const FLY = { series: "digits", "series-of-n": "analyse", "heat-map": "result", events: "analyse", states: "form", spans: "result", can: "analyse", packets: "rows", clips: "lane", comments: "analyse" };
const TAB = { series: "numbers", "heat-map": "look", states: "look" };

function shelf(design, kinds) {
  return el("div", { class: "shelf" }, kinds.map((k) => {
    const m = new Menu(design, k, { open: FLY[k.id], tab: design === "c" ? TAB[k.id] : null, form: k.id === "states" ? 2 : 0 });
    return el("figure", { "data-kind": k.id }, el("figcaption", {}, el("b", {}, k.title)), m.root);
  }));
}
function today() {
  return [el("h2", {}, "Today"), el("p", {}, "Scopewright 0.33.0 on its demo project, at the same scale: 940 pixels tall on a CAN lane, 1280 on a spectrogram, over half of it greyed."),
    el("div", { class: "shelf today" }, KINDS.filter((k) => k.today).map((k) => el("figure", {}, el("figcaption", {}, el("b", {}, k.title)), el("img", { src: `today/${k.today}` }))))];
}
function show(view) {
  const ids = view in DESIGNS ? [view] : [];
  const main = document.querySelector("main");
  main.replaceChildren(...(view === "today" ? today() : []), ...ids.map((d) => [el("h2", {}, DESIGNS[d][0]), el("p", {}, DESIGNS[d][1]), shelf(d, KINDS)]).flat());
  if (view === "compare") {
    for (const k of KINDS.filter((k) => k.today)) {
      main.append(el("h2", {}, k.title), el("div", { class: "shelf" }, el("figure", { class: "today" }, el("figcaption", {}, "Today"), el("img", { src: `today/${k.today}` })),
        Object.keys(DESIGNS).map((d) => { const f = shelf(d, [k]).firstChild; f.querySelector("figcaption").textContent = DESIGNS[d][0]; return f; })));
    }
  }
  document.querySelectorAll("nav button[data-v]").forEach((b) => b.classList.toggle("on", b.dataset.v === view));
}
function start() {
  const q = new URLSearchParams(location.search);
  const nav = el("nav", {}, [["compare", "Beside today"], ["a", "A · One panel"], ["b", "B · Flyouts"], ["c", "C · Tabs"], ["today", "Today"]].map(([v, t]) => el("button", { "data-v": v, on: () => { show(v); scrollTo(0, 0); } }, t)), el("i"),
    el("button", { on: () => document.documentElement.classList.toggle("light") }, "Light / dark"));
  if (q.has("light")) document.documentElement.classList.add("light");
  document.body.append(nav, el("main"), tip);
  show(q.get("v") || "compare");
}
start();
