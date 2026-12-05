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
  seat: { me: "", positions: [], board: false }, everyone: false,
  // the amendment being drafted: its steps, the step form open on the
  // selected position, and the head's check of the draft as it stands
  draft: [], form: null, draftCheck: null, amendments: null,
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
  return { tab: ["org", "board", "knowledge"].includes(tab) ? tab : "org", id };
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
  for (const c of children.flat()) {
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

async function loadAll() {
  const apps = await readJson(`${API}`);
  const item = apps.data && apps.data.items && apps.data.items[0];
  if (!item) throw new ReadError(404, "no_application", "the head serves no record");
  S.app = item.id;
  S.record = apps.source;
  const caps = await read(S.app, "capabilities");
  S.principal = caps.data.principal || null;
  S.reads = caps.data.reads || {};
  S.calls = await describe(S.app);
  const jobs = [
    command(S.app, "Index", { limit: 200 }).then(x => { S.index = x; }, e => { S.errors.index = e; }),
    // the org chart row; a head without it answers a malformed-call
    // refusal, and the chart falls back to the index's positions
    // every organization's UIs, where this head is a habitat's (`Uis`)
    (S.calls.has("Uis") ? command(S.app, "Uis", { limit: 200 }).then(x => { if (x && x.ok) S.uis = parseList(x.uis); }, () => {}) : Promise.resolve()),
    command(S.app, "Org", { limit: 500 }).then(x => { if (x && x.ok) S.org = x; else S.errors.org = new ReadError(200, "org_refused", (x && (x.why || (x.refusal && x.refusal.reason))) || ""); }, e => { S.errors.org = e; }),
    readAllKnowledge().then(x => { S.knowledge = x; }, e => { S.errors.knowledge = e; }),
    read(S.app, "dna/reviews?limit=100").then(x => { S.reviews = x.data.items; }, e => { S.errors.reviews = e; }),
    read(S.app, "dna/practices?limit=100").then(x => { S.practices = x.data.items; }, e => { S.errors.practices = e; }),
    readTasks().then(x => { S.tasks = x; }, e => { S.errors.tasks = e; }),
    // the record's amendments, those waiting for a verdict among them
    (S.calls.has("Amendments") ? command(S.app, "Amendments", { limit: 100 }).then(x => { S.amendments = x && x.ok ? parseList(x.amendments) : []; }, () => { S.amendments = []; }) : Promise.resolve()),
  ];
  await Promise.all(jobs);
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

async function readProjectedKnowledge() {
  S.knowledgeSource = "memory";
  const items = [];
  let cursor = null, snapshot = null;
  for (let page = 0; page < 20; page++) {
    let q = "dna/knowledge/nodes?limit=100";
    if (cursor) q += `&cursor=${encodeURIComponent(cursor)}&snapshot=${encodeURIComponent(snapshot)}`;
    const r = await read(S.app, q);
    items.push(...(r.data.items || []));
    snapshot = r.data.page && r.data.page.snapshot;
    if (!r.data.page || !r.data.page.has_more) break;
    cursor = r.data.page.next_cursor;
  }
  return items;
}

async function readNodeRelations(id) {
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

function parseList(s) { try { const v = JSON.parse(s || "[]"); return Array.isArray(v) ? v : []; } catch (e) { return []; } }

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
function openAt(id) { return (S.tasks || []).filter(t => isOpen(t) && (t.assignee === id || t.position === id)).length; }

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
    n.twoPerson ? el("dt", {}, "review") : "", n.twoPerson ? el("dd", {}, "a change to it needs two people") : "",
    el("dt", {}, "open steps"), el("dd", { class: open ? "" : "note" }, open ? open + " waiting on this position" : "none"),
    el("dt", {}, "mandate"), el("dd", {}, el("span", { class: "badge " + n.mandate.state }, n.mandate.state)),
    n.reviews && n.reviews.length ? el("dt", {}, "signs") : "", n.reviews && n.reviews.length ? el("dd", {}, n.reviews.map(r => el("div", { class: "mono" }, r))) : "",
    n.roles && n.roles.length ? el("dt", {}, "roles") : "", n.roles && n.roles.length ? el("dd", {}, n.roles.join(" ")) : "",
  );
  wrap.append(dl);
  if (n.mandate.node) wrap.append(el("p", { class: "text" }, n.mandate.node.text), el("p", { class: "note mono" }, n.mandate.node.name, " · ", n.mandate.node.id.slice(0, 19)));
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
    panel.append(el("div", { class: "verdict blocked" }, el("b", {}, "This draft can't be applied"), p.why || p.code || "refused"),
      el("div", { class: "actions" }, el("button", { type: "button", onclick: discardDraft }, "Discard")));
    return panel;
  }
  const lines = [...(p.added || "").split("\n").filter(Boolean).map(l => el("div", { class: "mono add" }, "+ " + l)),
                 ...(p.removed || "").split("\n").filter(Boolean).map(l => el("div", { class: "mono del" }, "- " + l))];
  panel.append(el("div", { class: "preview" }, el("div", { class: "diff" }, ...(lines.length ? lines : [el("div", { class: "note" }, "this changes nothing")]))));
  // whose approval it needs, as the head judges it on the chart before the change
  const need = p.need || "";
  const deciders = String(p.deciders || "").split(" ").filter(Boolean);
  panel.append(need
    ? el("div", { class: "verdict " + need, role: "status" },
        el("b", {}, need === "direct" ? "Applies directly" : need === "review" ? "Goes to review" : "Can't be approved"),
        p.need_why || "",
        need === "review" && deciders.length ? el("div", { class: "deciders" }, "Decided by ", deciders.map(d => el("span", { class: "holder" }, avatar(d), holderName(d)))) : "")
    : el("div", { class: "verdict", role: "status" }, el("b", {}, "Approval"), "The head says whether it applies directly or goes to review when it is submitted."));
  if (p.pending) panel.append(el("p", { class: "note" }, "The same steps already wait for a verdict: ", el("span", { class: "mono" }, p.pending)));
  const out = el("div", {});
  panel.append(el("div", { class: "actions" },
    need === "blocked" || !lines.length ? "" : el("button", { type: "button", class: "primary", onclick: () => submitDraft(out, text) }, need === "direct" ? "Apply amendment" : "Propose amendment"),
    el("button", { type: "button", onclick: discardDraft }, "Discard")), out);
  return panel;
}

function discardDraft() { S.draft = []; S.draftCheck = null; render(); }

// Checks the draft against the record's head, then redraws the draft
// alone, so a form being typed in is left as it is.
async function checkDraft(text) {
  let check;
  try { check = { text, preview: await command(S.app, "BatchPreview", { steps: text }) }; }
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
async function settled(reply, said) {
  const card = receiptCard(reply, said);
  if (!reply || reply.ok === false) return card;
  S.receipt = { tab: S.route.tab, id: S.route.id, card };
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

// ---- the board: reviews and handed tasks as columns ---------------------

function renderBoard(main) {
  const reviews = S.reviews || [];
  const tasks = (S.tasks || []).filter(t => S.everyone || mineTask(t));
  // The lanes a person expects of a board. The record's words map onto
  // them: a Task handed to nobody is backlog, handed to someone is to do,
  // one its assignee took, in a transfer or waiting on something is in progress, a Review
  // the Board has not decided is in review, and a decided Task or a settled
  // Review is done.
  const open = t => !["done", "delivered", "decided", "refused", "retired"].includes(t.state);
  const inProgress = t => open(t) && (t.taken || t.state.startsWith("transfer") || !!t.waiting);
  const columns = [
    { key: "backlog", title: "Backlog", items: tasks.filter(t => open(t) && !inProgress(t) && !t.assignee).map(taskCard), unavailable: S.errors.tasks },
    { key: "todo", title: "To do", items: tasks.filter(t => open(t) && !inProgress(t) && t.assignee).map(taskCard), unavailable: S.errors.tasks },
    { key: "doing", title: "In progress", items: tasks.filter(inProgress).map(taskCard), unavailable: S.errors.tasks },
    { key: "review", title: "In review", items: reviews.filter(r => r.state === "pending").map(reviewCard) },
    { key: "done", title: "Done", items: [
      ...tasks.filter(t => !open(t)).map(taskCard),
      ...reviews.filter(r => r.state === "settled").slice().reverse().slice(0, 40).map(reviewCard),
    ], unavailable: S.errors.tasks && !reviews.some(r => r.state === "settled") ? S.errors.tasks : null },
  ];
  const pending = reviews.filter(r => r.state === "pending");
  const board = el("div", { class: "board", role: "list" }, columns.map(c => el("section", { class: "column", role: "listitem", "aria-label": c.title },
    el("header", {}, el("h2", {}, c.title), el("span", { class: "n" }, c.unavailable ? "" : String(c.items.length)),
      c.key === "review" && pending.length > 1 && S.calls.has("ReviewVerdict") ? approveAll(pending) : ""),
    c.unavailable ? el("div", { class: "empty", title: errorText(c.unavailable) }, "tasks are not readable from this head yet (", c.unavailable.code, ")")
      : c.items.length ? el("ul", { class: "cards" }, c.items) : el("div", { class: "empty" }, "nothing here"),
  )));
  const current = S.route.id;
  const insp = el("aside", { class: "panel insp", "aria-label": "Inspector" });
  const review = reviews.find(r => r.id === current);
  const task = tasks.find(t => t.id === current);
  if (review) insp.append(reviewInspector(review));
  else if (task) insp.append(taskInspector(task));
  else insp.append(el("h2", {}, "Select a card"), el("p", { class: "note" }, "A card is a task someone is doing, or a change waiting for approval. Click one to see it."));
  // the lanes take the width; the selected card opens beneath them
  const toggle = el("div", { class: "seg", role: "group", "aria-label": "Whose tasks" },
    el("button", { type: "button", "aria-pressed": String(!S.everyone), onclick: () => { S.everyone = false; render(); } }, "My tasks"),
    el("button", { type: "button", "aria-pressed": String(S.everyone), onclick: () => { S.everyone = true; render(); } }, "Everyone's"));
  main.append(el("div", { class: "board-screen" },
    el("div", { class: "board-bar" }, S.calls.has("TaskOpen") ? newTaskForm() : "", toggle),
    el("div", { class: "board-wrap" }, board), insp));
}

// What a Review is about, when its row carries no question: the
// proposal it decides, by name.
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

function reviewTitle(r) {
  if (r.question) return r.question;
  const p = (S.practices || []).find(x => x.review_id === r.id || x.digest === r.knowledge_digest);
  if (p) return `ratify ${p.kind} ${p.name}`;
  const n = (S.knowledge || []).find(x => x.id === r.knowledge_digest);
  if (n) return `ratify ${n.kind} ${n.name || ""}`.trim();
  return r.id;
}

function reviewCard(r) {
  return el("li", {}, el("a", { class: "card", href: href("board", r.id), "aria-current": r.id === S.route.id ? "true" : null },
    el("span", { class: "title" }, reviewTitle(r)),
    el("span", { class: "meta" }, r.state === "pending" ? (r.required_authority === "board" ? "waiting for the board" : `waiting for ${r.required_authority}`) : (r.settled || r.outcome), " · ", el("span", { class: "mono" }, r.id)),
  ));
}
function taskCard(t) {
  return el("li", {}, el("a", { class: "card", href: href("board", t.id), "aria-current": t.id === S.route.id ? "true" : null },
    el("span", { class: "title" }, t.outcome || t.id),
    el("span", { class: "meta" }, taskWho(t), t.waiting ? " · waiting on " + t.waiting : "", isOpen(t) ? "" : " · " + t.state),
  ));
}

// ---- tasks: tickets for the chart's positions ---------------------------

const posName = id => String(id || "").replace(/^position:/, "");
const isPosition = id => String(id || "").startsWith("position:");
function isOpen(t) { return !["done", "delivered", "decided", "refused", "retired", "failed", "cancelled", "declined", "timeout", "escalated"].includes(t.state); }
function iHold(id) { return S.seat.board || S.seat.positions.includes(id); }
// Mine: for a position I hold, or with me working on it.
function mineTask(t) {
  const me = S.seat.me;
  return (me && t.assignee === me) || S.seat.positions.includes(t.assignee) || S.seat.positions.includes(t.position);
}
// Who a Task is for and who is on it, in words.
function taskWho(t) {
  const pos = t.position ? posName(t.position) : "";
  if (!t.assignee) return "nobody yet";
  if (isPosition(t.assignee)) return "for " + posName(t.assignee);
  return (pos ? "for " + pos + " · " : "") + t.assignee + (!isOpen(t) ? "" : t.taken ? " is on it" : "");
}
function canTake(t) {
  return isOpen(t) && t.state === "handed" && t.assignee !== S.seat.me && (!t.assignee || (isPosition(t.assignee) && iHold(t.assignee)));
}
function canWork(t) {
  const me = S.seat.me;
  return isOpen(t) && t.state === "handed" && !!me && (t.assignee === me || t.opened_by === me || iHold(t.position) || iHold(t.assignee));
}
function canFinish(t) {
  return isOpen(t) && t.state === "handed" && (!t.assignee || t.assignee === S.seat.me || (isPosition(t.assignee) && iHold(t.assignee)));
}
// The positions a Task can go to: every stated one, with who holds it.
function positionOptions(selected, except) {
  return statedPositions(organization()).filter(p => p.id !== except).map(p => el("option", { value: p.id, selected: p.id === selected ? "" : null },
    p.name + (p.holders.length ? " (" + p.holders.join(", ") + ")" : " (vacant)")));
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

// A new task, from the board: what needs doing and the position whose
// holder does it, mine by default.
function newTaskForm() {
  const outcome = el("input", { name: "outcome", placeholder: "what needs doing, in a line", required: true, "aria-label": "What needs doing" });
  const position = el("select", { name: "position", required: true, "aria-label": "For position" }, ...positionOptions(S.seat.positions.find(p => p !== "position:board") || S.seat.positions[0] || ""));
  const out = el("div", {});
  const form = el("form", { class: "new-task", "aria-label": "New task", onsubmit: async ev => {
    ev.preventDefault();
    out.replaceChildren(el("div", { class: "receipt" }, "adding…"));
    try {
      const reply = await command(S.app, "TaskOpen", { request_id: requestId(), outcome: outcome.value.trim(), position: position.value });
      if (!reply || reply.ok === false) { out.replaceChildren(receiptCard(reply, "")); return; }
      S.receipt = { tab: "board", id: reply.task_id, card: el("div", { class: "receipt" }, "added for ", posName(position.value), ": ", outcome.value.trim()) };
      await loadAll();
      if (!S.everyone && !(S.tasks || []).some(t => t.id === reply.task_id && mineTask(t))) S.everyone = true;
      location.hash = href("board", reply.task_id);
      render();
    } catch (e) { out.replaceChildren(el("div", { class: "receipt refused" }, errorText(e))); }
  } },
    outcome, position,
    el("button", { class: "primary", type: "submit" }, "Add task"),
    out,
  );
  return form;
}

function taskInspector(t) {
  const wrap = el("div", {}, el("h2", {}, t.outcome || t.id));
  wrap.append(el("dl", {},
    el("dt", {}, "state"), el("dd", {}, el("span", { class: "badge" }, isOpen(t) ? (t.taken ? "in progress" : "to do") : t.state), t.waiting ? " · waiting on " + t.waiting : ""),
    t.position || isPosition(t.assignee) ? el("dt", {}, "for") : "", t.position || isPosition(t.assignee) ? el("dd", {}, posName(t.position || t.assignee)) : "",
    t.assignee && !isPosition(t.assignee) ? el("dt", {}, "working on it") : "", t.assignee && !isPosition(t.assignee) ? el("dd", {}, t.assignee) : "",
    t.opened_by ? el("dt", {}, "opened by") : "", t.opened_by ? el("dd", {}, t.opened_by) : "",
    t.result ? el("dt", {}, "result") : "", t.result ? el("dd", { class: "text" }, t.result.replace(/^by [^:]*: /, "")) : "",
    t.obligation ? el("dt", {}, "done when") : "", t.obligation ? el("dd", {}, t.obligation, t.evidence_required ? " · evidence required" : "") : "",
    el("dt", {}, "task"), el("dd", { class: "mono" }, t.id),
  ));
  if (canTake(t) && S.calls.has("TaskTake")) {
    wrap.append(el("div", { class: "actions" }, el("button", { class: "primary", type: "button", onclick: () => act(wrap, "TaskTake", { task_id: t.id }, "you are on it") }, "Take it")));
  }
  if (canWork(t) && S.calls.has("TaskNote")) {
    const text = el("textarea", { name: "update", placeholder: "what happened, a link, what is next", "aria-label": "Update" });
    wrap.append(el("form", { class: "act", "aria-label": "Post an update", onsubmit: ev => {
      ev.preventDefault();
      if (text.value.trim()) act(wrap, "TaskNote", { task_id: t.id, text: text.value.trim() }, "update posted");
    } }, el("h3", {}, "Post an update"), text, el("div", { class: "actions" }, el("button", { type: "submit" }, "Post update"))));
  }
  if (canWork(t) && S.calls.has("TaskHand") && t.reassignment_supported) {
    const to = el("select", { name: "to", "aria-label": "Hand to" }, ...positionOptions("", t.position || t.assignee));
    wrap.append(el("form", { class: "act", "aria-label": "Hand to another position", onsubmit: ev => {
      ev.preventDefault();
      if (to.value) act(wrap, "TaskHand", { task_id: t.id, position: to.value }, "handed to " + posName(to.value));
    } }, el("h3", {}, "Hand to another position"), to, el("div", { class: "actions" }, el("button", { type: "submit" }, "Hand it over"))));
  }
  if (canFinish(t) && S.calls.has("TaskDone")) {
    const text = el("input", { name: "done", placeholder: "what was done (optional)", "aria-label": "What was done" });
    wrap.append(el("form", { class: "act", "aria-label": "Mark done", onsubmit: ev => {
      ev.preventDefault();
      act(wrap, "TaskDone", { task_id: t.id, text: text.value.trim() || "done" }, "marked done");
    } }, el("h3", {}, "Finish"), text, el("div", { class: "actions" }, el("button", { class: "primary", type: "submit" }, "Mark done"))));
  }
  const hist = Array.isArray(t.history) ? t.history : [];
  if (hist.length) wrap.append(el("h3", {}, "history"), el("ul", { class: "history" }, hist.map((h, i) => el("li", {}, historyLine(h, i)))));
  return wrap;
}

// One line of a Task's history, in words.
function historyLine(h, i) {
  const by = h.by ? el("span", { class: "note" }, " · " + h.by) : "";
  if (h.kind === "task.noted") return el("span", {}, el("span", { class: "update" }, h.text || ""), by);
  if (h.kind === "task.reassigned") return el("span", {}, h.to === h.by ? h.to + " took it" : "given to " + h.to, h.to === h.by ? "" : by);
  if (h.kind === "task.handed") return el("span", {}, (i === 0 ? "opened for " : "handed to ") + (isPosition(h.to) ? posName(h.to) : h.to || "nobody"), by);
  return el("span", {}, (h.kind || "").replace(/^task\./, ""), " ", h.to || "", by);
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
  if (S.errors.knowledge) { main.append(stateCard("unavailable", "knowledge is unavailable: " + errorText(S.errors.knowledge))); return; }
  const nodes = S.knowledge || [];
  const search = el("input", { type: "search", placeholder: `search ${nodes.length} entries`, value: S.filter || "", "aria-label": "Search knowledge", oninput: ev => { S.filter = ev.target.value; const groups = $("kn-groups"); if (groups) groups.replaceWith(knowledgeGroups()); } });
  const list = el("div", { class: "list", id: "kn-list" }, search, knowledgeGroups());
  const page = el("section", { class: "panel node", "aria-label": "Node" });
  const node = nodes.find(n => n.id === S.route.id);
  // the graph: the selected entry and what it relates to, two steps out;
  // with none selected, every entry by kind and the relations memory holds
  const graph = el("div", { class: "graph kgraph", role: "img", "aria-label": node ? "The entry and what it relates to" : "Every entry, by kind" });
  queueMicrotask(() => drawKnowledgeGraph(graph, nodes, node));
  if (!node) {
    page.append(el("h2", {}, "Knowledge"), el("p", { class: "note" }, `${nodes.length} entries: the organization's purpose, what each position is responsible for, and the practices it follows. Click one.`));
    if (S.knowledgeSource === "record") page.append(el("p", { class: "note" }, "related entries are not available here", S.knowledgeWhy ? ` (${S.knowledgeWhy})` : ""));
    if (S.calls.has("KnowledgeNodePropose")) page.append(nodeForm(null));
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
    const shown = nodes.filter(n => !q || (n.name || "").toLowerCase().includes(q) || (n.text || "").toLowerCase().includes(q));
    const kinds = [...new Set(shown.map(n => n.kind))].sort((a, b) => (KIND_ORDER.indexOf(a) + 99) % 99 - (KIND_ORDER.indexOf(b) + 99) % 99 || a.localeCompare(b));
    return el("div", { id: "kn-groups" }, kinds.map(k => el("div", { class: "group" },
      el("h3", {}, k, " ", el("span", { class: "mono" }, String(shown.filter(n => n.kind === k).length))),
      el("ul", { class: "items" }, shown.filter(n => n.kind === k).sort((a, b) => (a.name || "").localeCompare(b.name || "")).map(n =>
        el("li", {}, el("a", { href: href("knowledge", n.id), "aria-current": n.id === S.route.id ? "true" : null },
          n.name || n.id.slice(0, 19), el("span", { class: "sub" }, (n.text || "").slice(0, 90))))))),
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
    out.replaceChildren(el("div", { class: "receipt" }, "submitting…"));
    const payload = { request_id: requestId(), record_head: S.record.record_head, kind: prev ? prev.kind : kind.value, name: name.value.trim(), text: text.value, author: (S.principal && S.principal.name) || "", target: target.value.trim() || "org", rationale: rationale.value.trim() };
    if (prev) payload.supersedes = prev.id;
    try {
      const reply = await command(S.app, prev ? "KnowledgeNodeRevise" : "KnowledgeNodePropose", payload);
      const refusal = await settled(reply, prev ? `revision of ${prev.name} proposed` : `${kind.value} ${name.value.trim()} proposed`);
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
    out.replaceChildren(el("div", { class: "receipt" }, "submitting…"));
    try {
      const reply = await command(S.app, "KnowledgeNodeRetire", { request_id: requestId(), record_head: S.record.record_head, id: node.id, rationale: rationale.value.trim() });
      const refusal = await settled(reply, `retirement of ${node.name} proposed`);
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
    el("p", { class: "text" }, n.text || ""),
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
  S.route = readRoute();
  renderShell();
  const main = $("main");
  main.replaceChildren();
  if (S.route.tab === "org") renderOrg(main);
  else if (S.route.tab === "board") renderBoard(main);
  else renderKnowledge(main);
  // a write's receipt stays in view on the screen it came from
  const r = S.receipt;
  if (r && r.tab === S.route.tab) {
    const insp = main.querySelector(".insp") || main.querySelector(".node");
    if (insp) insp.prepend(r.card);
  }
  S.receipt = null;
}

async function boot() {
  const main = $("main");
  main.replaceChildren(stateCard("", "reading the record…"));
  try { await loadAll(); }
  catch (e) {
    if (e instanceof ReadError && e.status === 401) { location.href = "/auth/login"; return; }
    main.replaceChildren(stateCard("refused", errorText(e)));
    return;
  }
  render();
}

addEventListener("hashchange", render);
boot();
