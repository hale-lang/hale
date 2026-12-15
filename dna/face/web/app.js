// The face: one organization at a time, three workspaces, the record as
// the head serves it. Reads rows, never decides. A hash is a place:
//   #/org[/<position id>]   #/board[/<review id or task id>]   #/knowledge[/<node id>]
"use strict";

const API = "/api/hale/v1/applications";

// ---- wire -------------------------------------------------------------

class ReadError extends Error {
  constructor(status, code, message) { super(message || code); this.status = status; this.code = code; }
}

async function readJson(url, init) {
  const res = await fetch(url, Object.assign({ credentials: "same-origin", cache: "no-store" }, init || {}));
  if (res.status === 401) throw new ReadError(401, "unauthenticated", "sign in at /auth/login");
  let body = null;
  try { body = await res.json(); } catch (e) { throw new ReadError(res.status, "invalid_response", "the head did not answer JSON"); }
  if (body && body.error) throw new ReadError(res.status, body.error.code || "error", body.error.message || "");
  if (!res.ok) throw new ReadError(res.status, "http_" + res.status, "the head answered " + res.status);
  return body;
}

// A read of the record's API: `data` and `source` of the envelope.
async function read(app, path) {
  const body = await readJson(`${API}/${encodeURIComponent(app)}/${path}`);
  if (body.api_version !== "hale.v1" || !body.data) throw new ReadError(200, "invalid_response", "not a hale.v1 envelope");
  return body;
}

// A row of the head's surface, read or written as the signed-in person:
// the head relays the call to the surface's HTTP exposure and answers what
// the row answered, a refusal included. The same path serves the face's
// reads (`Index`, `Org`, `Tasks`) and the record's commands.
async function command(app, call, payload) {
  return readJson(`${API}/${encodeURIComponent(app)}/commands`, {
    method: "POST",
    headers: { "Content-Type": "application/json", "X-Hale-Command": "1" },
    body: JSON.stringify({ call, payload }),
  });
}

async function describe(app) {
  try {
    const d = await readJson(`${API}/${encodeURIComponent(app)}/commands`, {
      method: "POST",
      headers: { "Content-Type": "application/json", "X-Hale-Command": "1" },
      body: JSON.stringify({ describe: true }),
    });
    return new Set((d.commands || []).map(c => c.name));
  } catch (e) { return new Set(); }
}

function requestId() {
  if (crypto.randomUUID) return "face-" + crypto.randomUUID();
  const b = new Uint8Array(16); crypto.getRandomValues(b);
  return "face-" + Array.from(b, x => x.toString(16).padStart(2, "0")).join("");
}

// ---- state -------------------------------------------------------------

const S = {
  app: null, record: null, principal: null, reads: {}, calls: new Set(),
  index: null, knowledge: null, reviews: null, practices: null, tasks: null,
  errors: {}, route: { tab: "org", id: "" },
  // who is signed in, as the Tasks read says: the person, the positions
  // they hold and whether they hold the Board; the board shows their Tasks
  // unless they ask for everyone's
  seat: { me: "", positions: [], board: false },
  // the board the head keeps (`Board`), its filters, the cards whose steps
  // are open, and whether Done shows more than its last five
  board: null, bf: { who: "all", def: "all", q: "" }, openCards: new Set(), showDone: false,
  // the amendment being drafted: its steps, the step form open on the
  // selected position, and the head's check of the draft as it stands
  draft: [], form: null, draftCheck: null, amendments: null,
  // the hat being read on the Hats screen: its choice and the head's layers
  hat: null,
  // the newest row the Record screen last showed (null before the first)
  recordSeen: null,
  // the HatContext read in flight, for the choice it was asked for
  hatPending: null,
};

// `#/<tab>[/<id>][?id=<id>&…]`: the id in the path, or as a query (a
// link another page made), either way one place.
function readRoute() {
  const h = location.hash.replace(/^#\/?/, "");
  const q = h.indexOf("?");
  const pathPart = q < 0 ? h : h.slice(0, q);
  const query = new URLSearchParams(q < 0 ? "" : h.slice(q + 1));
  const slash = pathPart.indexOf("/");
  const tab = slash < 0 ? pathPart : pathPart.slice(0, slash);
  let id = slash < 0 ? "" : decodeURIComponent(pathPart.slice(slash + 1));
  if (!id && query.get("id")) id = query.get("id");
  return { tab: ["org", "board", "hats", "record", "knowledge"].includes(tab) ? tab : "org", id, q: query };
}
function href(tab, id) { return "#/" + tab + (id ? "/" + encodeURIComponent(id) : ""); }

// ---- dom ---------------------------------------------------------------

function el(tag, attrs, ...children) {
  const n = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v === null || v === undefined || v === false) continue;
    if (k === "class") n.className = v;
    else if (k.startsWith("on")) n.addEventListener(k.slice(2), v);
    else if (k === "text") n.textContent = v;
    else n.setAttribute(k, v === true ? "" : v);
  }
  for (const c of children.flat(Infinity)) {
    if (c === null || c === undefined || c === false) continue;
    n.append(c instanceof Node ? c : document.createTextNode(String(c)));
  }
  return n;
}
// ---- theme (the hale UI kit's themes; voice ui/packages/tokens/theme.js) --
//
// Seven themes, every token defined by each, in styles.css. The choice is
// kept under `hale.face.theme` in voice's shape ({v: 1, theme, follow,
// light, dark}): following the system picks between a light and a dark
// theme by `prefers-color-scheme`, else the named one. Applied here, at
// the top of the module in <head>, so the first paint is in the chosen
// theme (an inline script would be, but the face's CSP allows none).
const THEMES = [{"name": "carbon", "label": "Carbon", "scheme": "dark", "pair": "paper"}, {"name": "paper", "label": "Paper", "scheme": "light", "pair": "carbon"}, {"name": "contrast", "label": "High contrast", "scheme": "dark", "pair": "contrast-light"}, {"name": "contrast-light", "label": "High contrast light", "scheme": "light", "pair": "contrast"}, {"name": "blueprint", "label": "Blueprint", "scheme": "dark", "pair": null}, {"name": "vfd", "label": "VFD", "scheme": "dark", "pair": null}, {"name": "ledger", "label": "Ledger", "scheme": "light", "pair": null}];
const THEME_KEY = "hale.face.theme";
function themeNamed(n) { return THEMES.find(t => t.name === n) || THEMES[0]; }
function readThemeChoice() {
  try {
    const s = JSON.parse(localStorage.getItem(THEME_KEY) || "null");
    if (!s || s.v !== 1) return { theme: THEMES[0].name, follow: true };
    return { theme: themeNamed(s.theme).name, follow: s.follow === true };
  } catch (e) { return { theme: THEMES[0].name, follow: true }; }
}
function followPair(choice) {
  const from = themeNamed(choice.theme), other = themeNamed(from.pair);
  return from.scheme === "light" ? { light: from.name, dark: other.name } : { light: other.name, dark: from.name };
}
function resolveTheme(choice) {
  if (!choice.follow) return themeNamed(choice.theme).name;
  const light = window.matchMedia && window.matchMedia("(prefers-color-scheme: light)").matches;
  const p = followPair(choice);
  return light ? p.light : p.dark;
}
function applyTheme() {
  const choice = readThemeChoice();
  document.documentElement.setAttribute("data-theme", resolveTheme(choice));
  return choice;
}
function writeThemeChoice(choice) {
  try {
    const p = followPair(choice);
    localStorage.setItem(THEME_KEY, JSON.stringify({ v: 1, theme: choice.theme, follow: choice.follow, light: p.light, dark: p.dark }));
  } catch (e) { /* no storage: the choice lasts the page */ }
  applyTheme();
  if (S.kcy) render();
}
applyTheme();
if (window.matchMedia) window.matchMedia("(prefers-color-scheme: light)").addEventListener("change", () => { applyTheme(); if (S.kcy) render(); });

const $ = id => document.getElementById(id);

function stateCard(cls, text) { return el("div", { class: "state " + cls, role: "status" }, text); }
function errorText(e) { return e instanceof ReadError ? `${e.code}: ${e.message}` : String(e && e.message || e); }

// ---- loading -------------------------------------------------------------

// `first`: the page's first load, which returns once the application and
// its reads are known, so the page draws while the rest arrive: the chart,
// the board, Hats and the Record say "reading the record…" until the calls
// the head offers (`describe`) and their reads land, and Knowledge draws its
// list when knowledge lands, its forms once the calls are known. A load
// after a write waits for everything, so the receipt's screen is current.
async function loadAll(first = false) {
  S.hat = null; S.hatPending = null;
  const apps = await readJson(`${API}`);
  const item = apps.data && apps.data.items && apps.data.items[0];
  if (!item) throw new ReadError(404, "no_application", "the head serves no record");
  S.app = item.id;
  S.record = apps.source;
  const caps = await read(S.app, "capabilities");
  S.principal = caps.data.principal || null;
  S.reads = caps.data.reads || {};
  // first in line: the head answers one request at a time, and knowledge
  // needs only the application and its reads
  const knowledge = loadKnowledge(first);
  if (first) {
    S.calls = new Set();
    S.reading = true;
    const done = () => {
      S.reading = false;
      if (!S.drawn || !S.route) return;
      // Knowledge, drawn before them, takes the review links and the
      // organization's name from these reads: it is drawn again unless
      // something is being typed there, and the shell is current either way
      if (READING_VIEWS.includes(S.route.tab) || (S.route.tab === "knowledge" && !S.typing)) render();
      else renderShell();
    };
    readTheRest().then(done, done);
    return;
  }
  await Promise.all([readTheRest(), knowledge]);
}

// The calls the head offers, then every read but knowledge's.
async function readTheRest() {
  S.calls = await describe(S.app);
  // Knowledge, drawn before the calls were known, gains its forms (unless
  // something is being typed there; it gains them when the rest lands)
  if (S.reading && S.drawn && S.route && S.route.tab === "knowledge" && !S.knowledgeLoading && !S.typing) render();
  const jobs = [
    command(S.app, "Index", { limit: 200 }).then(x => { S.index = x; }, e => { S.errors.index = e; }),
    // the org chart row; a head without it answers a malformed-call
    // refusal, and the chart falls back to the index's positions
    // every organization's UIs, where this head is a habitat's (`Uis`)
    (S.calls.has("Uis") ? command(S.app, "Uis", { limit: 200 }).then(x => { if (x && x.ok) S.uis = parseList(x.uis); }, () => {}) : Promise.resolve()),
    command(S.app, "Org", { limit: 500 }).then(x => { if (x && x.ok) S.org = x; else S.errors.org = new ReadError(200, "org_refused", (x && (x.why || (x.refusal && x.refusal.reason))) || ""); }, e => { S.errors.org = e; }),
    read(S.app, "dna/reviews?limit=100").then(x => { S.reviews = x.data.items; }, e => { S.errors.reviews = e; }),
    read(S.app, "dna/practices?limit=100").then(x => { S.practices = x.data.items; }, e => { S.errors.practices = e; }),
    readTasks().then(x => { S.tasks = x; }, e => { S.errors.tasks = e; }),
    // the board: every task with the definition it runs and where it stands
    (S.calls.has("Board") ? command(S.app, "Board", { limit: 500 }).then(x => {
      S.board = x && x.ok ? { tasks: parseList(x.tasks), definitions: parseList(x.definitions), me: x.me || "", positions: String(x.my_positions || "").split(" ").filter(Boolean) } : null;
    }, () => { S.board = null; }) : Promise.resolve()),
    // the record's amendments, those waiting for a verdict among them
    (S.calls.has("Amendments") ? command(S.app, "Amendments", { limit: 100 }).then(x => { S.amendments = x && x.ok ? parseList(x.amendments) : []; }, () => { S.amendments = []; }) : Promise.resolve()),
  ];
  await Promise.all(jobs);
}

// The screens drawn from the calls and the reads besides knowledge.
const READING_VIEWS = ["org", "board", "hats", "record"];

// Knowledge is the largest read and on the first load no other screen waits
// for it: it lands on its own and fills in the Knowledge screen if that is
// what is shown. A newer load supersedes an older one still in flight.
function loadKnowledge(first) {
  const mine = S.knowledgeLoad = {};
  // a new load reads relations afresh (a write may have changed them)
  S.relationReads = new Map();
  S.knowledgeLoading = true;
  const land = () => {
    if (S.knowledgeLoad !== mine) return;
    S.knowledgeLoading = false;
    // on the first load the Knowledge screen draws it (a chart without the
    // head's org read takes each position's mandate from it); a load after a
    // write draws once, when it is done, with the write's receipt
    if (first && S.drawn && S.route && (S.route.tab === "knowledge" || (S.route.tab === "org" && !S.org))) render();
  };
  return readAllKnowledge().then(x => { if (S.knowledgeLoad === mine) { S.knowledge = x; S.errors.knowledge = null; } land(); },
    e => { if (S.knowledgeLoad === mine) S.errors.knowledge = e; land(); });
}

// Handed Tasks: the surface's row, which answers wherever the head
// reaches the Ledger.
async function readTasks() {
  const t = await command(S.app, "Tasks", { limit: 200 });
  if (t && t.ok) {
    S.seat = { me: t.me || "", positions: String(t.my_positions || "").split(" ").filter(Boolean), board: !!t.board };
    return parseList(t.tasks);
  }
  throw new ReadError(200, (t && t.code) || (t && t.refusal && t.refusal.kind) || "tasks_refused", (t && (t.why || (t.refusal && t.refusal.reason))) || "");
}

// The knowledge nodes: memory's projection when the head serves it (with
// edges and bindings), else the record's own proposals as the practices
// read lists them, which every record-only head answers.
async function readAllKnowledge() {
  if (S.reads.knowledge !== false) {
    try { return await readProjectedKnowledge(); }
    catch (e) {
      // memory not up, not yet projected, or not this record's: the record's
      // own proposals stand in, and the screen says which it reads
      if (!(e instanceof ReadError) || e.status === 401) throw e;
      S.knowledgeWhy = errorText(e);
    }
  }
  S.knowledgeSource = "record";
  const r = await read(S.app, "dna/practices?limit=100");
  return (r.data.items || []).map(p => ({
    id: p.digest || p.id, kind: p.kind, name: p.name, text: p.text, author: p.author, target: p.target,
    accepted: p.state === "ratified" || p.state === "in force", projection_state: p.state, revision: "", supersedes: p.supersedes || "",
  }));
}

// The list carries each node's summary, not its text (`fields=summary`, up
// to 500 a page); a node's text is read when it is opened. A head that
// predates the summary list refuses the field, and the whole list is read.
async function readProjectedKnowledge() {
  S.knowledgeSource = "memory";
  try { return await readKnowledgePages("fields=summary&limit=500"); }
  catch (e) { if (!(e instanceof ReadError) || e.status !== 400) throw e; }
  return readKnowledgePages("limit=100");
}

async function readKnowledgePages(shape) {
  const items = [];
  let cursor = null, snapshot = null;
  for (let page = 0; page < 20; page++) {
    let q = `dna/knowledge/nodes?${shape}`;
    if (cursor) q += `&cursor=${encodeURIComponent(cursor)}&snapshot=${encodeURIComponent(snapshot)}`;
    const r = await read(S.app, q);
    items.push(...(r.data.items || []));
    snapshot = r.data.page && r.data.page.snapshot;
    if (!r.data.page || !r.data.page.has_more) break;
    cursor = r.data.page.next_cursor;
  }
  return items;
}

// One read of a listed node's whole text, however often it is drawn while
// the read is out: when it answers, the screen is drawn again if that node,
// from the list still shown, is the one open. A failed read may be retried.
const textReads = new WeakMap();
function nodeText(node) {
  let pending = textReads.get(node);
  if (!pending) {
    pending = readNodeText(node);
    textReads.set(node, pending);
    pending.then(() => {
      if (S.route.tab === "knowledge" && S.route.id === node.id && (S.knowledge || []).includes(node)) render();
    }, () => { textReads.delete(node); });
  }
  return pending;
}

// One node with its whole text (`nodes?id=`), merged into the listed node.
async function readNodeText(node) {
  const r = await read(S.app, `dna/knowledge/nodes?id=${encodeURIComponent(node.id)}&limit=1`);
  const full = (r.data.items || []).find(x => x.id === node.id);
  if (!full || typeof full.text !== "string") throw new ReadError(404, "node_gone", "the node is no longer in memory");
  Object.assign(node, full);
  return node;
}

// An entry's relations are read once per load of knowledge, however often
// the screen is drawn: the head answers one request at a time, and an
// overview drawn three times on a first load had sent its reads three times
// (GH #2306). A failed read may be tried again.
function readNodeRelations(id) {
  const reads = S.relationReads || (S.relationReads = new Map());
  let pending = reads.get(id);
  if (!pending) {
    pending = readNodeRelationsNow(id);
    reads.set(id, pending);
    const drop = () => { if (reads.get(id) === pending) reads.delete(id); };
    pending.then(r => { if (S.knowledgeSource === "memory" && (r.edges === null || r.bindings === null)) drop(); }, drop);
  }
  return pending;
}

async function readNodeRelationsNow(id) {
  if (S.knowledgeSource !== "memory") {
    // a record-only head: a proposal's binding is its target
    const n = (S.knowledge || []).find(k => k.id === id);
    return { edges: null, bindings: n && n.target ? [{ target: n.target, author: n.author, class: "" }] : [] };
  }
  const q = `id=${encodeURIComponent(id)}&limit=100`;
  const [edges, bindings] = await Promise.all([
    read(S.app, `dna/knowledge/edges?${q}`).then(r => r.data.items || [], () => null),
    read(S.app, `dna/knowledge/bindings?${q}`).then(r => r.data.items || [], () => null),
  ]);
  return { edges, bindings };
}

// ---- the organization: positions from the index, mandates from knowledge ----

function parseList(s) { if (Array.isArray(s)) return s; try { const v = JSON.parse(s || "[]"); return Array.isArray(v) ? v : []; } catch (e) { return []; } }

// Positions as a tree. A position `a/b` sits under the position `a` when
// the record states one, else under the part `a`; a bare name sits under the
// purpose. A grafted organism is a child organization. Until the head's org
// read lands, `under` is read from the name.
function organization() {
  const idx = S.index || {};
  let positions, parts = new Map();
  if (S.org) {
    // the graph's chart: what each position sits under is the record's
    positions = parseList(S.org.positions).map(p => ({
      id: p.id, name: p.name, kind: "position", text: p.text || "", under: p.under || "",
      holders: p.holders || [], reviews: p.reviews || [], roles: p.roles || [],
      // the position's own layer of a hat: its prompt and model role (else
      // the org's default), and the charter in force
      model: p.model || "", prompt: p.prompt || "", charter: p.charter || "",
      // the position's own user at the habitat's forge ("" for none)
      forgeUser: p.forge_user || "",
      twoPerson: !!p.two_person, agentsApprove: !!p.agents_approve,
      state: p.state || "stated", review: p.review || "", amendment: p.amendment || "",
      mandate: { state: p.mandate === "" ? "none" : p.mandate, node: mandateOf(p.name).node },
    }));
    for (const part of parseList(S.org.parts)) parts.set(part.id, { id: part.id, name: part.name || part.id.slice(part.id.indexOf(":") + 1), kind: "part", nodeKind: part.kind, text: part.text || "", children: [] });
  } else {
    positions = parseList(idx.positions).map(p => ({
      id: "position:" + p.name, name: p.name, kind: "position", text: "", under: "",
      holders: String(p.holders || "").split(",").map(s => s.trim()).filter(Boolean), reviews: [], roles: [],
      state: "stated", review: "", mandate: mandateOf(p.name),
    }));
  }
  const byId = new Map(positions.map(p => [p.id, p]));
  const byName = new Map(positions.map(p => [p.name, p]));
  const roots = [];
  for (const p of positions) {
    p.children = p.children || [];
    // the recorded parent first; a name's prefix stands in where the
    // record states none
    let over = p.under && p.under !== p.id ? p.under : "";
    if (!over) {
      const cut = p.name.lastIndexOf("/");
      if (cut >= 0) over = byName.has(p.name.slice(0, cut)) ? "position:" + p.name.slice(0, cut) : "part:" + p.name.slice(0, cut);
    }
    if (!over || over.startsWith("purpose:")) { roots.push(p); continue; }
    if (byId.has(over)) { const o = byId.get(over); (o.children = o.children || []).push(p); continue; }
    if (!parts.has(over)) parts.set(over, { id: over, name: over.slice(over.indexOf(":") + 1), kind: "part", children: [] });
    const part = parts.get(over);
    if (!roots.includes(part)) roots.push(part);
    part.children.push(p);
  }
  for (const part of parts.values()) if (part.children.length && !roots.includes(part)) roots.push(part);
  for (const o of parseList(S.org ? S.org.organisms : idx.organisms)) {
    roots.push({ id: "organism:" + o.name, name: o.name, kind: "organism", face: o.face, head: o.head, state: o.state, pulse: o.pulse, purpose: o.purpose, children: [] });
  }
  return { roots, byId: new Map([...positions, ...parts.values()].map(n => [n.id, n])) };
}

function mandateOf(name) {
  const nodes = S.knowledge || [];
  const m = nodes.find(n => n.kind === "mandate" && (n.name === "mandate/" + name || n.name === "design/mandate-" + name));
  if (!m) return { state: "none", node: null };
  return { state: m.accepted ? "ratified" : (m.projection_state || "proposed"), node: m };
}

// ---- the chart: a top-down tree of boxes ---------------------------------

// A holder's kind, read off its node id: a person is a bare name, a firm an
// `organization:` node, an agent an `agent:` node (a leg's `leg:` too).
function holderKind(h) {
  const s = String(h || "");
  if (s.startsWith("organization:")) return "organization";
  if (s.startsWith("agent:") || s.startsWith("leg:")) return "agent";
  return "person";
}
function holderName(h) { const s = String(h || ""); const c = s.indexOf(":"); return c < 0 ? s : s.slice(c + 1); }
// A holder as an avatar: a ring for a person, a dashed square for an
// agent, a plain square for an organization; the name is its title.
function avatar(h) {
  const k = holderKind(h), n = holderName(h);
  const two = n.replace(/[^\p{L}\p{N}]/gu, "").slice(0, 2) || "?";
  return el("span", { class: "av " + k, title: n + (k === "person" ? "" : " (" + k + ")"), "aria-hidden": "true" },
    two.charAt(0).toUpperCase() + two.slice(1));
}

// The steps waiting on a position: the open Tasks handed to it or at it.
function openAt(id) { return boardTasks().filter(t => active(t) && t.position === id).length; }

// A grafted organism's face, entered signed in: the head's route hands a
// visitor signed in here into that face with its own launch token.
function organismFace(n) { return "/organisms/" + encodeURIComponent(n.name) + "/face"; }

// One box of the chart. A position's shows who holds it (or that it is
// vacant, or proposed and waiting on the Board), the steps waiting on it,
// and its model role; selecting it opens the inspector, as its link.
function box(n, current) {
  if (n.kind === "organism") {
    return el("a", { class: "box organism", href: organismFace(n), target: "_blank", rel: "noopener" },
      el("span", { class: "name" }, n.name), el("span", { class: "sub" }, "child organization"));
  }
  if (n.kind === "part") {
    return el("a", { class: "box part", href: href("org", n.id), "aria-current": n.id === current ? "true" : null },
      el("span", { class: "name" }, n.name), el("span", { class: "sub" }, n.nodeKind || "part"));
  }
  const proposed = n.state === "proposed";
  const vacant = !proposed && !n.holders.length;
  const open = openAt(n.id);
  // an amendment waiting for a verdict touches it
  const pending = pendingAt(n.id).length > 0;
  const said = (proposed ? "proposed" : vacant ? "vacant" : "held by " + n.holders.map(holderName).join(", ")) + (pending ? ", in a pending amendment" : "");
  const cls = ["box", "position", vacant && "vacant", proposed && "proposed", pending && "pending", n.id === "position:board" && "root"].filter(Boolean).join(" ");
  return el("a", { class: cls, href: href("org", n.id), "aria-current": n.id === current ? "true" : null,
      "aria-label": n.name + ", " + said + (open ? ", " + open + " open" : "") },
    el("span", { class: "name" }, n.name),
    el("span", { class: "people" },
      proposed || vacant ? el("span", { class: "flag" }, proposed ? "proposed" : "vacant") : n.holders.map(avatar),
      open ? el("span", { class: "open", title: "steps waiting on this position" }, open + " open") : ""),
    el("span", { class: n.model ? "role" : "role default" }, n.model || "org default"));
}

function branch(n, current) {
  const kids = n.children || [];
  return el("li", {}, box(n, current), kids.length ? el("ul", {}, kids.map(c => branch(c, current))) : "");
}

// The chart top-down: the purpose at the top, every position under what it
// sits under, joined by connector lines. It is as wide as it needs to be and
// scrolls sideways inside its own frame, never the page.
function chartTree(org, current) {
  const purpose = (S.org && S.org.purpose) || (S.index && S.index.purpose) || "";
  return el("div", { class: "ocwrap", role: "group", tabindex: "0", "aria-label": "The chart, top down" },
    el("div", { class: "oc" }, el("ul", {}, el("li", {},
      el("div", { class: "box purpose", title: purpose },
        el("span", { class: "sub" }, "purpose"), el("span", { class: "name" }, purpose ? purpose.split(".")[0] : "the organization")),
      org.roots.length ? el("ul", {}, org.roots.map(r => branch(r, current))) : ""))));
}

// Bring the selected box (else the top) into the middle of the frame.
function centreChart(frame) {
  if (!frame.isConnected || frame.scrollWidth <= frame.clientWidth) return;
  const target = frame.querySelector('[aria-current="true"]') || frame.querySelector(".box.purpose");
  if (!target) return;
  const f = frame.getBoundingClientRect(), b = target.getBoundingClientRect();
  frame.scrollLeft += (b.left + b.width / 2) - (f.left + f.width / 2);
}

function chartLegend() {
  const swatch = k => el("span", { class: "av " + k, "aria-hidden": "true" });
  return el("div", { class: "oc-legend" },
    el("span", {}, swatch("person"), "person"), el("span", {}, swatch("agent"), "agent"), el("span", {}, swatch("organization"), "organization"),
    el("span", { class: "mono" }, "model role"), el("span", {}, "n open: steps waiting on the position"),
    el("span", {}, "dashed: vacant, or proposed and waiting on the Board"),
    el("span", { class: "pending-key" }, "outlined: in an amendment waiting for a verdict"));
}

function renderOrg(main) {
  if (S.errors.index) { main.append(stateCard("unavailable", "the record's index is unavailable: " + errorText(S.errors.index))); return; }
  const org = organization();
  const current = S.route.id;
  const frame = chartTree(org, current);
  const canvas = el("section", { class: "panel", "aria-label": "Org chart" },
    el("header", {}, el("h2", {}, "Organization"), el("span", { class: "note" }, S.index && S.index.purpose ? S.index.purpose.split(".")[0] + "." : "")),
    org.roots.length ? [frame, chartLegend()] : stateCard("", "the record states no positions yet"),
  );
  if (org.roots.length) queueMicrotask(() => centreChart(frame));
  const insp = el("aside", { class: "panel insp", "aria-label": "Inspector" });
  const node = org.byId.get(current);
  if (!node) {
    insp.append(el("h2", {}, "Select a position"), el("p", { class: "note" }, "A position is a seat in the organization: who holds it and what it is responsible for. Click one in the chart to see it and change it."));
  } else if (node.kind === "part") {
    insp.append(el("h2", {}, node.name), el("p", { class: "note" }, "A part of the organization its positions sit under."));
  } else {
    insp.append(positionInspector(node, org));
  }
  // the chart takes the width; the selected position opens beneath it,
  // beside the amendment being drafted and those waiting for a verdict
  const amending = S.calls.has("Amend");
  main.append(el("div", { class: "org-screen" }, canvas,
    el("div", { class: "org-below" + (amending ? "" : " single") }, insp,
      amending ? el("div", { class: "org-side" }, draftPanel(), amendmentsPanel()) : "")));
}

function positionInspector(n, org) {
  const wrap = el("div", {});
  wrap.append(el("h2", {}, n.name));
  // its charter: what the position is for, in the record's words
  wrap.append(el("p", { class: "charter" + (charterOf(n) ? "" : " note") }, charterOf(n) || "No charter yet."));
  if (S.calls.has("Amend")) wrap.append(stepActions(n, org), stepForm(n, org));
  const open = openAt(n.id);
  const dl = el("dl", {},
    el("dt", {}, "id"), el("dd", { class: "mono" }, n.id),
    n.state === "proposed" ? el("dt", {}, "state") : "", n.state === "proposed" ? el("dd", {}, el("span", { class: "badge proposed" }, "proposed"), n.amendment ? el("span", { class: "mono" }, " in ", n.amendment) : n.review ? el("span", {}, " · ", el("a", { href: href("board", n.review) }, "the Review")) : "") : "",
    el("dt", {}, "holders"), el("dd", { class: n.holders.length ? "holders" : "note" }, n.holders.length ? n.holders.map(h => el("span", { class: "holder" }, avatar(h), holderName(h), holderKind(h) === "person" ? "" : el("span", { class: "note" }, " " + holderKind(h)))) : "vacant"),
    el("dt", {}, "model role"), el("dd", { class: n.model ? "mono" : "note" }, n.model || "the org's default"),
    el("dt", {}, "prompt"), el("dd", { class: n.prompt ? "prompt" : "note" }, n.prompt || "the org's default"),
    n.forgeUser ? el("dt", {}, "forge user") : "", n.forgeUser ? el("dd", { class: "mono" }, n.forgeUser) : "",
    n.twoPerson ? el("dt", {}, "review") : "", n.twoPerson ? el("dd", {}, "a change to it needs two people") : "",
    el("dt", {}, "open steps"), el("dd", { class: open ? "" : "note" }, open ? open + " waiting on this position" : "none"),
    el("dt", {}, "mandate"), el("dd", {}, el("span", { class: "badge " + n.mandate.state }, n.mandate.state)),
    n.reviews && n.reviews.length ? el("dt", {}, "signs") : "", n.reviews && n.reviews.length ? el("dd", {}, n.reviews.map(r => el("div", { class: "mono" }, r))) : "",
    n.roles && n.roles.length ? el("dt", {}, "roles") : "", n.roles && n.roles.length ? el("dd", {}, n.roles.join(" ")) : "",
  );
  wrap.append(dl);
  if (n.mandate.node) wrap.append(el("p", { class: "text" }, typeof n.mandate.node.text === "string" ? n.mandate.node.text : (n.mandate.node.summary || "")), el("p", { class: "note mono" }, n.mandate.node.name, " · ", n.mandate.node.id.slice(0, 19)));
  const reviews = (S.reviews || []).filter(r => r.state === "pending" && (r.id === n.review || names(r.question || "", n.name)));
  if (reviews.length) wrap.append(el("h3", {}, "waiting for approval"), el("ul", {}, reviews.map(r => el("li", {}, el("a", { href: href("board", r.id) }, r.question)))));
  return wrap;
}

// Whether a Review's question names the position `name`: a word of it, as
// a batch's question names each step's positions, or in backticks.
function names(q, name) {
  if (q.includes("`" + name + "`")) return true;
  return q.split(/[\s,:()]+/).includes(name);
}

// The sentence the record gives a position nobody described yet.
function isDefaultText(n) { return n.text === "The position " + n.name + "."; }

// The chart's stated positions, from the organization the inspector was handed.
function statedPositions(org) { return [...org.byId.values()].filter(p => p.kind === "position" && p.state !== "proposed"); }

// Whether the position `id` sits under `root` in the chart.
function descends(org, id, root) {
  let cur = org.byId.get(id), hops = 0;
  while (cur && hops++ < 64) { if (cur.id === root) return true; cur = org.byId.get(cur.under); }
  return false;
}

// ---- amendments: the one way the chart changes (GH #2274) ---------------
//
// Selecting a position offers its changes; each adds a step to a draft
// amendment instead of being sent alone. The draft is checked as a whole
// (`BatchPreview`, a read): the chart lines it adds and takes out, and
// whether it applies at once or waits for a verdict, and why, as the head
// judges it for the person asking. Submitting sends it as one `Amend`.
// Amendments that wait for a verdict are listed beside the draft and
// marked on the chart.

// A step of the draft: the batch line the head takes, and what it says.
function draftStep(line, said) { return { line, said }; }

function draftText() { return S.draft.map(s => s.line + "\n").join(""); }

// Adds a step and checks the draft again.
function addStep(step) {
  S.draft.push(step);
  S.form = null;
  S.draftCheck = null;
  render();
}

// The model roles a position may name: the habitat's categories, a mode
// (think, tools, do) and a size (quick, standard, deep).
const MODEL_ROLES = ["think", "tools", "do"].flatMap(m => ["quick", "standard", "deep"].map(s => m + "." + s));

// The changes the selected position offers, each opening its own small
// form that adds one step (two for a new position with its holder).
function stepActions(n, org) {
  const offer = (op, label, cls) => el("button", { type: "button", class: "ghost" + (cls ? " " + cls : ""), "aria-pressed": S.form && S.form.op === op && S.form.pos === n.id ? "true" : "false",
    onclick: () => { S.form = S.form && S.form.op === op && S.form.pos === n.id ? null : { op, pos: n.id }; render(); } }, label);
  const proposed = n.state === "proposed";
  return el("div", { class: "step-actions", role: "group", "aria-label": "Change this position" },
    proposed ? "" : offer("open", "+ Position under"),
    offer("fill", "Fill"),
    n.holders.length ? offer("vacate", "Vacate") : "",
    !proposed && n.id !== "position:board" ? offer("move", "Move") : "",
    !proposed && n.id !== "position:board" ? offer("close", "Close", "danger") : "",
    proposed ? "" : offer("charter", "Charter"),
    proposed ? "" : offer("text", "Description"),
    proposed ? "" : offer("prompt", "Prompt"),
    proposed ? "" : offer("model", "Model role"));
}

// The form for the step being added to the selected position.
function stepForm(n, org) {
  const f = S.form;
  if (!f || f.pos !== n.id) return "";
  const add = (fields, make, label) => el("form", { class: "act step-form", "aria-label": label, onsubmit: ev => {
    ev.preventDefault();
    const steps = make();
    if (!steps) return;
    S.draft.push(...steps.slice(0, -1));
    addStep(steps[steps.length - 1]);
  } },
    el("h3", {}, label), ...fields,
    el("div", { class: "actions" },
      el("button", { class: "primary", type: "submit" }, "Add to amendment"),
      el("button", { type: "button", onclick: () => { S.form = null; render(); } }, "Cancel")));
  if (f.op === "open") {
    const name = el("input", { name: "name", placeholder: "e.g. support", required: true });
    const charter = el("input", { name: "charter", placeholder: "what it is for, one line", required: true });
    const holder = el("input", { name: "holder", list: "step-people", placeholder: "optional: a person or an agent" });
    return add([el("label", {}, "name", name), el("label", {}, "charter", charter), el("label", {}, "held by", holder), peopleList("step-people")], () => {
      const p = name.value.trim().replace(/^position:/, "");
      const who = holder.value.trim();
      const steps = [draftStep(`open ${p} under ${n.id} | ${charter.value.trim()}`, `Open ${p} under ${n.name}`)];
      if (who) steps.push(draftStep(`fill ${p} ${who}`, `${who} holds ${p}`));
      return steps;
    }, "New position under " + n.name);
  }
  if (f.op === "fill") {
    const holder = el("input", { name: "holder", list: "step-people", placeholder: "a person or an agent", required: true });
    return add([el("label", {}, "who", holder), peopleList("step-people")],
      () => [draftStep(`fill ${n.id} ${holder.value.trim()}`, `${holder.value.trim()} holds ${n.name}`)], "Fill " + n.name);
  }
  if (f.op === "vacate") {
    const who = el("select", { name: "holder" }, n.holders.map(h => el("option", { value: h }, holderName(h))));
    return add([el("label", {}, "who leaves", who)],
      () => [draftStep(`vacate ${n.id} ${who.value}`, `${holderName(who.value)} leaves ${n.name}`)], "Vacate " + n.name);
  }
  if (f.op === "move") {
    const choices = statedPositions(org).filter(p => p.id !== n.id && !descends(org, p.id, n.id));
    const under = el("select", { name: "under" }, choices.map(p => el("option", { value: p.id, selected: p.id === n.under ? "" : null }, p.name)));
    return add([el("label", {}, "under", under)],
      () => [draftStep(`move ${n.id} under ${under.value}`, `Move ${n.name} under ${posName(under.value)}`)], "Move " + n.name);
  }
  if (f.op === "close") {
    const up = org.byId.get(n.under);
    const open = openAt(n.id);
    return add([el("p", { class: "note" }, "Its positions move up to ", up ? up.name : "the top", ".", open ? ` Its ${open} open step${open === 1 ? "" : "s"} would have no one to take ${open === 1 ? "it" : "them"}.` : "")],
      () => [draftStep(`close ${n.id}`, `Close ${n.name}`)], "Close " + n.name);
  }
  // `charter` restates the position's charter: the applied amendment
  // states it as the mandate, and the Org read's `charter` follows it.
  if (f.op === "charter") {
    const text = el("input", { name: "charter", value: n.charter || "", placeholder: "what it is for, one line", required: true });
    return add([el("label", {}, "charter", text)],
      () => [draftStep(`charter ${n.id} | ${text.value.trim()}`, `${n.name}'s charter: ${text.value.trim()}`)], "Charter of " + n.name);
  }
  // `amend` restates the position's description, the sentence the chart
  // shows (the Org read's `text`); its charter is a field of its own.
  if (f.op === "text") {
    const text = el("input", { name: "description", value: isDefaultText(n) ? "" : n.text || "", placeholder: "what the chart says of it, one line", required: true });
    return add([el("label", {}, "description", text)],
      () => [draftStep(`amend ${n.id} | ${text.value.trim()}`, `${n.name}'s description: ${text.value.trim()}`)], "Description of " + n.name);
  }
  if (f.op === "prompt") {
    const text = el("textarea", { name: "prompt", placeholder: "empty: the org's default" });
    text.value = n.prompt || "";
    return add([el("label", {}, "prompt", text)], () => {
      const v = text.value.replace(/\s+/g, " ").trim();
      return [draftStep(`set ${n.id} prompt${v ? " " + v : ""}`, `${n.name}'s prompt: ${v || "the org's default"}`)];
    }, "Prompt of " + n.name);
  }
  if (f.op === "model") {
    const role = el("input", { name: "model", list: "model-roles", value: n.model || "", placeholder: "empty: the org's default" });
    return add([el("label", {}, "model role", role), el("datalist", { id: "model-roles" }, MODEL_ROLES.map(r => el("option", { value: r })))], () => {
      const v = role.value.trim();
      return [draftStep(`set ${n.id} model${v ? " " + v : ""}`, `${n.name}'s model role: ${v || "the org's default"}`)];
    }, "Model role of " + n.name);
  }
  return "";
}

// A position's charter: the mandate in force, else the text it was stated with.
function charterOf(n) { return n.charter || (n.text && !isDefaultText(n) ? n.text : ""); }

// The draft, checked: the steps, the chart lines they add and take out,
// and the head's answer on whether it applies directly or goes to review.
function draftPanel() {
  const panel = el("section", { class: "panel draft", id: "draft", "aria-label": "Amendment draft" });
  panel.append(el("header", {}, el("h2", {}, "Amendment draft"), el("span", { class: "badge" }, S.draft.length + " step" + (S.draft.length === 1 ? "" : "s"))));
  if (!S.draft.length) {
    panel.append(el("p", { class: "note" }, "Every change to the chart is an amendment: one or more steps, approved or refused as a whole. Select a position, then use its changes to add steps."));
    return panel;
  }
  panel.append(el("ol", { class: "steps" }, S.draft.map((s, i) => el("li", {},
    el("span", { class: "said" }, s.said), el("span", { class: "mono line" }, s.line),
    el("button", { type: "button", class: "ghost danger", "aria-label": "Remove step " + (i + 1), onclick: () => { S.draft.splice(i, 1); S.draftCheck = null; render(); } }, "✕")))));
  const text = draftText();
  const check = S.draftCheck && S.draftCheck.text === text ? S.draftCheck : null;
  if (!check) {
    panel.append(el("div", { class: "receipt" }, "checking…"));
    checkDraft(text);
    return panel;
  }
  if (check.error) { panel.append(el("div", { class: "receipt refused" }, check.error)); return panel; }
  const p = check.preview;
  if (!p.ok) {
    panel.append(el("div", { class: "verdict blocked", role: "status", "aria-label": "Approval" }, el("b", {}, "This draft can't be applied"), p.why || p.code || "refused"),
      el("div", { class: "actions" }, el("button", { type: "button", onclick: discardDraft }, "Discard")));
    return panel;
  }
  const lines = [...(p.added || "").split("\n").filter(Boolean).map(l => el("div", { class: "mono add" }, "+ " + l)),
                 ...(p.removed || "").split("\n").filter(Boolean).map(l => el("div", { class: "mono del" }, "- " + l))];
  panel.append(el("div", { class: "preview" }, el("div", { class: "diff" }, ...(lines.length ? lines : [el("div", { class: "note" }, "this changes nothing")]))));
  // whose approval it needs, as the head judges it for the person asking on
  // the chart before the change: applies directly, goes to review (and who
  // decides), or refused, with the reason
  const v = approvalOf(check);
  const need = v.kind;
  panel.append(need
    ? el("div", { class: "verdict " + need, role: "status", "aria-label": "Approval" },
        el("b", {}, need === "direct" ? "Applies directly" : need === "review" ? "Goes to review" : "Can't be applied"),
        v.why || "",
        need === "review" && v.deciders.length ? el("div", { class: "deciders" }, "Decided by ", v.deciders.map(d => el("span", { class: "holder" }, avatar(d), nameOrYou(d)))) : "")
    : el("div", { class: "verdict", role: "status", "aria-label": "Approval" }, el("b", {}, "Approval"), "This head does not say before submitting whether the draft applies directly or goes to review."));
  const pending = (check.approval && check.approval.pending) || p.pending;
  if (pending) panel.append(el("p", { class: "note" }, "The same steps already wait for a verdict: ", el("span", { class: "mono" }, pending)));
  const out = el("div", {});
  panel.append(el("div", { class: "actions" },
    need === "blocked" || !lines.length ? "" : el("button", { type: "button", class: "primary", onclick: () => submitDraft(out, text) }, need === "direct" ? "Apply amendment" : "Propose amendment"),
    el("button", { type: "button", onclick: discardDraft }, "Discard")), out);
  return panel;
}

// The head's approval answer for the draft (`AmendmentPreview`), or, from
// a head without that read, what its `BatchPreview` says of it: `kind`
// direct, review or blocked ("" when the head says nothing), who decides
// and why.
function approvalOf(check) {
  const a = check.approval || check.preview || {};
  const raw = String(a.kind || a.need || "");
  const kind = raw === "refused" || raw === "blocked" ? "blocked" : raw === "direct" || raw === "review" ? raw : "";
  const deciders = String(a.deciders || a.decided_by || "").split(/[\s,]+/).filter(Boolean);
  return { kind, deciders, why: a.why || a.reason || a.need_why || "" };
}
function nameOrYou(who) { const me = S.seat.me || (S.principal && S.principal.name) || ""; return who === me ? "You" : holderName(who); }

function discardDraft() { S.draft = []; S.draftCheck = null; render(); }

// Checks the draft against the record's head, then redraws the draft
// alone, so a form being typed in is left as it is.
async function checkDraft(text) {
  let check;
  try {
    const [preview, approval] = await Promise.all([
      command(S.app, "BatchPreview", { steps: text }),
      S.calls.has("AmendmentPreview") ? command(S.app, "AmendmentPreview", { steps: text }).catch(e => ({ ok: false, why: errorText(e) })) : Promise.resolve(null),
    ]);
    check = { text, preview, approval };
  }
  catch (e) { check = { text, error: errorText(e) }; }
  if (draftText() !== text) return;
  S.draftCheck = check;
  const old = document.getElementById("draft");
  if (old) old.replaceWith(draftPanel());
}

// Sends the draft as one amendment and shows what the record answered:
// applied (the chart changed), waiting for a verdict, or refused.
async function submitDraft(out, text) {
  out.replaceChildren(el("div", { class: "receipt" }, "submitting…"));
  try {
    const reply = await command(S.app, "Amend", { request_id: requestId(), record_head: S.record.record_head, steps: text });
    const s = reply && reply.receipt && (reply.receipt.structure || reply.receipt);
    if (!reply || reply.ok === false) { out.replaceChildren(receiptCard(reply, "")); return; }
    if (s && s.state === "refused") { out.replaceChildren(verdictCard(s)); return; }
    const state = s && s.state;
    S.draft = [];
    S.draftCheck = null;
    if (state === "applied" || state === "review") {
      S.receipt = { tab: S.route.tab, id: S.route.id, card: verdictCard(s) };
      try { await loadAll(); } catch (e) { /* the next render says what could not be read */ }
      render();
    } else {
      await settled(reply, "Submitted: waiting for the record to answer.");
      follow();
    }
  } catch (e) { out.replaceChildren(el("div", { class: "receipt refused" }, errorText(e))); }
}

// What the head answered a submitted amendment, as the draft's Approval
// box: applied directly (green), waiting for a verdict and from whom
// (amber), or refused (red), each with the head's reason.
function verdictCard(s) {
  const st = s.state;
  const deciders = String(s.warning || "").split(" ").filter(Boolean);
  return el("div", { class: "verdict " + (st === "applied" ? "direct" : st === "review" ? "review" : "blocked"), role: "status", "aria-label": "Verdict" },
    el("b", {}, st === "applied" ? "Applied directly" : st === "review" ? "Goes to review" : "Refused"),
    s.why || "",
    st === "review" && deciders.length ? el("div", { class: "deciders" }, "Decided by ", deciders.map(d => el("span", { class: "holder" }, avatar(d), holderName(d)))) : "",
    st === "review" && s.review_id ? el("div", { class: "note mono" }, s.review_id) : "");
}

// ---- amendments waiting for a verdict -------------------------------------

function pendingAmendments() { return (S.amendments || []).filter(a => a.state === "review"); }

// The positions an amendment's steps touch: the name after each verb, and
// what an `open` or a `move` puts it under.
function touched(a) {
  const out = new Set();
  const id = w => w.includes(":") ? w : "position:" + w;
  for (const line of String(a.steps || "").split("\n")) {
    const w = line.split("|")[0].trim().split(/\s+/);
    if (w.length < 2) continue;
    out.add(id(w[1]));
    const u = w.indexOf("under");
    if (u > 0 && w[u + 1]) out.add(id(w[u + 1]));
  }
  return out;
}
function pendingAt(id) { return pendingAmendments().filter(a => touched(a).has(id)); }

function amendmentsPanel() {
  const pending = pendingAmendments();
  if (!pending.length) return "";
  const me = S.seat.me || (S.principal && S.principal.name) || "";
  return el("section", { class: "panel", "aria-label": "Waiting for a verdict" },
    el("header", {}, el("h2", {}, "Waiting for a verdict"), el("span", { class: "badge pending" }, String(pending.length))),
    el("ul", { class: "amendments" }, pending.map(a => {
      const deciders = String(a.deciders || "").split(" ").filter(Boolean);
      // whoever asked never decides it, but a person may decide what their
      // agent asked (the record keeps the person in `by` with `agent` set)
      const mine = !!me && deciders.includes(me) && (a.by !== me || !!a.agent) && S.calls.has("AmendmentDecide");
      const out = el("div", {});
      return el("li", {},
        el("div", { class: "head" }, el("span", { class: "mono" }, a.id), " asked by ", el("span", { class: "holder" }, avatar(a.by), holderName(a.by)), a.agent ? el("span", { class: "note" }, " (their agent)") : ""),
        el("div", { class: "mono line" }, String(a.steps || "").trim().split("\n").map(l => el("div", {}, l))),
        a.why ? el("div", { class: "note" }, a.why) : "",
        el("div", { class: "deciders" }, "Decided by ", deciders.map(d => el("span", { class: "holder" }, avatar(d), holderName(d)))),
        mine ? el("div", { class: "actions" },
          el("button", { type: "button", class: "primary", onclick: () => decide(out, a, "approve") }, "Approve"),
          el("button", { type: "button", class: "danger", onclick: () => decide(out, a, "reject") }, "Reject")) : "",
        out);
    })));
}

async function decide(out, a, verdict) {
  out.replaceChildren(el("div", { class: "receipt" }, "sending…"));
  try {
    const reply = await command(S.app, "AmendmentDecide", { request_id: requestId(), record_head: S.record.record_head, amendment: a.id, verdict, comment: "" });
    const refusal = await settled(reply, verdict === "approve" ? `${a.id} approved: the chart has changed.` : `${a.id} rejected.`);
    if (refusal) out.replaceChildren(refusal);
  } catch (e) { out.replaceChildren(el("div", { class: "receipt refused" }, errorText(e))); }
}

// After a change the organization settles in its own time (a Review
// approved is applied by the organization, not the head): read the chart,
// the Reviews and the Tasks again every 2 s for a minute, drawing the
// screen again when what they say changed.
let following = 0;
function follow() {
  const mine = ++following;
  const seen = () => JSON.stringify([S.org && S.org.positions, (S.reviews || []).map(r => r.id + r.state), (S.amendments || []).map(a => a.id + a.state)]);
  let last = seen(), n = 0;
  const tick = async () => {
    if (mine !== following || ++n > 30) return;
    await Promise.all([
      command(S.app, "Org", { limit: 500 }).then(x => { if (x && x.ok) S.org = x; }, () => {}),
      read(S.app, "dna/reviews?limit=100").then(x => { S.reviews = x.data.items; }, () => {}),
      S.calls.has("Amendments") ? command(S.app, "Amendments", { limit: 100 }).then(x => { if (x && x.ok) S.amendments = parseList(x.amendments); }, () => {}) : Promise.resolve(),
    ]);
    const now = seen();
    if (now !== last && mine === following) {
      last = now;
      // a form someone is typing in is not redrawn under them
      const typing = document.activeElement && ["INPUT", "TEXTAREA", "SELECT"].includes(document.activeElement.tagName) && document.activeElement.value;
      if (!typing) render();
    }
    setTimeout(tick, 2000);
  };
  setTimeout(tick, 2000);
}

// A write that landed moves the record: read it again so every later
// command carries the current head and the board shows what the write
// opened, keeping the receipt in view on the screen it came from.
// Answers the refusal's card for the form to show; a landed write's card
// rides the re-rendered screen instead, and the form, now detached, gets
// nothing back.
// `where` is the screen the write was made from, taken when it was
// submitted (another may be open by the time the head answers).
async function settled(reply, said, where = { tab: S.route.tab, id: S.route.id }) {
  const card = receiptCard(reply, said);
  if (!reply || reply.ok === false) return card;
  S.receipt = { tab: where.tab, id: where.id, card };
  try { await loadAll(); } catch (e) { card.append(el("div", { class: "note" }, "the record could not be read again: " + errorText(e))); }
  render();
  return null;
}

function receiptCard(reply, said) {
  if (!reply || reply.ok === false) return el("div", { class: "receipt refused" }, "refused: ", (reply && reply.code) || "unknown", " ", receiptWhy(reply));
  return el("div", { class: "receipt" }, said, el("br"), el("span", { class: "mono" }, "head ", String(reply.head || "").slice(0, 12), " · revision ", String(reply.revision || "")), receiptWhy(reply));
}
function receiptWhy(reply) {
  const r = reply && reply.receipt;
  const s = r && (r.structure || r);
  const why = s && (s.why || s.warning);
  return why ? el("div", { class: "note" }, why) : "";
}

// ---- the board: every task runs a definition (GH #2274) -----------------
//
// The head keeps the board (`Board`): each task with the definition it
// runs, the step it stands at and that step's state, so the columns are a
// projection of what the record stores, never worked out here. To do (the
// step open), Doing (taken), Awaiting verdict (a verdict step), Done.
// One rule authorizes a step: hold its position. The buttons a card offers
// follow it for whoever is signed in; the head is the authority, and says
// why when it refuses.

const COLUMNS = [["todo", "To do"], ["doing", "Doing"], ["verdict", "Awaiting verdict"], ["done", "Done"]];

// The board's tasks: the head's, or, from a head without the `Board` read,
// the handed Tasks read as one-offs.
function boardTasks() {
  if (S.board) return S.board.tasks;
  return (S.tasks || []).map(t => {
    const open = isOpen(t);
    const pos = t.position || (isPosition(t.assignee) ? t.assignee : "");
    return {
      id: t.id, title: t.outcome || t.id, definition: "one-off", steps: [{ name: "Do it", at: "$assignee", kind: "work", brief: "" }],
      step: 0, step_name: "Do it", step_kind: "work", position: pos, assignee: pos,
      state: !open ? "done" : t.taken ? "taken" : "open", column: !open ? "done" : t.taken ? "doing" : "todo",
      by: t.taken ? t.assignee : "", status: open ? "active" : (t.state === "failed" ? "failed" : "done"),
      opened_by: t.opened_by || "", history: [], notes: 0, stuck: "", links: [], amendment: "", legacy: true, solo: t,
    };
  });
}
function definitionsOf() {
  const given = S.board ? S.board.definitions : [];
  return given.length ? given : [{ name: "one-off", title: "One-off", steps: [{ name: "Do it", at: "$assignee", kind: "work" }] }];
}
function definitionTitle(name) { const d = definitionsOf().find(x => x.name === name); return d ? d.title || d.name : name === "amendment" ? "Amendment" : name; }
function stepsOf(x) {
  if (Array.isArray(x)) return x;
  return String(x || "").split("\n").filter(Boolean).map(l => { const [name, at, kind, brief] = l.split("\t"); return { name, at, kind, brief }; });
}
// Where a step is: its position, or the position the task is for.
function stepAt(t, s) { return s.at === "$assignee" ? t.assignee : s.at; }

const me = () => (S.board && S.board.me) || S.seat.me || "";
const myPositions = () => (S.board ? S.board.positions : S.seat.positions);
function holdsPos(id) { return !!id && (myPositions().includes(id) || (id === "position:board" && S.seat.board)); }
function nameOf(who) { return who && who === me() ? "You" : holderName(who); }
const active = t => t.status === "active";
// Waiting on my hats: an active task whose step is at a position I hold.
const onMyHats = t => active(t) && holdsPos(t.position);
function workers(t) { return new Set((t.history || []).filter(h => h.what === "done").map(h => h.by)); }

// Why the person signed in cannot act on a step they hold ("" when they can).
function heldButBarred(t) {
  if (!active(t) || !holdsPos(t.position)) return "";
  if (t.definition === "amendment") {
    // whoever asked never decides it, but a person may decide what their
    // agent asked (the amendment keeps the person in `by`, `agent` set)
    const a = (S.amendments || []).find(x => x.id === t.amendment);
    if (t.opened_by && t.opened_by === me() && !(a && a.agent)) return "You asked for this amendment, so another person on the Board decides it.";
    return "";
  }
  if (t.step_kind === "verdict" && workers(t).has(me())) {
    const others = holdersOf(t.position).filter(h => h !== me());
    return `You did the work on this, so you can't give the verdict. ${others.length ? "Another " + posName(t.position) + " can." : "No one else holds " + posName(t.position) + "."}`;
  }
  return "";
}
function holdersOf(id) { const p = parseList(S.org && S.org.positions).find(x => x.id === id); return p ? (p.holders || []) : []; }

// Who the card waits on: the step's holders, an amendment's deciders.
function waitingOn(t) {
  if (t.definition === "amendment") {
    const a = (S.amendments || []).find(x => x.id === t.amendment);
    if (a && a.deciders) return String(a.deciders).split(" ").filter(Boolean);
  }
  return holdersOf(t.position);
}

function matchesFilter(t) {
  const f = S.bf;
  if (f.def !== "all" && t.definition !== f.def) return false;
  if (f.who === "mine" && !onMyHats(t)) return false;
  if (f.who !== "all" && f.who !== "mine" && t.position !== f.who && t.assignee !== f.who) return false;
  if (f.q) {
    const q = f.q.toLowerCase();
    if (![t.title, t.id, t.repo].some(x => String(x || "").toLowerCase().includes(q))) return false;
  }
  return true;
}

function renderBoard(main) {
  const all = boardTasks();
  const tasks = all.filter(matchesFilter);
  // a Review the Knowledge policy asks for waits for a verdict too, and a
  // settled one is done; the Board's (`Waiting on my hats` when I hold it)
  const allReviews = S.reviews || [];
  const shown = r => S.bf.def === "all" && (S.bf.who === "all" || S.bf.who === "position:board" || (S.bf.who === "mine" && r.state === "pending" && S.seat.board))
    && (!S.bf.q || [reviewTitle(r), r.id].some(x => String(x).toLowerCase().includes(S.bf.q.toLowerCase())));
  const pendingOf = rs => rs.filter(r => r.state === "pending");
  const settledOf = rs => rs.filter(r => r.state === "settled").slice().reverse();
  const reviews = allReviews.filter(shown);
  const stuck = all.filter(t => t.stuck).length;
  const counted = k => all.filter(t => t.column === k).length + (k === "verdict" ? pendingOf(allReviews).length : k === "done" ? settledOf(allReviews).length : 0);
  const counts = el("div", { class: "counts", "aria-label": "Counts" },
    COLUMNS.map(([k, l]) => el("span", { class: "chip" }, `${l}: ${counted(k)}`)),
    el("span", { class: "chip" + (stuck ? " warn" : "") }, `Stuck: ${stuck}`));
  const columns = COLUMNS.map(([key, title]) => {
    let items = tasks.filter(t => t.column === key).map(boardCard);
    if (key === "verdict") items = items.concat(pendingOf(reviews).map(reviewCard));
    if (key === "done") items = items.concat(settledOf(reviews).map(reviewCard));
    const total = items.length;
    if (key === "done" && !S.showDone) items = items.slice(0, 5);
    const unavailable = !S.board && S.errors.tasks;
    return el("section", { class: "column", role: "listitem", "aria-label": title },
      el("header", {}, el("h2", {}, title), el("span", { class: "n" }, unavailable ? "" : String(total)),
        key === "verdict" && pendingOf(reviews).length > 1 && S.calls.has("ReviewVerdict") ? approveAll(pendingOf(reviews)) : ""),
      unavailable ? el("div", { class: "empty", title: errorText(unavailable) }, "tasks are not readable from this head yet (", unavailable.code, ")")
        : items.length ? el("ul", { class: "cards" }, items) : el("div", { class: "empty" }, "nothing here"),
      key === "done" && total > 5 ? el("button", { type: "button", class: "ghost more", onclick: () => { S.showDone = !S.showDone; render(); } }, S.showDone ? "Show the last 5" : `Show all ${total}`) : "");
  });
  const board = el("div", { class: "board", role: "list" }, columns);
  const current = S.route.id;
  const insp = el("aside", { class: "panel insp", "aria-label": "Inspector" });
  const review = (S.reviews || []).find(r => r.id === current);
  const task = all.find(t => t.id === current);
  if (task) insp.append(boardInspector(task));
  else if (review) insp.append(reviewInspector(review));
  else insp.append(el("h2", {}, "Select a card"), el("p", { class: "note" }, "Every task runs a definition, even a one-off: its column is where its current step stands. Click a card's title to see it."));
  main.append(el("div", { class: "board-screen" },
    S.calls.has("TaskOpen") ? newTaskForm() : "",
    el("div", { class: "board-bar" }, boardFilters(), counts),
    el("div", { class: "board-wrap" }, board), insp,
    definitionsList()));
}

function boardFilters() {
  const f = S.bf;
  const who = el("select", { "aria-label": "Whose tasks", onchange: ev => { f.who = ev.target.value; render(); } },
    el("option", { value: "all" }, "Everyone's"), el("option", { value: "mine", selected: f.who === "mine" ? "" : null }, "Waiting on my hats"),
    statedPositions(organization()).map(p => el("option", { value: p.id, selected: f.who === p.id ? "" : null }, p.name)));
  const def = el("select", { "aria-label": "By definition", onchange: ev => { f.def = ev.target.value; render(); } },
    el("option", { value: "all" }, "Every definition"),
    [...definitionsOf(), { name: "amendment", title: "Amendment" }].map(d => el("option", { value: d.name, selected: f.def === d.name ? "" : null }, d.title || d.name)));
  const q = el("input", { type: "search", "aria-label": "Search", placeholder: "search titles, ids, repos", value: f.q });
  // the list follows each key; the field keeps its focus and caret
  q.addEventListener("input", () => {
    f.q = q.value;
    const at = q.selectionStart;
    render();
    const again = document.querySelector('.filters input[type="search"]');
    if (again) { again.focus(); again.setSelectionRange(at, at); }
  });
  return el("div", { class: "filters", role: "search", "aria-label": "Filter the board" }, who, def, q);
}

// One card: its definition, the step it stands at and where, the steps as
// a bar, who has it or whom it waits on, why it is stuck, its steps on a
// click, and what the person signed in may do with it.
function boardCard(t) {
  const steps = stepsOf(t.steps);
  const open = S.openCards.has(t.id);
  const barred = heldButBarred(t);
  const cls = ["card", "task", onMyHats(t) && "mine", t.stuck && "stuck"].filter(Boolean).join(" ");
  return el("li", {}, el("article", { class: cls, "aria-label": t.title, "aria-current": t.id === S.route.id ? "true" : null },
    el("a", { class: "title", href: href("board", t.id) }, t.title),
    el("div", { class: "chips" },
      el("span", { class: "chip def" }, definitionTitle(t.definition)),
      active(t) ? el("span", { class: "chip" }, `${t.step_name} · ${posName(t.position) || "nobody"}`)
        : el("span", { class: "chip " + (t.status === "done" ? "ok" : "bad") }, t.status)),
    steps.length > 1 ? stepBar(t, steps) : "",
    forgeChips(t),
    active(t) ? el("div", { class: "meta" }, t.state === "taken" && t.by
      ? ["Taken by ", el("span", { class: "holder" }, avatar(t.by), nameOf(t.by))]
      : ["Waiting on ", waitingOn(t).length ? waitingOn(t).map(h => el("span", { class: "holder" }, avatar(h), nameOf(h))) : "nobody"]) : "",
    t.stuck ? el("div", { class: "warnline" }, sentence(t.stuck)) : "",
    barred ? el("div", { class: "warnline" }, barred) : "",
    el("button", { type: "button", class: "ghost steps-toggle", "aria-expanded": String(open), onclick: () => { open ? S.openCards.delete(t.id) : S.openCards.add(t.id); render(); } },
      open ? "Hide steps" : `Steps (${Math.min(t.step + (active(t) ? 1 : 0), steps.length) || steps.length}/${steps.length})`),
    open ? timeline(t, steps) : "",
    cardActions(t)));
}
function sentence(s) { s = String(s).trim(); return s.charAt(0).toUpperCase() + s.slice(1) + (/[.!?]$/.test(s) ? "" : "."); }

function stepBar(t, steps) {
  const state = i => !active(t) || i < t.step ? "done" : i === t.step ? "cur" : "";
  return el("div", { class: "stepbar", role: "img", "aria-label": active(t) ? `Step ${t.step + 1} of ${steps.length}` : `All ${steps.length} steps ${t.status}` },
    steps.map((s, i) => el("span", { class: state(i), title: s.name })));
}

// The steps, each with where it is and, once done, who did it as which
// position.
function timeline(t, steps) {
  const hist = t.history || [];
  return el("ol", { class: "timeline", "aria-label": "Steps of " + t.title }, steps.map((s, i) => {
    const h = hist.filter(x => x.step === i).pop();
    const cls = !active(t) || i < t.step ? "done" : i === t.step ? "cur" : "";
    const at = posName(stepAt(t, s)) || "the task's position";
    return el("li", { class: cls }, el("span", { class: "m", "aria-hidden": "true" }),
      el("span", {}, el("b", {}, s.name), " @ ", at, s.kind === "verdict" ? el("span", { class: "note" }, " · verdict") : "",
        h ? [" · ", nameOf(h.by), " ", h.what === "done" ? "did it" : h.what, h.as && h.as !== stepAt(t, s) ? " as " + posName(h.as) : h.as ? " as " + posName(h.as) : "", h.text && h.text !== "done" ? el("span", { class: "note" }, " · " + h.text) : ""]
          : i === t.step && active(t) && t.state === "taken" && t.by ? [" · ", nameOf(t.by), " on it"] : ""));
  }));
}

// What a task's steps made in the forge (GH #2274 §5): a PR, an issue, a
// tag or a doc, each linking to the forge, made as its position's forge
// user by whoever wore the hat.
const FORGE_KINDS = { pr: "PR", issue: "issue", tag: "tag", doc: "doc" };
function forgeChip(l) {
  const kind = FORGE_KINDS[l.kind] || l.kind;
  const title = `${kind} ${l.ref}${l.step_name ? " · " + l.step_name : ""}${l.user ? " · by " + l.user : ""}${l.by ? " (worn by " + holderName(l.by) + ")" : ""}`;
  const inner = [el("span", { class: "dot " + (l.state || "") , "aria-hidden": "true" }), kind + " " + l.ref];
  return l.url && /^https?:\/\//.test(l.url)
    ? el("a", { class: "art", href: l.url, target: "_blank", rel: "noopener", title }, inner)
    : el("span", { class: "art", title }, inner);
}
function forgeChips(t) {
  const links = parseList(t.links);
  return links.length ? el("div", { class: "forge", "aria-label": "In the forge" }, links.map(forgeChip)) : "";
}

// The buttons for the step, as the person signed in may act on it.
function cardActions(t) {
  if (!active(t) || !holdsPos(t.position) || heldButBarred(t)) return "";
  const out = [];
  const go = (member, payload, said) => () => act(document.querySelector(".insp") || document.body, member, payload, said);
  const n = stepsOf(t.steps).length;
  if (t.step_kind === "work") {
    if (t.state === "open" && S.calls.has("TaskTake")) out.push(el("button", { type: "button", class: "primary", onclick: go("TaskTake", { task_id: t.id }, `${t.title}: taken`) }, "Take"));
    if (t.state === "taken" && t.by === me()) {
      if (S.calls.has("TaskDone")) out.push(el("button", { type: "button", class: "primary", onclick: go("TaskDone", { task_id: t.id, text: "done" }, `${t.title}: ${t.step_name} done`) }, t.step + 1 < n ? "Done: next step" : "Done"));
      if (S.calls.has("TaskHandBack") && !t.legacy) out.push(el("button", { type: "button", onclick: go("TaskHandBack", { task_id: t.id }, `${t.title}: handed back`) }, "Hand back"));
    }
  } else if (t.step_kind === "verdict" && S.calls.has("TaskVerdict")) {
    const verdict = (v, label, cls) => el("button", { type: "button", class: cls || "", onclick: go("TaskVerdict", { request_id: requestId(), task_id: t.id, verdict: v, text: "" }, `${t.title}: ${label.toLowerCase()}`) }, label);
    out.push(verdict("approve", "Approve", "primary"));
    if (t.definition !== "amendment") out.push(verdict("changes", "Request changes"));
    out.push(verdict("reject", "Reject", "danger"));
  }
  return out.length ? el("div", { class: "actions" }, out) : "";
}

// The selected task: what it runs, where it stands, its steps, and the
// changes its holder may make (an update, another position).
function boardInspector(t) {
  const steps = stepsOf(t.steps);
  const wrap = el("div", {}, el("h2", {}, t.title));
  wrap.append(el("dl", {},
    el("dt", {}, "runs"), el("dd", {}, el("span", { class: "chip def" }, definitionTitle(t.definition))),
    el("dt", {}, "column"), el("dd", {}, (COLUMNS.find(c => c[0] === t.column) || [, t.column])[1], active(t) ? "" : " · " + t.status),
    active(t) ? el("dt", {}, "step") : "", active(t) ? el("dd", {}, `${t.step + 1} of ${steps.length}: ${t.step_name} @ ${posName(t.position)}`) : "",
    t.assignee ? el("dt", {}, "for") : "", t.assignee ? el("dd", {}, posName(t.assignee)) : "",
    t.opened_by ? el("dt", {}, "opened by") : "", t.opened_by ? el("dd", {}, nameOf(t.opened_by)) : "",
    t.repo ? el("dt", {}, "repo") : "", t.repo ? el("dd", { class: "mono" }, t.repo) : "",
    t.notes ? el("dt", {}, "updates") : "", t.notes ? el("dd", {}, String(t.notes)) : "",
    el("dt", {}, "task"), el("dd", { class: "mono" }, t.id)));
  if (t.stuck) wrap.append(el("div", { class: "warnline" }, sentence(t.stuck)));
  wrap.append(el("h3", {}, "steps"), timeline(t, steps));
  const links = parseList(t.links);
  if (links.length) wrap.append(el("h3", {}, "in the forge"), el("ul", { class: "forge-list" }, links.map(l => el("li", {},
    forgeChip(l), " ", el("span", { class: "note" }, `${l.step_name || "step " + (l.step + 1)} · made as ${l.user || posName(l.as)}, worn by ${nameOf(l.by)}`)))));
  const acts = cardActions(t);
  if (acts) wrap.append(acts);
  const mineToWork = active(t) && (holdsPos(t.position) || holdsPos(t.assignee));
  if (mineToWork && S.calls.has("TaskNote")) {
    const text = el("textarea", { name: "update", placeholder: "what happened, a link, what is next", "aria-label": "Update" });
    wrap.append(el("form", { class: "act", "aria-label": "Post an update", onsubmit: ev => {
      ev.preventDefault();
      if (text.value.trim()) act(wrap, "TaskNote", { task_id: t.id, text: text.value.trim() }, "update posted");
    } }, el("h3", {}, "Post an update"), text, el("div", { class: "actions" }, el("button", { type: "submit" }, "Post update"))));
  }
  if (mineToWork && t.definition !== "amendment" && S.calls.has("TaskHand") && (!t.legacy || (t.solo && t.solo.reassignment_supported))) {
    const to = el("select", { name: "to", "aria-label": "Hand to" }, ...positionOptions("", t.assignee));
    wrap.append(el("form", { class: "act", "aria-label": "Hand to another position", onsubmit: ev => {
      ev.preventDefault();
      if (to.value) act(wrap, "TaskHand", { task_id: t.id, position: to.value }, "handed to " + posName(to.value));
    } }, el("h3", {}, "Hand to another position"), to, el("div", { class: "actions" }, el("button", { type: "submit" }, "Hand it over"))));
  }
  return wrap;
}

// The definitions the board's tasks run, each as its steps in order.
function definitionsList() {
  const defs = definitionsOf();
  return el("section", { class: "panel defs", "aria-label": "Definitions" },
    el("header", {}, el("h2", {}, "Definitions"), el("span", { class: "note" }, "what a task runs, step by step")),
    el("ul", { class: "defs-list" }, defs.map(d => el("li", {}, el("span", { class: "chip def" }, d.title || d.name), " ",
      stepsOf(d.steps).map((s, i) => [i ? " → " : "", el("span", {}, s.name, el("span", { class: "note" }, " @ " + (s.at === "$assignee" ? "the task's position" : posName(s.at)) + (s.kind === "verdict" ? ", verdict" : "")))])))));
}

function reviewTitle(r) {
  if (r.question) return r.question;
  const p = (S.practices || []).find(x => x.review_id === r.id || x.digest === r.knowledge_digest);
  if (p) return `ratify ${p.kind} ${p.name}`;
  const n = (S.knowledge || []).find(x => x.id === r.knowledge_digest);
  if (n) return `ratify ${n.kind} ${n.name || ""}`.trim();
  return r.id;
}

function reviewCard(r) {
  return el("li", {}, el("article", { class: "card review", "aria-label": reviewTitle(r), "aria-current": r.id === S.route.id ? "true" : null },
    el("a", { class: "title", href: href("board", r.id) }, reviewTitle(r)),
    el("div", { class: "chips" }, el("span", { class: "chip def" }, "Review"), r.state === "pending" ? "" : el("span", { class: "chip " + (/reject|declin|refus/.test(r.settled || r.outcome || "") ? "bad" : "ok") }, r.settled || r.outcome || "settled")),
    el("div", { class: "meta" }, r.state === "pending" ? (r.required_authority === "board" ? "waiting for the Board" : `waiting for ${r.required_authority}`) : (r.settled || r.outcome), " · ", el("span", { class: "mono" }, r.id)),
  ));
}

// ---- tasks: tickets for the chart's positions ---------------------------

const posName = id => String(id || "").replace(/^position:/, "");
const isPosition = id => String(id || "").startsWith("position:");
function isOpen(t) { return !["done", "delivered", "decided", "refused", "retired", "failed", "cancelled", "declined", "timeout", "escalated"].includes(t.state); }
// The positions a Task can go to: every stated one, with who holds it.
function positionOptions(selected, except) {
  return statedPositions(organization()).filter(p => p.id !== except).map(p => el("option", { value: p.id, selected: p.id === selected ? "" : null },
    p.name + (p.holders.length ? " (" + p.holders.map(holderName).join(", ") + ")" : " (vacant)")));
}

// A fresh organization opens its whole starting chart as pending Reviews:
// the Board's seat, each position, each mandate, the seeded practices. One
// action approves them all, each its own verdict in the person's name,
// after they have seen the count and said so.
function approveAll(pending) {
  const wrap = el("span", { class: "approve-all" });
  const ask = el("button", { type: "button", onclick: () => {
    wrap.replaceChildren(
      el("span", { class: "note" }, `approve all ${pending.length}? `),
      el("button", { type: "button", class: "primary", onclick: () => run() }, "Yes, approve all"),
      el("button", { type: "button", onclick: () => wrap.replaceChildren(ask) }, "No"),
    );
  } }, `Approve all ${pending.length}`);
  wrap.append(ask);
  async function run() {
    let done = 0, refused = [];
    const status = el("span", { class: "note", role: "status" }, "approving…");
    wrap.replaceChildren(status);
    for (const r of pending) {
      try {
        const reply = await command(S.app, "ReviewVerdict", { request_id: requestId(), review_id: r.id, subject_digest: r.subject_digest, verdict: "approve", comment: "" });
        if (reply.ok) done += 1; else refused.push(r.id + ": " + (reply.why || reply.code || "refused"));
      } catch (e) { refused.push(r.id + ": " + errorText(e)); }
      status.textContent = `approving… ${done + refused.length}/${pending.length}`;
    }
    S.receipt = { tab: "board", id: S.route.id, card: el("div", { class: "receipt" + (refused.length ? " refused" : "") },
      `${done} approved${refused.length ? `, ${refused.length} refused` : ""}; the organization settles each in turn`,
      ...refused.map(x => el("div", { class: "note mono" }, x))) };
    try { await loadAll(); } catch (e) { /* the next render says what could not be read */ }
    render();
    follow();
  }
  return wrap;
}

function reviewInspector(r) {
  const wrap = el("div", {}, el("h2", {}, reviewTitle(r)));
  wrap.append(el("dl", {},
    el("dt", {}, "review"), el("dd", { class: "mono" }, r.id),
    el("dt", {}, "state"), el("dd", {}, el("span", { class: "badge " + r.state }, r.state), r.settled ? " " + r.settled : ""),
    el("dt", {}, "requires"), el("dd", {}, r.required_authority || "", r.approvers ? " · signers " + r.approvers : ""),
    el("dt", {}, "subject"), el("dd", { class: "mono" }, r.subject_digest),
  ));
  const practice = (S.practices || []).find(p => p.digest === r.knowledge_digest || p.review_id === r.id);
  if (practice) wrap.append(el("h3", {}, practice.kind), el("p", { class: "mono note" }, practice.name), practice.text_available ? el("p", { class: "text" }, practice.text) : el("p", { class: "note" }, "text " + practice.text_status));
  if (r.state === "pending" && S.calls.has("ReviewVerdict")) wrap.append(verdictForm(r));
  return wrap;
}

function verdictForm(r) {
  const choice = el("select", { name: "verdict" }, [["approve", "Approve"], ["reject", "Reject"], ["revise", "Ask for changes"]].map(([v, l]) => el("option", { value: v }, l)));
  const comment = el("input", { name: "comment", placeholder: "why, in a line" });
  const out = el("div", {});
  return el("form", { class: "act", onsubmit: async ev => {
    ev.preventDefault();
    out.replaceChildren(el("div", { class: "receipt" }, "submitting…"));
    try {
      const reply = await command(S.app, "ReviewVerdict", { request_id: requestId(), review_id: r.id, subject_digest: r.subject_digest, verdict: choice.value, comment: comment.value.trim() });
      const refusal = await settled(reply, `${choice.value} recorded on ${r.id}`);
      if (refusal) out.replaceChildren(refusal);
      else follow();
    } catch (e) { out.replaceChildren(el("div", { class: "receipt refused" }, errorText(e))); }
  } },
    el("h3", {}, "Your decision"),
    el("label", {}, "verdict", choice),
    el("label", {}, "comment", comment),
    el("div", { class: "actions" }, el("button", { class: "primary", type: "submit" }, "Submit decision")),
    out,
  );
}

// The people a task can go to: everyone holding a position, and whoever
// is signed in, once each.
function knownPeople() {
  const people = new Set();
  for (const p of parseList(S.org && S.org.positions)) for (const h of p.holders || []) people.add(String(h).replace(/^person:/, ""));
  if (S.principal && S.principal.name) people.add(S.principal.name);
  return [...people].filter(Boolean).sort();
}
function peopleList(id) { return el("datalist", { id }, knownPeople().map(p => el("option", { value: p }))); }

// A new task, from the board: what needs doing, the definition it runs
// (a one-off by default), the position it is for (mine by default) and,
// optionally, the repository its steps work in.
function newTaskForm() {
  const outcome = el("input", { name: "outcome", placeholder: "what needs doing, in a line", required: true, "aria-label": "What needs doing" });
  const definition = el("select", { name: "definition", "aria-label": "Definition" },
    definitionsOf().filter(d => d.name !== "amendment").map(d => el("option", { value: d.name }, d.title || d.name)));
  const position = el("select", { name: "position", required: true, "aria-label": "For position" }, ...positionOptions(myPositions().find(p => p !== "position:board") || myPositions()[0] || ""));
  const repo = el("input", { name: "repo", placeholder: "repo (optional)", "aria-label": "Repository" });
  const out = el("div", {});
  return el("form", { class: "new-task panel", "aria-label": "New task", onsubmit: async ev => {
    ev.preventDefault();
    out.replaceChildren(el("div", { class: "receipt" }, "adding…"));
    try {
      const payload = { request_id: requestId(), outcome: outcome.value.trim(), position: position.value };
      // a head without definitions takes the solo rows' call as it was
      if (S.board) { payload.definition = definition.value; payload.repo = repo.value.trim(); }
      const reply = await command(S.app, "TaskOpen", payload);
      if (!reply || reply.ok === false) { out.replaceChildren(receiptCard(reply, "")); return; }
      S.receipt = { tab: "board", id: reply.task_id, card: el("div", { class: "receipt" }, "opened for ", posName(position.value), ": ", outcome.value.trim()) };
      await loadAll();
      const made = boardTasks().find(t => t.id === reply.task_id);
      if (made && !matchesFilter(made)) S.bf = { who: "all", def: "all", q: "" };
      location.hash = href("board", reply.task_id);
      render();
    } catch (e) { out.replaceChildren(el("div", { class: "receipt refused" }, errorText(e))); }
  } },
    outcome, S.board ? definition : "", position, S.board ? repo : "",
    el("button", { class: "primary", type: "submit" }, "Open task"),
    out,
  );
}

async function act(wrap, member, payload, said) {
  const out = el("div", { class: "receipt" }, "…");
  wrap.append(out);
  try {
    const reply = await command(S.app, member, payload);
    out.replaceChildren(reply.ok ? said + (reply.state ? " · " + reply.state : "") : "refused: " + (reply.code || (reply.refusal && reply.refusal.kind) || "") + " " + (reply.why || (reply.refusal && reply.refusal.reason) || ""));
    if (!reply.ok) out.classList.add("refused");
    else { S.receipt = { tab: S.route.tab, id: S.route.id, card: out }; await loadAll(); render(); }
  } catch (e) { out.classList.add("refused"); out.replaceChildren(errorText(e)); }
}

// ---- hats: a position worn by whoever holds it (GH #2274) --------------
//
// When a person or an agent pulls a step, its context is rendered from
// layers, in order: the org's default, the position's, the holder's own
// hat, the task, the definition step's brief. Prompts add up in that
// order; the last layer naming a model role wins, and the habitat maps the
// role to a model. The head reads them (`HatContext`). The position's
// prompt and model role are the chart's, so changing them is an amendment
// step; the holder's own layer is theirs, saved directly (`HatSave`).

const LAYER_NAMES = { org: "Org default", position: "Position", hat: "Hat", thoughts: "Thoughts", task: "Task", step: "Step" };

function hatsPick(org) {
  const positions = statedPositions(org);
  const q = S.route.q || new URLSearchParams();
  const fallback = positions.find(p => p.holders.length && p.id !== "position:board") || positions[0];
  const pos = org.byId.get(S.route.id) && org.byId.get(S.route.id).kind === "position" ? org.byId.get(S.route.id) : fallback;
  if (!pos) return null;
  const steps = boardTasks().filter(t => active(t) && t.position === pos.id);
  const task = steps.find(t => t.id === q.get("task")) || null;
  const wearer = pos.holders.includes(q.get("holder")) ? q.get("holder") : pos.holders.includes(me()) ? me() : pos.holders[0] || "";
  return { positions, pos, steps, task, wearer };
}
function hatsHref(pos, task, holder) {
  const q = new URLSearchParams();
  if (task) q.set("task", task);
  if (holder) q.set("holder", holder);
  const s = q.toString();
  return href("hats", pos) + (s ? "?" + s : "");
}

function renderHats(main) {
  const org = organization();
  const pick = hatsPick(org);
  if (!pick) { main.append(stateCard("", "the record states no positions yet")); return; }
  const { positions, pos, steps, task, wearer } = pick;
  const go = (p, t, h) => { location.hash = hatsHref(p, t, h); };
  const read = hatRead(pos.id, task, wearer);
  const choose = el("div", { class: "hat-pick", role: "group", "aria-label": "Whose hat" },
    el("label", {}, "position", el("select", { "aria-label": "Position", onchange: ev => go(ev.target.value, "", "") },
      positions.map(p => el("option", { value: p.id, selected: p.id === pos.id ? "" : null }, p.name)))),
    el("label", {}, "pulling", el("select", { "aria-label": "Pulling", onchange: ev => go(pos.id, ev.target.value, wearer) },
      el("option", { value: "" }, steps.length ? "no step: the hat alone" : "no open step here"),
      steps.map(t => el("option", { value: t.id, selected: task && t.id === task.id ? "" : null }, `${t.title} · ${t.step_name}`)))),
    el("label", {}, "worn by", el("select", { "aria-label": "Worn by", disabled: pos.holders.length ? null : "", onchange: ev => go(pos.id, task ? task.id : "", ev.target.value) },
      pos.holders.length ? pos.holders.map(h => el("option", { value: h, selected: h === wearer ? "" : null }, nameOrYou(h) + (holderKind(h) === "person" ? "" : " (" + holderKind(h) + ")"))) : el("option", { value: "" }, "nobody: vacant"))));
  const layers = el("section", { class: "panel hat-layers", id: "hat-layers", "aria-label": "Layers" },
    el("header", {}, el("h2", {}, pos.name), el("span", { class: "note" }, wearer ? "worn by " + nameOrYou(wearer) : "vacant",
      pos.forgeUser ? [" · in the forge as ", el("span", { class: "mono" }, pos.forgeUser)] : "")),
    choose, hatLayers(read));
  const edit = el("section", { class: "panel", "aria-label": "Change the hat" }, el("header", {}, el("h2", {}, "Change the hat")), hatEdits(pos, wearer, read));
  const side = el("div", { class: "org-side" }, edit, thoughtsPanel(pos, org), S.calls.has("Amend") ? draftPanel() : "");
  main.append(el("div", { class: "hats-screen" },
    el("p", { class: "note intro" }, "A hat is a position worn by whoever holds it. When someone, a person or an agent, pulls a step, its context is rendered from layers: later layers add to the prompt, and the last one that names a model role wins. The habitat maps the role to a model."),
    el("div", { class: "org-below" }, layers, side),
    wearsWhat(org, positions)));
}

// One read of the layers for this hat and step (`HatContext`), shared by
// what the screen draws from it: kept for the choice it was asked for, and
// never applied to another. `promise` answers the context, or null when a
// newer choice was made before it arrived.
function hatRead(position, task, holder) {
  const key = [position, task ? task.id : "", holder].join("|");
  if (!S.calls.has("HatContext")) return { key, missing: true, promise: Promise.resolve(null) };
  if (S.hat && S.hat.key === key) return { key, ctx: S.hat.ctx, promise: Promise.resolve(S.hat.ctx) };
  if (!S.hatPending || S.hatPending.key !== key) {
    const ask = task ? { position: "", task_id: task.id, holder } : { position, task_id: "", holder };
    const pending = { key };
    pending.promise = command(S.app, "HatContext", ask).then(ctx => ctx, e => ({ ok: false, why: errorText(e) })).then(ctx => {
      if (S.hatPending !== pending) return null;
      S.hatPending = null;
      S.hat = { key, ctx };
      return ctx;
    });
    S.hatPending = pending;
  }
  return { key, promise: S.hatPending.promise };
}

// The layers as the head renders them for this hat and step, drawn in place
// when its read arrives.
function hatLayers(read) {
  const box = el("div", { class: "hat-read" });
  if (read.missing) { box.append(stateCard("", "this head does not read hats yet")); return box; }
  if (read.ctx) { box.append(drawLayers(read.ctx)); return box; }
  box.append(el("div", { class: "receipt" }, "reading the layers…"));
  read.promise.then(ctx => { if (ctx && box.isConnected) box.replaceChildren(drawLayers(ctx)); });
  return box;
}

function readModel(m) {
  if (m && typeof m === "object") return m;
  try { return JSON.parse(m || "{}"); } catch (e) { return {}; }
}

function drawLayers(ctx) {
  if (!ctx || ctx.ok === false) return el("div", { class: "receipt refused" }, (ctx && (ctx.why || ctx.code)) || "the head could not read the layers");
  const layers = parseList(ctx.layers);
  const label = l => (LAYER_NAMES[l.layer] || l.layer) + (l.layer === "hat" && ctx.holder ? " (" + nameOrYou(ctx.holder) + ")" : "");
  const row = (l, value, mono) => el("div", { class: "layer" + (value ? "" : " off") },
    el("span", { class: "l" }, label(l), l.source ? el("span", { class: "note mono" }, " " + l.source) : ""),
    el("span", { class: "v" + (mono ? " mono" : "") }, value || "—"));
  const model = readModel(ctx.model);
  return el("div", {},
    el("h3", {}, "Prompt layers"),
    el("div", { class: "layers", role: "list", "aria-label": "Prompt layers" }, layers.map(l => el("div", { role: "listitem" }, row(l, l.prompt, false)))),
    el("h3", {}, "Model role"),
    // a task or a step names no model role: the org, the position and the hat may
    el("div", { class: "layers", role: "list", "aria-label": "Model role layers" }, layers.filter(l => l.model || ["org", "position", "hat"].includes(l.layer)).map(l => el("div", { role: "listitem" }, row(l, l.model, true)))),
    el("div", { class: "resolved", role: "status", "aria-label": "Resolves to" },
      "Resolves to ", el("span", { class: "chip role" }, ctx.role || model.category || "no role"),
      ctx.role ? "" : el("span", { class: "note" }, " (no layer names one: the habitat's rule picks it)"),
      " → ", model.model ? el("b", { class: "mono" }, model.model) : el("span", { class: "note" }, model.why || "no model"),
      el("span", { class: "note" }, model.rule === "layer" ? " (the habitat's mapping of the role)" : model.rule ? " (the habitat's rule " + model.rule + ")" : "")),
    ctx.prompt ? [el("h3", {}, "The prompt, added up"), el("pre", { class: "hat-prompt" }, ctx.prompt)] : "");
}

// The position's own layer as amendment steps; the wearer's own layer,
// saved directly when the wearer is the person signed in.
function hatEdits(pos, wearer, read) {
  const wrap = el("div", {});
  if (S.calls.has("Amend")) {
    const prompt = el("textarea", { name: "prompt", "aria-label": "Position prompt", placeholder: "empty: the org's default" });
    prompt.value = pos.prompt || "";
    const role = el("input", { name: "model", list: "hat-roles", "aria-label": "Position model role", value: pos.model || "", placeholder: "empty: the org's default" });
    wrap.append(el("form", { class: "act", "aria-label": "Position layer", onsubmit: ev => {
      ev.preventDefault();
      const p = prompt.value.replace(/\s+/g, " ").trim(), m = role.value.trim();
      const steps = [];
      if (p !== (pos.prompt || "")) steps.push(draftStep(`set ${pos.id} prompt${p ? " " + p : ""}`, `${pos.name}'s prompt: ${p || "the org's default"}`));
      if (m !== (pos.model || "")) steps.push(draftStep(`set ${pos.id} model${m ? " " + m : ""}`, `${pos.name}'s model role: ${m || "the org's default"}`));
      if (!steps.length) return;
      S.draft.push(...steps.slice(0, -1));
      addStep(steps[steps.length - 1]);
    } },
      el("h3", {}, "The position's layer"),
      el("label", {}, "prompt", prompt),
      el("label", {}, "model role", role), el("datalist", { id: "hat-roles" }, MODEL_ROLES.map(r => el("option", { value: r }))),
      el("p", { class: "note" }, "Part of the chart, so a change is an amendment step: it joins the draft below."),
      el("div", { class: "actions" }, el("button", { type: "submit" }, "Add to amendment"))));
  }
  const mine = !!wearer && wearer === me() && holdsPos(pos.id);
  if (mine && S.calls.has("HatSave")) {
    // HatSave replaces the whole layer, so the form shows the saved one
    // first: it opens once this hat's own read arrives, and not before
    const prompt = el("textarea", { name: "hat-prompt", "aria-label": "Your hat's prompt", placeholder: "what you add when you wear it", disabled: "" });
    const role = el("input", { name: "hat-model", list: "hat-roles", "aria-label": "Your hat's model role", placeholder: "empty: the position's", disabled: "" });
    const save = el("button", { class: "primary", type: "submit", disabled: "" }, "Save my hat");
    const out = el("div", {}, el("div", { class: "receipt" }, "reading your hat…"));
    read.promise.then(ctx => {
      if (!ctx || !prompt.isConnected) return;
      if (ctx.ok === false) { out.replaceChildren(el("div", { class: "receipt refused" }, ctx.why || ctx.code || "the head could not read your hat")); return; }
      const own = parseList(ctx.layers).find(l => l.layer === "hat") || {};
      prompt.value = own.prompt || "";
      role.value = own.model || "";
      for (const x of [prompt, role, save]) x.disabled = false;
      out.replaceChildren();
    });
    wrap.append(el("form", { class: "act", "aria-label": "Your layer", onsubmit: async ev => {
      ev.preventDefault();
      out.replaceChildren(el("div", { class: "receipt" }, "saving…"));
      try {
        const reply = await command(S.app, "HatSave", { request_id: requestId(), record_head: S.record.record_head, position: pos.id, prompt: prompt.value.trim(), model: role.value.trim() });
        const s = reply && reply.receipt && (reply.receipt.structure || reply.receipt);
        if (!reply || reply.ok === false || (s && s.state === "refused")) { out.replaceChildren(receiptCard(reply, "")); return; }
        S.hat = null; S.hatPending = null;
        await settled(reply, "Your hat for " + pos.name + " is saved.");
      } catch (e) { out.replaceChildren(el("div", { class: "receipt refused" }, errorText(e))); }
    } },
      el("h3", {}, "Your layer"),
      el("label", {}, "prompt", prompt),
      el("label", {}, "model role", role),
      el("p", { class: "note" }, "Yours alone, worn over the position's: saved directly, no amendment."),
      el("div", { class: "actions" }, save), out));
  } else {
    wrap.append(el("p", { class: "note" }, !wearer ? "No one holds " + pos.name + ", so no one wears this hat." : "The hat layer is " + nameOrYou(wearer) + "'s own: only they save it."));
  }
  return wrap;
}

// ---- thoughts (dna/core/thoughts.hl) -----------------------------------
//
// A position's goals (set by the one above it), the concerns the positions
// under it filed, and its own initiatives: at most three, three and five,
// the lowest-ranked displaced past a cap and still listed, greyed. Written
// directly as a position you hold, no amendment; the held ones are the
// hat's `thoughts` layer.
const THOUGHT_CLASSES = [
  ["goals", "Goals set for it", "from the position above"],
  ["concerns", "Concerns filed with it", "from the positions under it"],
  ["initiatives", "Its initiatives", "its own"],
];

function thoughtsPanel(pos, org) {
  const box = el("section", { class: "panel thoughts", "aria-label": "Thoughts" }, el("header", {}, el("h2", {}, "Thoughts")));
  if (!S.calls.has("Thoughts")) { box.append(el("p", { class: "note" }, "This head serves no thoughts.")); return box; }
  const named = id => (org.byId.get(id) && org.byId.get(id).name) || id;
  const out = el("div", {});
  const write = async (call, payload, done) => {
    out.replaceChildren(el("div", { class: "receipt" }, "writing…"));
    try {
      const reply = await command(S.app, call, Object.assign({ request_id: requestId(), record_head: S.record.record_head }, payload));
      const s = reply && reply.receipt && (reply.receipt.structure || reply.receipt);
      if (!reply || reply.ok === false || (s && s.state === "refused")) { out.replaceChildren(receiptCard(reply, "")); return; }
      S.hat = null; S.hatPending = null;
      await settled(reply, done);
    } catch (e) { out.replaceChildren(el("div", { class: "receipt refused" }, errorText(e))); }
  };
  const lists = el("div", {}, el("div", { class: "receipt" }, "reading the thoughts…"));
  box.append(lists);
  command(S.app, "Thoughts", { position: pos.id }).then(t => {
    if (!lists.isConnected) return;
    if (!t || t.ok === false) { lists.replaceChildren(el("div", { class: "receipt refused" }, (t && (t.why || t.code)) || "the head could not read the thoughts")); return; }
    lists.replaceChildren(...THOUGHT_CLASSES.map(([key, title, note]) => {
      const items = parseList(t[key]);
      return el("div", { class: "thought-class" },
        el("h3", {}, title, el("span", { class: "note" }, " · " + note)),
        items.length
          ? el("ul", { class: "thoughts-list", "aria-label": title }, items.map(x => el("li", { class: x.held ? "" : "displaced", title: x.held ? null : "displaced: past the cap, kept so you can see it went" },
              el("span", { class: "text" }, x.text),
              key === "initiatives" ? "" : el("span", { class: "note" }, " · " + named(x.author)),
              S.calls.has("ThoughtDrop") && (holdsPos(x.author) || holdsPos(x.target))
                ? el("button", { class: "link", type: "button", "aria-label": "Drop: " + x.text, onclick: () => write("ThoughtDrop", { id: x.id }, "Dropped.") }, "drop")
                : "")))
          : el("p", { class: "note" }, "none"));
    }));
  }, e => { if (lists.isConnected) lists.replaceChildren(el("div", { class: "receipt refused" }, errorText(e))); });
  if (!holdsPos(pos.id)) {
    // a thought you wrote here (a goal you set on it) may still be yours to
    // drop: its receipt shows here too (#2481 review)
    box.append(el("p", { class: "note" }, "Written as a position its holder holds: you hold no " + pos.name + "."), out);
    return box;
  }
  const children = statedPositions(org).filter(p => p.under === pos.id);
  if (children.length && S.calls.has("GoalSet")) {
    const to = el("select", { "aria-label": "Goal for" }, children.map(p => el("option", { value: p.id }, p.name)));
    const text = el("input", { "aria-label": "Goal", placeholder: "what it should achieve" });
    box.append(el("form", { class: "act", "aria-label": "Set a goal", onsubmit: ev => {
      ev.preventDefault();
      if (text.value.trim()) write("GoalSet", { from: pos.id, to: to.value, text: text.value.trim(), rank: "" }, "The goal is set.");
    } }, el("h3", {}, "Set a goal"), el("label", {}, "for", to), el("label", {}, "goal", text),
      el("div", { class: "actions" }, el("button", { type: "submit" }, "Set the goal"))));
  }
  // a concern goes to the position above; a chart part above is no
  // position, so there is none to file with (#2481 review)
  const parent = org.byId.get(pos.under);
  if (parent && parent.kind === "position" && S.calls.has("ConcernFile")) {
    const text = el("input", { "aria-label": "Concern", placeholder: "what " + parent.name + " should know" });
    box.append(el("form", { class: "act", "aria-label": "File a concern", onsubmit: ev => {
      ev.preventDefault();
      if (text.value.trim()) write("ConcernFile", { from: pos.id, text: text.value.trim(), rank: "" }, "The concern is filed with " + parent.name + ".");
    } }, el("h3", {}, "File a concern with " + parent.name), el("label", {}, "concern", text),
      el("div", { class: "actions" }, el("button", { type: "submit" }, "File the concern"))));
  }
  if (S.calls.has("InitiativeAdd")) {
    const text = el("input", { "aria-label": "Initiative", placeholder: "how " + pos.name + " means to meet its goals" });
    box.append(el("form", { class: "act", "aria-label": "Add an initiative", onsubmit: ev => {
      ev.preventDefault();
      if (text.value.trim()) write("InitiativeAdd", { at: pos.id, text: text.value.trim(), rank: "" }, "The initiative is added.");
    } }, el("h3", {}, "Add an initiative"), el("label", {}, "initiative", text),
      el("div", { class: "actions" }, el("button", { type: "submit" }, "Add the initiative"))));
  }
  box.append(out);
  return box;
}

// Every position, who wears it, and the role it names.
function wearsWhat(org, positions) {
  return el("section", { class: "panel", "aria-label": "Who wears what" },
    el("header", {}, el("h2", {}, "Who wears what")),
    el("table", { class: "wears" },
      el("thead", {}, el("tr", {}, el("th", {}, "position"), el("th", {}, "worn by"), el("th", {}, "model role"), el("th", {}, "open steps"))),
      el("tbody", {}, positions.map(p => el("tr", {},
        el("td", {}, el("a", { href: hatsHref(p.id, "", "") }, p.name)),
        el("td", {}, p.holders.length ? p.holders.map(h => el("a", { class: "holder", href: hatsHref(p.id, "", h) }, avatar(h), nameOrYou(h))) : el("span", { class: "chip warn" }, "nobody")),
        el("td", { class: p.model ? "mono" : "note" }, p.model || "org default"),
        el("td", { class: "mono" }, String(openAt(p.id))))))));
}

// ---- the record: the rows written, newest first (GH #2274) --------------
//
// Every change is rows in the record or its Ledger, read as one
// (`RecordRows`): a direct amendment shows as two, its proposal and its
// application. Rows written since this screen was last drawn are marked.

function renderRecord(main) {
  const panel = el("section", { class: "panel record", "aria-label": "Record" },
    el("header", {}, el("h2", {}, "Record"), el("span", { class: "note" }, "the rows written, newest first")));
  main.append(panel);
  if (!S.calls.has("RecordRows")) { panel.append(stateCard("", "this head does not list its rows yet")); return; }
  const body = el("div", { class: "rows-host" }, el("div", { class: "receipt" }, "reading the record…"));
  panel.append(body);
  readRows(-1).then(r => {
    if (!r.ok) { body.replaceChildren(el("div", { class: "receipt refused" }, r.why || r.code || "the record could not be read")); return; }
    const seen = S.recordSeen;
    S.recordSeen = r.rows.length ? Math.max(...r.rows.map(x => x.seq)) : seen;
    const list = el("ol", { class: "rows", "aria-label": "Rows" });
    const add = rows => list.append(...rows.map(x => rowItem(x, seen !== null && x.seq > seen)));
    add(r.rows);
    const more = el("button", { type: "button", class: "ghost more" }, "Older rows");
    let last = r.rows.length ? r.rows[r.rows.length - 1].seq : 0;
    more.addEventListener("click", async () => {
      more.disabled = true;
      const older = await readRows(last);
      if (older.ok && older.rows.length) { add(older.rows); last = older.rows[older.rows.length - 1].seq; more.disabled = false; }
      if (!older.ok || older.rows.length < 100 || last <= 0) more.remove();
    });
    const newCount = seen === null ? 0 : r.rows.filter(x => x.seq > seen).length;
    body.replaceChildren(
      el("p", { class: "note", role: "status" }, newCount ? `${newCount} new row${newCount === 1 ? "" : "s"} since you last looked` : `revision ${r.revision}`),
      list, r.rows.length >= 100 && last > 0 ? more : "");
  });
}

async function readRows(before) {
  try {
    const r = await command(S.app, "RecordRows", { limit: 100, before });
    return r && r.ok ? { ok: true, revision: r.revision, rows: parseList(r.rows) } : { ok: false, code: r && r.code, why: r && (r.why || (r.refusal && r.refusal.reason)) };
  } catch (e) { return { ok: false, why: errorText(e) }; }
}

function rowItem(x, fresh) {
  return el("li", { class: "row" + (fresh ? " new" : "") },
    el("span", { class: "seq mono" }, String(x.seq)),
    el("span", { class: "kind mono" }, x.kind, fresh ? el("span", { class: "chip ok" }, "new") : ""),
    el("span", { class: "entity mono" }, x.entity),
    el("span", { class: "who" }, x.author ? [avatar(x.author), nameOrYou(x.author)] : ""),
    el("span", { class: "chip" + (x.store === "ledger" ? " def" : "") }, x.store),
    el("span", { class: "summary mono" }, x.summary || ""));
}

// ---- knowledge: the graph -------------------------------------------------
//
// Every entry is a node coloured by its kind. With an entry selected, the
// graph is that entry, the entries it relates to and theirs (two steps,
// read from memory's edges), and the targets it applies to (dashed); with
// none, every entry grouped by kind, and the relations of the first ones
// as they are read. Clicking an entry goes to it.
function kindColour(kind) {
  const i = Math.max(0, KIND_ORDER.indexOf(kind));
  return "--color-chart-" + ((i % 8) + 1);
}

async function drawKnowledgeGraph(host, nodes, center) {
  if (typeof window.cytoscape !== "function") { host.replaceWith(el("p", { class: "note" }, "the graph library is not served")); return; }
  // a newer draw supersedes this one: it never touches the graph on screen
  const draw = (S.kdraw = (S.kdraw || 0) + 1);
  const css = getComputedStyle(document.documentElement);
  const v = name => css.getPropertyValue(name).trim();
  const byId = new Map(nodes.map(n => [n.id, n]));
  const label = n => (n.name || n.id.slice(0, 12)).split("/").slice(-2).join("/");
  const elements = [];
  const have = new Set();
  const addNode = (n, cls) => {
    if (!n || have.has(n.id)) return;
    have.add(n.id);
    elements.push({ data: { id: n.id, label: label(n), kind: n.kind, colour: v(kindColour(n.kind)) || v("--color-slate") }, classes: cls || "" });
  };
  const edgeIds = new Set();
  const addEdge = (from, to, rel, cls) => {
    const id = from + ">" + to + ">" + (rel || "");
    if (edgeIds.has(id) || !have.has(from) || !have.has(to)) return;
    edgeIds.add(id);
    elements.push({ data: { id: "e:" + id, source: from, target: to, rel: rel || "" }, classes: cls || "" });
  };
  if (center) {
    addNode(center, "center");
    const first = await readNodeRelations(center.id);
    const neighbours = [];
    for (const e of first.edges || []) {
      const other = e.from_id === center.id ? e.to_id : e.from_id;
      const n = byId.get(other);
      if (!n) continue;
      addNode(n); neighbours.push(n.id); addEdge(e.from_id, e.to_id, e.rel || e.kind);
    }
    for (const b of first.bindings || []) {
      if (!b.target) continue;
      const id = "target:" + b.target;
      if (!have.has(id)) { have.add(id); elements.push({ data: { id, label: b.target, kind: "target", colour: v("--color-text-muted") }, classes: "target" }); }
      addEdge(center.id, id, b.class || "applies to", "applies");
    }
    // the second step: the neighbours' own relations, a dozen at most
    const second = await Promise.all(neighbours.slice(0, 12).map(id => readNodeRelations(id).catch(() => ({ edges: [] }))));
    second.forEach(rel => {
      for (const e of rel.edges || []) {
        addNode(byId.get(e.from_id), "far"); addNode(byId.get(e.to_id), "far");
        addEdge(e.from_id, e.to_id, e.rel || e.kind, "far");
      }
    });
  } else {
    const kinds = [...new Set(nodes.map(n => n.kind))];
    for (const k of kinds) elements.push({ data: { id: "kind:" + k, label: k, kind: "group" }, classes: "group" });
    for (const n of nodes) { addNode(n); elements[elements.length - 1].data.parent = "kind:" + n.kind; }
  }
  if (draw !== S.kdraw || !host.isConnected) return;
  if (S.kcy) { try { S.kcy.destroy(); } catch (e) { /* torn down */ } }
  const cy = window.cytoscape({
    container: host, elements, boxSelectionEnabled: false, autounselectify: true, wheelSensitivity: 0.2, minZoom: 0.2, maxZoom: 1.6,
    style: [
      { selector: "node", style: { "background-color": "data(colour)", width: 14, height: 14, label: "data(label)", color: v("--color-text"), "font-family": v("--font-sans"), "font-size": 11, "text-valign": "bottom", "text-margin-y": 4, "text-max-width": 140, "text-wrap": "ellipsis" } },
      { selector: "node.center", style: { width: 26, height: 26, "border-width": 2, "border-color": v("--color-accent"), "font-size": 13, "font-weight": 500 } },
      { selector: "node.far", style: { opacity: 0.6, width: 10, height: 10, "font-size": 10 } },
      { selector: "node.target", style: { shape: "round-rectangle", "background-color": v("--color-bg-2"), "border-width": 1, "border-style": "dashed", "border-color": v("--color-rule-strong"), width: "label", height: 20, padding: "4px", "text-valign": "center", "text-margin-y": 0, color: v("--color-text-muted") } },
      { selector: "node.group", style: { "background-color": v("--color-bg-1"), "background-opacity": 0.6, "border-width": 1, "border-color": v("--color-rule"), shape: "round-rectangle", label: "data(label)", "text-valign": "top", "text-halign": "center", "text-margin-y": -4, color: v("--color-text-muted"), "font-size": 11, "text-transform": "uppercase", padding: "14px" } },
      { selector: "edge", style: { width: 1, "line-color": v("--color-rule-strong"), "curve-style": "bezier", "target-arrow-shape": "triangle", "target-arrow-color": v("--color-rule-strong"), "arrow-scale": 0.7, label: "data(rel)", "font-size": 9, color: v("--color-text-faint"), "text-rotation": "autorotate", "text-background-color": v("--color-bg-0"), "text-background-opacity": 1, "text-background-padding": "1px" } },
      { selector: "edge.applies", style: { "line-style": "dashed", "target-arrow-shape": "none" } },
      { selector: "edge.far", style: { opacity: 0.5, label: "" } },
    ],
    layout: center ? { name: "concentric", concentric: n => n.hasClass("center") ? 3 : n.hasClass("far") ? 1 : 2, levelWidth: () => 1, minNodeSpacing: 40, padding: 24, animate: false }
      : { name: "cose", padding: 24, animate: false, nodeRepulsion: 6000, idealEdgeLength: 60, componentSpacing: 60 },
  });
  cy.on("tap", "node", ev => {
    const id = ev.target.id();
    if (id.startsWith("kind:") || id.startsWith("target:")) return;
    location.hash = href("knowledge", id);
  });
  cy.on("mouseover", "node", () => { host.style.cursor = "pointer"; });
  cy.on("mouseout", "node", () => { host.style.cursor = ""; });
  S.kcy = cy;
  // the overview: the first entries' relations, drawn as they are read
  if (!center && S.knowledgeSource === "memory") {
    for (const n of nodes.slice(0, 60)) {
      readNodeRelations(n.id).then(rel => {
        if (S.kcy !== cy) return;
        for (const e of rel.edges || []) {
          const id = "e:" + e.from_id + ">" + e.to_id + ">" + (e.rel || "");
          if (cy.getElementById(id).length || !cy.getElementById(e.from_id).length || !cy.getElementById(e.to_id).length) continue;
          cy.add({ data: { id, source: e.from_id, target: e.to_id, rel: "" } });
        }
      }).catch(() => {});
    }
  }
}

// ---- knowledge: every node by kind, one node with its relations -----------

const KIND_ORDER = ["purpose", "mandate", "practice", "idea", "concept", "graph", "design", "document"];
const REVISABLE_KINDS = ["idea", "concept", "practice", "task_concept"];

function renderKnowledge(main) {
  if (S.knowledgeLoading && S.knowledge === null) { main.append(stateCard("", "loading knowledge…")); return; }
  if (S.errors.knowledge) { main.append(stateCard("unavailable", "knowledge is unavailable: " + errorText(S.errors.knowledge))); return; }
  const nodes = S.knowledge || [];
  const search = el("input", { type: "search", placeholder: `search ${nodes.length} entries`, value: S.filter || "", "aria-label": "Search knowledge", oninput: ev => { S.filter = ev.target.value; const groups = $("kn-groups"); if (groups) groups.replaceWith(knowledgeGroups()); } });
  const list = el("div", { class: "list", id: "kn-list" }, search, knowledgeGroups());
  const page = el("section", { class: "panel node", "aria-label": "Node" });
  const node = nodes.find(n => n.id === S.route.id);
  // the graph: the selected entry and what it relates to, two steps out;
  // with none selected, every entry by kind and the relations memory holds
  const graph = el("div", { class: "graph kgraph", role: "img", "aria-label": node ? "The entry and what it relates to" : "Every entry, by kind" });
  // after the list is painted: laying out hundreds of entries takes a while
  requestAnimationFrame(() => setTimeout(() => { if (graph.isConnected) drawKnowledgeGraph(graph, nodes, node); }, 0));
  if (!node) {
    page.append(el("h2", {}, "Knowledge"), el("p", { class: "note" }, `${nodes.length} entries: the organization's purpose, what each position is responsible for, and the practices it follows. Click one.`));
    if (S.knowledgeSource === "record") page.append(el("p", { class: "note" }, "related entries are not available here", S.knowledgeWhy ? ` (${S.knowledgeWhy})` : ""));
    if (S.calls.has("KnowledgeNodePropose")) page.append(nodeForm(null));
  } else if (typeof node.text !== "string") {
    // the list carries a summary: the whole text is read when it is opened
    page.append(nodePage(node), el("p", { class: "note", role: "status" }, "reading the whole text…"));
    S.textPending = true;
    nodeText(node).then(() => {}, e => { page.append(stateCard("unavailable", "the text could not be read: " + errorText(e))); });
  } else {
    page.append(nodePage(node));
    readNodeRelations(node.id).then(rel => page.append(relations(node, rel)));
    // the kinds a revision may carry (ops::KnowledgeNodeCommandCodec)
    if (S.calls.has("KnowledgeNodeRevise") && node.accepted && REVISABLE_KINDS.includes(node.kind)) page.append(nodeForm(node));
    if (S.calls.has("KnowledgeNodeRetire") && node.accepted) page.append(retireForm(node));
  }
  main.append(el("div", { class: "kn" }, list, el("div", { class: "kn-main" }, el("section", { class: "panel", "aria-label": "Knowledge graph" }, graph, el("p", { class: "note legend" }, node ? "click an entry to go to it; dashed is what it applies to" : "click an entry to open it")), page)));

  // the nodes that match the search, by kind: rebuilt on each keystroke,
  // the search field itself kept
  function knowledgeGroups() {
    const q = (S.filter || "").toLowerCase();
    const shown = nodes.filter(n => !q || (n.name || "").toLowerCase().includes(q) || (n.text || n.summary || "").toLowerCase().includes(q));
    const kinds = [...new Set(shown.map(n => n.kind))].sort((a, b) => (KIND_ORDER.indexOf(a) + 99) % 99 - (KIND_ORDER.indexOf(b) + 99) % 99 || a.localeCompare(b));
    return el("div", { id: "kn-groups" }, kinds.map(k => el("div", { class: "group" },
      el("h3", {}, k, " ", el("span", { class: "mono" }, String(shown.filter(n => n.kind === k).length))),
      el("ul", { class: "items" }, shown.filter(n => n.kind === k).sort((a, b) => (a.name || "").localeCompare(b.name || "")).map(n =>
        el("li", {}, el("a", { href: href("knowledge", n.id), "aria-current": n.id === S.route.id ? "true" : null },
          n.name || n.id.slice(0, 19), el("span", { class: "sub" }, (n.text || n.summary || "").slice(0, 90))))))),
    ), shown.length ? "" : el("p", { class: "note", style: "padding: 8px 12px" }, "no node matches"));
  }
}

// Propose a node, or a revision of one: the record's Knowledge policy
// decides whether it is admitted, reviewed or refused.
function nodeForm(prev) {
  const kind = el("select", { name: "kind" }, ["practice", "idea", "concept"].map(k => el("option", { value: k, selected: prev && prev.kind === k ? "" : null }, k)));
  const name = el("input", { name: "name", placeholder: "family/name", required: true, value: prev ? prev.name || "" : "" });
  const text = el("textarea", { name: "text", required: true, placeholder: "the knowledge, as it should read" }, prev ? prev.text || "" : "");
  const target = el("input", { name: "target", placeholder: "org, or position:<name>", value: "org" });
  const rationale = el("input", { name: "rationale", placeholder: "why, in a line" });
  const out = el("div", {});
  return el("form", { class: "act", onsubmit: async ev => {
    ev.preventDefault();
    // the entry it is written from, before the head answers
    const where = { tab: S.route.tab, id: S.route.id };
    out.replaceChildren(el("div", { class: "receipt" }, "submitting…"));
    const payload = { request_id: requestId(), record_head: S.record.record_head, kind: prev ? prev.kind : kind.value, name: name.value.trim(), text: text.value, author: (S.principal && S.principal.name) || "", target: target.value.trim() || "org", rationale: rationale.value.trim() };
    if (prev) payload.supersedes = prev.id;
    try {
      const reply = await command(S.app, prev ? "KnowledgeNodeRevise" : "KnowledgeNodePropose", payload);
      const refusal = await settled(reply, prev ? `revision of ${prev.name} proposed` : `${kind.value} ${name.value.trim()} proposed`, where);
      if (refusal) out.replaceChildren(refusal);
    } catch (e) { out.replaceChildren(el("div", { class: "receipt refused" }, errorText(e))); }
  } },
    el("h3", {}, prev ? `revise this ${prev.kind}` : "propose a node"),
    prev ? "" : el("label", {}, "kind", kind),
    el("label", {}, "name", name),
    el("label", {}, "text", text),
    el("label", {}, "target", target),
    el("label", {}, "rationale", rationale),
    el("div", { class: "actions" }, el("button", { class: "primary", type: "submit" }, prev ? "Submit for approval" : "Submit for approval")),
    out,
  );
}

function retireForm(node) {
  const rationale = el("input", { name: "rationale", placeholder: "why it goes, in a line", required: true });
  const out = el("div", {});
  return el("form", { class: "act", onsubmit: async ev => {
    ev.preventDefault();
    // the entry it is written from, before the head answers
    const where = { tab: S.route.tab, id: S.route.id };
    out.replaceChildren(el("div", { class: "receipt" }, "submitting…"));
    try {
      const reply = await command(S.app, "KnowledgeNodeRetire", { request_id: requestId(), record_head: S.record.record_head, id: node.id, rationale: rationale.value.trim() });
      const refusal = await settled(reply, `retirement of ${node.name} proposed`, where);
      if (refusal) out.replaceChildren(refusal);
    } catch (e) { out.replaceChildren(el("div", { class: "receipt refused" }, errorText(e))); }
  } },
    el("h3", {}, "Remove this entry"),
    el("label", {}, "rationale", rationale),
    el("div", { class: "actions" }, el("button", { type: "submit" }, "Submit removal for approval")),
    out,
  );
}

function nodePage(n) {
  const practice = (S.practices || []).find(p => p.digest === n.id);
  const wrap = el("div", {},
    el("header", {}, el("h2", {}, n.name || n.id), el("span", { class: "badge " + (n.accepted ? "ratified" : n.projection_state) }, n.kind, " · ", n.accepted ? "ratified" : n.projection_state)),
    el("p", { class: "text" }, typeof n.text === "string" ? n.text : (n.summary || "")),
    el("dl", {},
      el("dt", {}, "id"), el("dd", { class: "mono" }, n.id),
      el("dt", {}, "author"), el("dd", {}, n.author || ""),
      el("dt", {}, "revision"), el("dd", { class: "mono" }, n.revision || ""),
      n.supersedes ? el("dt", {}, "supersedes") : "", n.supersedes ? el("dd", {}, el("a", { href: href("knowledge", n.supersedes), class: "mono" }, n.supersedes.slice(0, 19))) : "",
      practice && practice.review_id ? el("dt", {}, "review") : "", practice && practice.review_id ? el("dd", {}, el("a", { href: href("board", practice.review_id), class: "mono" }, practice.review_id), practice.review_outcome ? " · " + practice.review_outcome : "") : "",
      practice && practice.rationale ? el("dt", {}, "rationale") : "", practice && practice.rationale ? el("dd", {}, practice.rationale) : "",
    ),
  );
  return wrap;
}

function relations(n, rel) {
  const wrap = el("div", {});
  wrap.append(el("h3", {}, "applies to"));
  if (rel.bindings === null) wrap.append(el("p", { class: "note" }, "bindings unavailable"));
  else if (!rel.bindings.length) wrap.append(el("p", { class: "note" }, "nothing: this node binds no target"));
  else wrap.append(el("ul", { class: "edges" }, rel.bindings.map(b => el("li", {}, el("span", { class: "rel" }, b.class || "binds"), targetLink(b.target), el("span", { class: "note" }, b.author ? "by " + b.author : "")))));
  wrap.append(el("h3", {}, "related"));
  if (rel.edges === null) wrap.append(el("p", { class: "note" }, S.knowledgeSource === "memory" ? "related entries could not be read" : "related entries are not available here"));
  else if (!rel.edges.length) wrap.append(el("p", { class: "note" }, "none"));
  else wrap.append(el("ul", { class: "edges" }, rel.edges.map(e => {
    const other = e.from_id === n.id ? e.to_id : e.from_id;
    const otherNode = (S.knowledge || []).find(k => k.id === other);
    return el("li", {}, el("span", { class: "rel" }, (e.from_id === n.id ? "→ " : "← ") + (e.rel || e.kind || "")), el("a", { href: href("knowledge", other) }, otherNode ? otherNode.name : other));
  })));
  return wrap;
}

function targetLink(target) {
  if (!target) return el("span", { class: "note" }, "org");
  if (target.startsWith("position:")) return el("a", { href: href("org", target) }, target.slice(9));
  return el("span", { class: "mono" }, target);
}

// ---- shell ---------------------------------------------------------------

// Every organization's UI in one list, in the rail of every organization
// face: the habitat first, then each organization it holds, each entered
// signed in through the habitat head's hand-in (`/organisms/<name>/face`,
// an absolute address on the habitat's face), with the UIs it declares
// nested under it. The list is, in order of preference: `organizations`
// as this organization's read carries it (a child's head fetches it from
// its habitat); the habitat's own `Uis` rows (on the habitat's face); this
// organization and its habitat (`habitat: {name, face}`); or the
// organizations the record names.
function readObject(v) { if (!v) return null; if (typeof v === "object") return v; try { return JSON.parse(v); } catch (e) { return null; } }
function renderOrganizations(name, idx) {
  const list = $("orgs");
  if (!list) return;
  list.replaceChildren();
  const habitat = readObject(S.org && S.org.habitat) || readObject(idx.habitat);
  const base = (habitat && habitat.face ? habitat.face : location.origin).replace(/\/$/, "");
  const handIn = n => base + "/organisms/" + encodeURIComponent(n) + "/face";
  const entry = (label, href_, state, current, extra) => el("li", {},
    el("a", { href: href_, "aria-current": current ? "page" : null, target: current ? null : "_blank", rel: current ? null : "noopener" },
      el("span", { class: "dot " + (state === "up" || current ? "up" : state ? "down" : "") }), label,
      current ? el("span", { class: "note" }, " this one") : state && state !== "up" ? el("span", { class: "note" }, " " + state) : ""),
    extra || "");
  const items = [];
  const given = parseList(idx.organizations);
  if (given.length) {
    // the organization this face serves is the entry its head marks
    // `current` (a child's own name is not on its Index read), else by name
    for (const o of given) {
      const current = o.current === true || (!!idx.name && o.name === idx.name);
      items.push(entry(o.name, current ? "#/org" : (o.face_link || handIn(o.name)), o.state === "grafted" ? "not answering" : o.state, current));
    }
  } else if (S.uis && S.uis.length) {
    // on the habitat's face: itself, then each organism, its declared UIs under it
    items.push(entry(name, "#/org", "up", true));
    const byOrg = new Map();
    for (const u of S.uis) { if (!byOrg.has(u.organism)) byOrg.set(u.organism, []); byOrg.get(u.organism).push(u); }
    const organisms = new Map(parseList(S.org ? S.org.organisms : idx.organisms).map(o => [o.name, o]));
    for (const [org, uis] of byOrg) {
      const declared = uis.filter(u => u.kind === "declared" && u.name);
      const sub = declared.length ? el("ul", { class: "sub" }, declared.map(u => el("li", {},
        u.url ? el("a", { href: u.url, target: "_blank", rel: "noopener" }, u.label || u.name) : el("span", { class: "note" }, (u.label || u.name) + (u.loopback_host ? " · loopback only on " + u.loopback_host : u.note ? " · " + u.note : ""))))) : "";
      const o = organisms.get(org);
      items.push(entry(org, handIn(org), o ? o.state : "", false, sub));
    }
  } else if (habitat && habitat.name) {
    items.push(entry(habitat.name, base + "/organization", "up", false), entry(name, "#/org", "up", true));
  } else {
    const orgs = parseList(S.org ? S.org.organisms : idx.organisms);
    if (!orgs.length) return;
    items.push(entry(name, "#/org", "up", true), ...orgs.map(o => entry(o.name, handIn(o.name), o.state, false)));
  }
  list.append(el("h3", {}, "organizations"), el("ul", {}, items));
}

function renderShell() {
  const idx = S.index || {};
  const horizon = $("horizon");
  horizon.replaceChildren();
  const name = idx.name || (S.record && "record " + S.record.record_id.slice(0, 12)) || "organization";
  horizon.append(el("span", { class: "org" }, name));
  renderOrganizations(name, idx);
  const who = $("who");
  who.replaceChildren(S.principal ? el("span", {}, el("b", {}, S.principal.name), " · ", S.principal.mode) : "");
  const picker = $("theme");
  if (picker && !picker.options.length) {
    picker.append(el("option", { value: "follow" }, "follow the system"), ...THEMES.map(t => el("option", { value: t.name }, t.label)));
    picker.addEventListener("change", () => {
      const v = picker.value;
      writeThemeChoice(v === "follow" ? { theme: readThemeChoice().theme, follow: true } : { theme: v, follow: false });
    });
  }
  if (picker) { const c = readThemeChoice(); picker.value = c.follow ? "follow" : c.theme; }
  for (const a of document.querySelectorAll(".tabs a")) a.setAttribute("aria-current", a.dataset.tab === S.route.tab ? "page" : "false");
  const ev = $("evidence");
  ev.replaceChildren(
    el("span", {}, el("b", {}, "record "), S.record ? S.record.record_head.slice(0, 12) : "…"),
    el("span", {}, el("b", {}, "revision "), S.record ? S.record.record_revision : "…"),
    el("span", {}, el("b", {}, "reads "), Object.entries(S.reads).filter(([, v]) => v).map(([k]) => k).join(" ") || "…"),
  );
}

function render() {
  S.typing = false;
  S.textPending = false;
  S.route = readRoute();
  renderShell();
  const main = $("main");
  main.replaceChildren();
  if (S.reading && READING_VIEWS.includes(S.route.tab)) main.append(stateCard("", "reading the record…"));
  else if (S.route.tab === "org") renderOrg(main);
  else if (S.route.tab === "board") renderBoard(main);
  else if (S.route.tab === "hats") renderHats(main);
  else if (S.route.tab === "record") renderRecord(main);
  else renderKnowledge(main);
  // a write's receipt stays in view on the screen it came from
  // (on Knowledge, on the entry it was written from)
  const r = S.receipt;
  const here = r && r.tab === S.route.tab && (r.tab !== "knowledge" || (r.id || "") === (S.route.id || ""));
  if (here) {
    const insp = main.querySelector(".insp") || main.querySelector(".node") || main.querySelector(".hats-screen");
    if (insp) insp.prepend(r.card);
  }
  // the open node's text still being read draws this screen again: its
  // receipt stays for that draw
  S.receipt = here && S.textPending ? r : null;
}

async function boot() {
  const main = $("main");
  main.replaceChildren(stateCard("", "reading the record…"));
  try { await loadAll(true); }
  catch (e) {
    if (e instanceof ReadError && e.status === 401) { location.href = "/auth/login"; return; }
    main.replaceChildren(stateCard("refused", errorText(e)));
    return;
  }
  S.drawn = true;
  render();
}

addEventListener("hashchange", render);
// something typed on the screen: a late read does not draw over it
$("main").addEventListener("input", ev => { if (ev.target.type !== "search") S.typing = true; });
boot();
