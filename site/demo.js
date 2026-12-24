// The live demo: a small stand-in for Fynder over a made-up file list. Nothing leaves the page.
(() => {
"use strict";
const $ = (s, r = document) => r.querySelector(s);
const demo = $("#demo");
if (!demo) return;

// ---- made-up files: path | size | days since last change -------------------------------------
const K = 1024, M = K * K, G = M * K;
const FILES = String.raw`
D:\Work\Invoices\invoice-2041-harbour.pdf|184K|2
D:\Work\Invoices\invoice-2040-lindqvist.pdf|176K|9
D:\Work\Invoices\invoice-2039-harbour.pdf|181K|34
D:\Work\Invoices\invoice-2036-harbour.pdf|179K|64
D:\Work\Invoices\invoice-template.docx|48K|210
D:\Work\Invoices\paid-2025.xlsx|92K|4
D:\Work\Client\Harbour\notes.md|6K|1
D:\Work\Client\Harbour\site-plan.pdf|12.4M|16
D:\Work\Client\Harbour\contract-signed.pdf|2.1M|61
D:\Work\Client\Harbour\walkthrough.mp4|412M|12
D:\Work\Client\Lindqvist\notes.md|3K|6
D:\Work\Client\Lindqvist\contract-draft.docx|72K|5
D:\Work\Client\Lindqvist\floor-plan.psd|238M|20
D:\Work\Reports\quarterly-report-q3.pdf|1.8M|40
D:\Work\Reports\quarterly-report-q4-draft.docx|640K|1
D:\Work\Reports\annual-report-2025.pdf|5.2M|3
D:\Work\Reports\report-figures.xlsx|310K|3
D:\Work\meeting notes march.txt|4K|280
D:\Work\todo.txt|1K|0
D:\Projects\atlas\Cargo.toml|1K|2
D:\Projects\atlas\README.md|5K|2
D:\Projects\atlas\src\main.rs|9K|0
D:\Projects\atlas\src\route_planner.rs|31K|0
D:\Projects\atlas\src\render.rs|22K|8
D:\Projects\atlas\assets\atlas-logo.svg|3K|45
D:\Projects\garden-sensor\firmware.c|18K|75
D:\Projects\garden-sensor\report.py|4K|75
D:\Projects\garden-sensor\readings.csv|3.4M|1
C:\Users\sam\Desktop\passport-scan.jpg|2.6M|130
C:\Users\sam\Downloads\ubuntu-24.04-desktop.iso|5.7G|22
C:\Users\sam\Downloads\boarding-pass.pdf|220K|3
C:\Users\sam\Downloads\recipe-lentil-soup.pdf|340K|18
C:\Users\sam\Documents\tax-return-2024.pdf|1.1M|190
C:\Users\sam\Documents\letter to landlord.docx|38K|66
C:\Users\sam\Documents\reading-list.md|2K|7
C:\Users\sam\Pictures\2025 Norway\IMG_4410.jpg|8.8M|150
C:\Users\sam\Pictures\2025 Norway\IMG_4411.jpg|9.1M|150
C:\Users\sam\Pictures\2025 Norway\fjord-panorama.psd|640M|149
C:\Users\sam\Music\demo-take-3.wav|58M|14
E:\Archive\2023\report-final.pdf|2.2M|700
E:\Archive\2023\report-final-v2.pdf|2.3M|698
E:\Archive\2023\client-photos.zip|1.4G|702
E:\Archive\2024\report-spring.docx|410K|520
E:\Archive\2024\conference-talk.mp4|890M|480
E:\Backups\phone-2025-11.zip|3.1G|39`.trim().split("\n");

const bytes = s => { const m = /^([\d.]+)(b|k|kb|m|mb|g|gb|t|tb)?$/i.exec(s); if (!m) return NaN;
  return m[1] * { b: 1, k: K, m: M, g: G, t: G * K }[(m[2] || "m")[0].toLowerCase()]; };
const DAY = 864e5, now = Date.now();
const entries = new Map(); // lower case path -> entry
function add(path, dir, size, days) {
  const at = path.lastIndexOf("\\"), parent = path.slice(0, at), key = path.toLowerCase();
  if (entries.has(key)) { const e = entries.get(key); if (dir) e.days = Math.min(e.days, days); return e; }
  const name = path.slice(at + 1), dot = name.lastIndexOf(".");
  const e = { path, parent, name, dir, size, days, ext: dir || dot < 1 ? "" : name.slice(dot + 1).toLowerCase() };
  entries.set(key, e);
  return e;
}
for (const line of FILES) {
  const [path, size, days] = line.split("|"), parts = path.split("\\");
  for (let i = 2; i < parts.length; i++) add(parts.slice(0, i).join("\\"), true, 0, +days);
  add(path, false, bytes(size), +days);
}
const APPS = ["Calculator", "Visual Studio Code", "Windows Terminal", "Paint", "Notepad", "Snipping Tool", "Settings", "Firefox"];
const COMMANDS = { terminal: "Windows Terminal", cmd: "Command prompt", psh: "PowerShell", lock: "Lock computer", sleep: "Sleep",
  restart: "Restart", shutdown: "Shut down", taskmgr: "Task Manager", env: "Environment variables", hidden: "Toggle hidden files", rebuild: "Rebuild index" };
const WEB = { g: "Google", ddg: "DuckDuckGo", wiki: "Wikipedia", so: "Stack Overflow", gh: "GitHub", yt: "YouTube", maps: "Google Maps", bing: "Bing" };
const KINDS = { doc: "pdf doc docx xls xlsx csv ppt pptx txt rtf md odt epub log", pic: "jpg jpeg png gif bmp webp svg tif tiff heic raw psd ai",
  video: "mp4 mkv avi mov wmv webm m4v", audio: "mp3 wav flac aac ogg opus m4a wma" };
const TYPES = { pdf: "PDF document", docx: "Word document", xlsx: "Excel worksheet", md: "Markdown file", txt: "Text document", rs: "Rust source",
  mp4: "MP4 video", psd: "PSD image", jpg: "JPEG image", zip: "ZIP archive", iso: "Disc image", csv: "CSV file", svg: "SVG image", wav: "WAV audio" };

// ---- query ------------------------------------------------------------------------------------
const isStart = (s, i) => i === 0 || !/[a-z0-9]/i.test(s[i - 1]) || (/[A-Z]/.test(s[i]) && /[a-z]/.test(s[i - 1])) || (/\d/.test(s[i]) && /[a-z]/i.test(s[i - 1])) || (/[a-z]/i.test(s[i]) && /\d/.test(s[i - 1]));

/** Score and matched ranges of one word in a name, or null. Exact > prefix > word start > inside > abbreviation. */
function match(name, word, fuzzy = true) {
  const low = name.toLowerCase();
  let at = low.indexOf(word);
  if (at >= 0) {
    for (let i = at; i >= 0; i = low.indexOf(word, i + 1)) if (isStart(name, i)) { at = i; break; }
    const stem = low.replace(/\.[^.]*$/, "");
    const tier = low === word || stem === word ? 5000 : at === 0 ? 4000 : isStart(name, at) ? 3000 : 2000;
    return { score: tier - name.length, hits: [[at, at + word.length]] };
  }
  if (!fuzzy || word.length < 2) return null;
  // Abbreviation: every letter continues a run or starts a new word.
  const walk = (w, from, run) => {
    if (w === word.length) return [];
    if (run && low[from] === word[w]) { const r = walk(w + 1, from + 1, true); if (r) return [from, ...r]; }
    for (let i = from; i < low.length; i++) if (low[i] === word[w] && isStart(name, i)) {
      const r = walk(w + 1, i + 1, true); if (r) return [i, ...r];
    }
    return null;
  };
  const pos = walk(0, 0, false);
  if (!pos) return null;
  // Same limit as the app: whole words jumped over cost two points each, at most half a point per letter.
  let points = 0;
  for (let k = 1; k < pos.length; k++) for (let i = pos[k - 1] + 1; i < pos[k]; i++) if (/[a-z0-9]/i.test(name[i]) && isStart(name, i)) points += 2;
  if (2 * points > word.length) return null;
  return { score: 1000 - name.length - (pos.at(-1) - pos[0]), hits: pos.map(p => [p, p + 1]) };
}

function parse(text) {
  const q = { words: [], not: [], filters: [], scope: "" };
  const raw = text.match(/-?(?:[a-z]+:)?"[^"]*"?|\S+/gi) || [];
  raw.forEach((tok, i) => {
    if (i === 0 && /^"?[a-z]:/i.test(tok)) {
      const path = tok.replace(/"/g, "").replace(/\//g, "\\");
      if (/^[a-z]:(\\|$)/i.test(path)) {
        let scope = path.replace(/\\+$/, "");
        if (scope.length > 2 && raw.length === 1 && !/[\\"]$/.test(tok)) { q.words.push(scope.slice(scope.lastIndexOf("\\") + 1).toLowerCase()); scope = scope.slice(0, scope.lastIndexOf("\\")); }
        q.scope = scope.toLowerCase(); return;
      }
      q.scope = path.slice(0, 2).toLowerCase(); tok = path.slice(2);
    }
    const neg = tok.length > 1 && tok[0] === "-"; if (neg) tok = tok.slice(1);
    const m = /^([a-z]+):(.*)$/i.exec(tok), key = m && m[1].toLowerCase();
    let val = m && m[2].replace(/"/g, "").toLowerCase();
    if (key === "ext") { const set = val.split(/[;,]/).filter(Boolean); if (set.length) q.filters.push(e => set.includes(e.ext) !== neg); return; }
    if (key === "size") { const f = sizeTest(val); if (f) q.filters.push(e => !e.dir && f(e.size)); return; }
    if (key === "modified" || key === "date" || key === "dm") { const f = dateTest(val); if (f) q.filters.push(e => f(e.days)); return; }
    if (KINDS[key]) { const set = KINDS[key].split(" "); q.filters.push(e => set.includes(e.ext)); tok = val; }
    else if (key === "folder" || key === "dir") { q.filters.push(e => e.dir); tok = val; }
    else if (key === "file") { q.filters.push(e => !e.dir); tok = val; }
    if (!tok) return;
    if (/^\*\.\w+$/.test(tok)) { const x = tok.slice(2).toLowerCase(); q.filters.push(e => (e.ext === x) !== neg); return; }
    if (/[\\/]/.test(tok) && !neg) { const parts = tok.toLowerCase().split(/[\\/]/).filter(Boolean); q.words.push(tok.match(/[\\/]$/) ? "" : parts.pop()); q.dirs = parts; return; }
    (neg ? q.not : q.words).push(tok[0] === '"' ? { phrase: tok.replace(/"/g, "").toLowerCase() } : tok.toLowerCase());
  });
  q.words = q.words.filter(w => w && w.phrase !== "");
  return q;
}
function sizeTest(v) {
  if (v.includes("..")) { const [a, b] = v.split(".."), lo = a ? bytes(a) : 0, hi = b ? bytes(b) : Infinity; return n => n >= lo && n <= hi; }
  const m = /^(>=|<=|>|<|=)?(.+)$/.exec(v), n = m && bytes(m[2]); if (!m || Number.isNaN(n)) return null;
  return { ">": s => s > n, "<": s => s < n, ">=": s => s >= n, "<=": s => s <= n, "=": s => s === n }[m[1]] || (s => Math.abs(s - n) <= n / 10);
}
function dateTest(v) {
  const m = /^(\d+)([dwmy])$/.exec(v), d = new Date(), week = (d.getDay() + 6) % 7;
  if (m) { const n = m[1] * { d: 1, w: 7, m: 30, y: 365 }[m[2]]; return x => x <= n; }
  return { today: x => x < 1, yesterday: x => x === 1, week: x => x <= week, month: x => x < d.getDate(), year: x => x <= Math.floor((d - new Date(d.getFullYear(), 0, 1)) / DAY) }[v] || null;
}

function search(text, mode, folder) {
  const trimmed = text.trim(), rows = [];
  if (!trimmed) return mode === "launcher" ? [app("Windows Terminal"), ...["D:\\Projects\\atlas", "D:\\Work\\Reports\\annual-report-2025.pdf", "D:\\Work\\Invoices"].map(p => file(entries.get(p.toLowerCase())))] : [];
  const [first, ...more] = trimmed.split(/\s+/), rest = more.join(" "), kw = first.toLowerCase();
  if (mode === "launcher") {
    const sum = convert(trimmed) || calculate(trimmed);
    if (sum) rows.push({ kind: "calc", name: sum, note: trimmed, hits: [], verb: "copied to the clipboard" });
    if (WEB[kw] && rest) rows.push({ kind: "web", name: `Search ${WEB[kw]} for “${rest}”`, note: "Opens your browser", hits: [], verb: "opened in your browser" });
    if (COMMANDS[kw] && !rest) rows.push({ kind: "command", name: COMMANDS[kw], note: "Command", hits: [], verb: "started" });
  } else if ((kw === "mkdir" || kw === "md") && rest && !/[<>:"/\\|?*]/.test(rest)) {
    rows.push({ kind: "command", name: `Create folder “${rest}” here`, note: folder, hits: [], mkdir: rest });
  }
  const q = parse(trimmed);
  if (!q.words.length && !q.filters.length && !q.scope) return rows;
  const found = [];
  const test = (name, word) => word.phrase ? match(name, word.phrase, false) : match(name, word);
  outer: for (const e of entries.values()) {
    if (q.scope && !(e.path.toLowerCase() + "\\").startsWith(q.scope + "\\")) continue;
    if (q.scope && e.path.toLowerCase() === q.scope) continue;
    if (!q.filters.every(f => f(e))) continue;
    if (q.dirs) { let i = 0; for (const p of e.parent.toLowerCase().split("\\")) if (i < q.dirs.length && p.includes(q.dirs[i])) i++; if (i < q.dirs.length) continue; }
    for (const n of q.not) if (e.name.toLowerCase().includes(n.phrase || n)) continue outer;
    let score = q.words.length ? Infinity : 0; const hits = [];
    for (const w of q.words) { const r = test(e.name, w); if (!r) continue outer; score = Math.min(score, r.score); hits.push(...r.hits); }
    if (mode === "explorer" && (e.parent + "\\").startsWith(folder + "\\")) score += 300;
    found.push({ e, hits, score: score + Math.max(0, 60 - e.days) + (e.dir ? 40 : 0) });
  }
  if (mode === "launcher" && !q.filters.length && !q.scope && !q.dirs)
    for (const name of APPS) { let score = Infinity; const hits = []; if (q.words.every(w => { const r = test(name, w); if (r) { score = Math.min(score, r.score); hits.push(...r.hits); } return r; })) found.push({ a: name, hits, score: score + 500 }); }
  found.sort((x, y) => y.score - x.score);
  // Abbreviations only fill up the page.
  for (const f of found) rows.push(f.a ? app(f.a, f.hits) : file(f.e, f.hits));
  return rows;
}
const app = (name, hits = []) => ({ kind: "app", name, note: "App", hits, verb: "started" });
const file = (e, hits = []) => ({ kind: e.dir ? "folder" : "file", name: e.name, note: e.parent + (e.parent.length === 2 ? "\\" : ""), hits, entry: e });

// ---- calculator and units ------------------------------------------------------------------------
function calculate(s) {
  if (!/\d/.test(s) || !/[-+*/^%(]/.test(s.slice(1)) || /[^-+*/^%().,\d\sa-z]/i.test(s)) return null;
  const t = s.toLowerCase().replace(/,(?=\d{3})/g, "").match(/\d*\.?\d+|sqrt|pi|[-+*/^%()]|\S/g); let i = 0;
  const prim = () => { const x = t[i++]; if (x === "(") { const v = sum(); if (t[i++] !== ")") throw 0; return v; }
    if (x === "sqrt") { if (t[i] !== "(") throw 0; return Math.sqrt(prim()); } if (x === "pi") return Math.PI; if (/^[\d.]+$/.test(x || "")) return +x; throw 0; };
  const pow = () => { const b = prim(); return t[i] === "^" ? (i++, b ** unary()) : b; };
  const unary = () => t[i] === "-" ? (i++, -unary()) : pow();
  const prod = () => { let v = unary(); for (;;) { const o = t[i]; if (o === "*") { i++; v *= unary(); } else if (o === "/") { i++; v /= unary(); } else if (o === "%") { i++; v %= unary(); } else return v; } };
  const sum = () => { let v = prod(); for (;;) { const o = t[i]; if (o === "+") { i++; v += prod(); } else if (o === "-") { i++; v -= prod(); } else return v; } };
  try { const v = sum(); return i === t.length && Number.isFinite(v) ? show(v) : null; } catch { return null; }
}
const show = v => (+v.toFixed(10)).toLocaleString("en-US", { maximumFractionDigits: 10 });
const UNITS = { b: ["data", 1], kb: ["data", K], mb: ["data", M], gb: ["data", G], tb: ["data", G * K], mm: ["len", .001], cm: ["len", .01], m: ["len", 1], km: ["len", 1000],
  inch: ["len", .0254], ft: ["len", .3048], yd: ["len", .9144], mi: ["len", 1609.344], g: ["mass", 1], kg: ["mass", 1000], oz: ["mass", 28.349523125], lb: ["mass", 453.59237], c: ["temp"], f: ["temp"], k: ["temp"] };
function convert(s) {
  const m = /^(-?[\d.]+)\s*([a-z]+)\s+(?:in|to)\s+([a-z]+)$/i.exec(s); if (!m) return null;
  const [from, to] = [m[2].toLowerCase(), m[3].toLowerCase()], a = UNITS[from], b = UNITS[to]; if (!a || !b || a[0] !== b[0]) return null;
  const unit = /b$/.test(to) && to !== "lb" || a[0] === "temp" ? to.toUpperCase() : to;
  if (a[0] !== "temp") return show(m[1] * a[1] / b[1]) + " " + unit;
  const c = from === "f" ? (m[1] - 32) * 5 / 9 : from === "k" ? m[1] - 273.15 : +m[1];
  return show(to === "f" ? c * 9 / 5 + 32 : to === "k" ? c + 273.15 : c) + " " + unit;
}

// ---- view ----------------------------------------------------------------------------------------
const ICONS = { file: "M4 2H9L12.5 5.5V14H4ZM9 2V5.5H12.5", folder: "M2 12.5V3.5H6L7.6 5.3H14V12.5Z", app: "M2.5 3H13.5V13H2.5ZM2.5 6H13.5",
  web: "M13.5 8A5.5 5.5 0 1 1 2.5 8A5.5 5.5 0 1 1 13.5 8M2.5 8H13.5M10.3 8A2.3 5.5 0 1 1 5.7 8A2.3 5.5 0 1 1 10.3 8", calc: "M3.5 2H12.5V14H3.5ZM5.8 5H10.2M5.8 8.2H6.6M9.4 8.2H10.2M5.8 11H6.6M9.4 11H10.2",
  command: "M2 3H14V13H2ZM4.5 6L6.7 8L4.5 10M8 10H11" };
const el = (tag, cls, text) => { const n = document.createElement(tag); if (cls) n.className = cls; if (text != null) n.textContent = text; return n; };
const icon = kind => { const s = document.createElementNS("http://www.w3.org/2000/svg", "svg"), p = document.createElementNS(s.namespaceURI, "path");
  s.setAttribute("viewBox", "0 0 16 16"); s.setAttribute("class", "ic ic-" + kind); s.setAttribute("aria-hidden", "true"); p.setAttribute("d", ICONS[kind]); s.append(p); return s; };
const human = n => n >= G ? (n / G).toFixed(1) + " GB" : n >= M ? (n / M).toFixed(1) + " MB" : Math.max(1, Math.round(n / K)) + " KB";
function marked(name, hits) {
  const out = el("span", "nm"), on = new Array(name.length).fill(false);
  for (const [a, b] of hits) for (let i = a; i < b; i++) on[i] = true;
  for (let i = 0; i < name.length;) { let j = i; while (j < name.length && on[j] === on[i]) j++; out.append(on[i] ? el("mark", "", name.slice(i, j)) : name.slice(i, j)); i = j; }
  return out;
}

const list = $("#files"), crumbs = $("#crumbs"), status = $("#status"), tree = $("#tree"), listen = $("#listen");
const touch = matchMedia("(hover: none)").matches, calm = matchMedia("(prefers-reduced-motion: reduce)").matches;
let folder = "D:\\Work", picked = 0, shown = [], mode = "explorer", timer = 0;

function openFolder(path, select) {
  folder = entries.get(path.toLowerCase())?.path || path.toUpperCase();
  shown = [...entries.values()].filter(e => e.parent.toLowerCase() === folder.toLowerCase()).sort((a, b) => b.dir - a.dir || a.name.localeCompare(b.name));
  picked = Math.max(0, shown.findIndex(e => e.name === select));
  crumbs.replaceChildren(...folder.split("\\").map((p, i, all) => { const b = el("button", "", p); b.type = "button"; b.onclick = () => openFolder(all.slice(0, i + 1).join("\\")); return b; }));
  list.replaceChildren(...shown.map((e, i) => {
    const r = el("div", "f"); r.id = "f" + i; r.setAttribute("role", "option");
    const d = new Date(now - e.days * DAY);
    r.append(icon(e.dir ? "folder" : "file"), el("span", "nm", e.name), el("span", "c-date", d.toLocaleDateString()), el("span", "c-type", e.dir ? "File folder" : TYPES[e.ext] || (e.ext.toUpperCase() + " file")), el("span", "c-size", e.dir ? "" : human(e.size)));
    r.onclick = ev => { const again = picked === i && r.classList.contains("on") && ev.detail !== 1; pick(i); if (again || (touch && e.dir)) openEntry(e); };
    return r;
  }));
  for (const b of tree.children) b.toggleAttribute("aria-current", (folder + "\\").toLowerCase().startsWith(b.dataset.path.toLowerCase() + "\\") && ![...tree.children].some(o => o !== b && o.dataset.path.length > b.dataset.path.length && (folder + "\\").toLowerCase().startsWith(o.dataset.path.toLowerCase() + "\\")));
  pick(picked);
  say(`${shown.length} ${shown.length === 1 ? "item" : "items"}`);
}
function pick(i) {
  if (!shown.length) { list.removeAttribute("aria-activedescendant"); return; }
  picked = Math.min(shown.length - 1, Math.max(0, i));
  [...list.children].forEach((r, n) => { r.classList.toggle("on", n === picked); r.setAttribute("aria-selected", n === picked); });
  list.setAttribute("aria-activedescendant", "f" + picked);
  const r = list.children[picked]; if (r.offsetTop < list.scrollTop) list.scrollTop = r.offsetTop; else if (r.offsetTop + r.offsetHeight > list.scrollTop + list.clientHeight) list.scrollTop = r.offsetTop + r.offsetHeight - list.clientHeight;
}
const say = t => { status.textContent = t; };
function openEntry(e) { if (e.dir) openFolder(e.path); else say(`${e.name} would now open in its usual app.`); }

/** One search surface: the Explorer bar or the launcher. Same keys, same list. */
function surface(root, kind) {
  const input = $("input", root), box = $(".rows", root), empty = $(".none", root), hints = $(".hints", root);
  let rows = [], at = 0, menu = null, act = 0;
  const max = kind === "explorer" ? 6 : 7;
  const self = {
    input,
    get open() { return !root.hidden; },
    show(text) { root.hidden = false; if (text != null) self.set(text); },
    hide() { root.hidden = true; input.value = ""; self.update(); },
    set(text) { input.value = text; self.update(); },
    update() {
      menu = null; at = 0; rows = search(input.value, kind, folder).slice(0, max); draw();
    }
  };
  function draw() {
    const items = menu ? menu.map((m, i) => { const r = el("div", "r"); r.append(el("span", "nm", m[0])); if (m[1]) r.append(el("kbd", "", m[1])); return r; })
      : rows.map(row => { const r = el("div", "r"), n = el("span", "path", row.note); r.append(icon(row.kind), marked(row.name, row.hits), n); n.title = row.note; return r; });
    items.forEach((r, i) => { r.id = kind[0] + "o" + i; r.setAttribute("role", "option"); r.onpointerdown = ev => ev.preventDefault();
      r.onclick = ev => { if (menu) { act = i; runAction(); } else { at = i; activate(ev.ctrlKey); } };
      r.oncontextmenu = ev => { if (!menu) { ev.preventDefault(); at = i; openMenu(); } }; });
    box.replaceChildren(...items); box.classList.toggle("menu", !!menu);
    box.setAttribute("aria-label", menu ? "Actions for " + rows[at].name : "Results");
    empty.hidden = !input.value.trim() || rows.length > 0; if (!empty.hidden) empty.textContent = `Nothing named “${input.value.trim()}” in the demo files. Try “invoice” or “report”.`;
    hints.hidden = !rows.length && !input.value;
    input.setAttribute("aria-expanded", rows.length > 0);
    mark();
  }
  function hintsFor(row) {
    if (row.entry) return [["Enter", "Open"], ["Ctrl+Enter", "Show in folder"], ["→", "Actions"]];
    return [["Enter", { calc: "Copy", command: "Run" }[row.kind] || "Open"]];
  }
  function drawHints() {
    hints.replaceChildren(...(menu ? [["Enter", "Run"], ["←", "Back"]] : rows.length ? hintsFor(rows[at]) : [["Esc", kind === "launcher" && input.value ? "Clear" : "Close"]]).map(([k, t]) => { const s = el("span", ""); s.append(el("kbd", "", k), " " + t); return s; }));
  }
  function mark() {
    drawHints();
    const n = menu ? act : at;
    [...box.children].forEach((r, i) => { r.classList.toggle("on", i === n); r.setAttribute("aria-selected", i === n); });
    if (box.children.length) input.setAttribute("aria-activedescendant", box.children[n].id); else input.removeAttribute("aria-activedescendant");
  }
  function step(d) { const n = box.children.length; if (!n) return; if (menu) act = (act + d + n) % n; else at = (at + d + n) % n; mark(); }
  function openMenu() {
    const e = rows[at]?.entry; if (!e) return;
    menu = [["Open", "Enter", () => activate()], ["Show in folder", "Ctrl+Enter", () => activate(true)], ["Copy path", "Ctrl+Shift+C", () => `Path copied: ${e.path}`],
      ["Copy", "", () => `${e.name} copied.`], ["Cut", "", () => `${e.name} cut.`], ["Open terminal here", "", () => `A terminal would open in ${e.dir ? e.path : e.parent}.`],
      ["Move to Recycle Bin", "", () => `Fynder would ask first, then recycle ${e.name}.`]];
    act = 0; draw();
  }
  function runAction() { const f = menu[act][2], keep = rows[at]; const t = f(); if (t) { finish(); say(t); } else if (!keep) draw(); }
  function finish() {
    const had = root.contains(document.activeElement);
    if (kind === "launcher") setMode("explorer"); else self.hide();
    if (touch) bar.show(); else if (had) list.focus({ preventScroll: true });
  }
  function activate(reveal) {
    const row = rows[at]; if (!row) return;
    if (row.mkdir) { const p = folder + "\\" + row.mkdir; add(p, true, 0, 0); finish(); openFolder(folder, row.mkdir); say(`Folder “${row.mkdir}” created.`); return; }
    finish();
    if (!row.entry) { say(`${row.name}: ${row.verb}. (Not really, this is a demo.)`); return; }
    const e = row.entry;
    if (e.dir && !reveal) { openFolder(e.path); say(`This window is now at ${e.path}`); }
    else { openFolder(e.parent, e.name); say(reveal ? `Shown in ${e.parent}` : `${e.name} would now open in its usual app.`); }
  }
  input.addEventListener("input", () => { stopTyping(); self.update(); });
  input.addEventListener("keydown", ev => {
    if (ev.isComposing) return;
    stopTyping();
    const end = input.selectionStart === input.value.length && input.selectionEnd === input.value.length;
    const k = ev.key, ctrl = ev.ctrlKey && !ev.altKey && !ev.metaKey;
    if (k === "ArrowDown" || (ctrl && k === "n")) step(1);
    else if (k === "ArrowUp" || (ctrl && k === "p")) step(-1);
    else if (k === "Enter") { if (menu) runAction(); else activate(ev.ctrlKey); }
    else if (k === "Escape" || (menu && k === "ArrowLeft")) {
      if (menu) { menu = null; draw(); } else if (kind === "launcher" && input.value) self.set(""); else finish();
    } else if (!menu && ((k === "ArrowRight" && end && !ev.shiftKey && !ev.ctrlKey && rows[at]?.entry) || (ctrl && k === "o"))) openMenu();
    else if (!menu && kind === "explorer" && k === "Backspace" && !input.value) finish();
    else return;
    ev.preventDefault();
  });
  return self;
}
const bar = surface($("#bar"), "explorer"), launcher = surface($("#launcher"), "launcher");
const active = () => mode === "launcher" ? launcher : bar;
function setMode(m, focus) {
  mode = m; demo.dataset.mode = m;
  for (const b of document.querySelectorAll("[data-mode-button]")) b.setAttribute("aria-pressed", b.dataset.modeButton === m);
  if (m === "launcher") { bar.hide(); launcher.show(""); } else { launcher.hide(); if (touch) bar.show(""); else bar.hide(); }
  if (focus && !touch) (m === "launcher" ? launcher.input : list).focus({ preventScroll: true });
}

// ---- typing into the window -------------------------------------------------------------------------
const printable = ev => ev.key.length === 1 && /[\p{L}\p{N}]/u.test(ev.key) && !ev.ctrlKey && !ev.metaKey && !ev.altKey && !ev.isComposing;
function capture(ev) { stopTyping(); const s = active(); s.show(mode === "explorer" ? ev.key : s.input.value + ev.key); s.input.focus({ preventScroll: true }); ev.preventDefault(); }
list.addEventListener("keydown", ev => {
  if (ev.key === "ArrowDown") pick(picked + 1);
  else if (ev.key === "ArrowUp") pick(picked - 1);
  else if (ev.key === "Enter" && shown[picked]) openEntry(shown[picked]);
  else if (ev.key === "Backspace" && folder.includes("\\")) { const at = folder.lastIndexOf("\\"); openFolder(folder.slice(0, at), folder.slice(at + 1)); }
  else if (printable(ev) || (ev.key === '"' && !ev.ctrlKey) || ev.key === "*") return capture(ev);
  else return;
  ev.preventDefault();
});
let visible = true;
new IntersectionObserver(([e]) => { visible = e.isIntersecting; }, { threshold: .6 }).observe(demo);
let lastCtrl = 0, clean = false;
const mine = () => demo.contains(document.activeElement) || (document.activeElement === document.body && visible && listen.checked);
document.addEventListener("keydown", ev => {
  // Double Ctrl: two clean taps, nothing pressed in between.
  if (ev.key === "Control") { if (!ev.repeat) clean = true; } else { clean = false; lastCtrl = 0; }
  if (document.activeElement === document.body && visible && listen.checked && printable(ev)) capture(ev);
});
document.addEventListener("keyup", ev => {
  if (ev.key !== "Control" || !clean || !mine()) return;
  if (ev.timeStamp - lastCtrl < 400) { lastCtrl = 0; stopTyping(); setMode(mode === "launcher" ? "explorer" : "launcher", true); } else lastCtrl = ev.timeStamp;
});
for (const b of document.querySelectorAll("[data-mode-button]")) b.onclick = () => { stopTyping(); setMode(b.dataset.modeButton, true); };
for (const b of tree.children) b.onclick = () => openFolder(b.dataset.path);
demo.addEventListener("pointerdown", () => stopTyping());

// ---- playing a query --------------------------------------------------------------------------------
function stopTyping() { if (timer) { clearTimeout(timer); timer = 0; } }
function play(text, delay = 0) {
  stopTyping();
  const s = active(); s.show("");
  if (calm) { s.set(text); return; }
  let i = 0;
  const tick = () => { s.set(text.slice(0, ++i)); timer = i < text.length ? setTimeout(tick, 75) : 0; };
  timer = setTimeout(tick, delay);
}
for (const b of document.querySelectorAll("[data-q]")) {
  b.title = "Run this in the demo";
  b.onclick = () => {
    setMode(b.dataset.in || "launcher");
    demo.scrollIntoView({ behavior: calm ? "auto" : "smooth", block: "center" });
    if (!touch) active().input.focus({ preventScroll: true });
    play(b.dataset.q, 450);
  };
}
document.documentElement.classList.add("js");
openFolder(folder);
setMode("explorer");
play("invhar", 500);
})();
