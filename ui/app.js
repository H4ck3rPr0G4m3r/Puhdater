// SPDX-FileCopyrightText: 2026 Nagy Péter Zalán (H4ck3r_pr0_g4m3r)
// SPDX-License-Identifier: LicenseRef-NPZ-SL-1.0

import { icons } from "./icons.js";
import { mockBackend } from "./mock.js";

const T = window.__TAURI__;
const backend = T
  ? {
      invoke: (cmd, args) => T.core.invoke(cmd, args),
      listen: (ev, fn) => T.event.listen(ev, fn),
    }
  : mockBackend(window.PUHDATER_DEMO || new URLSearchParams(location.search).get("demo") || "normal");

const $ = (id) => document.getElementById(id);
const el = (tag, cls, text) => {
  const n = document.createElement(tag);
  if (cls) n.className = cls;
  if (text != null) n.textContent = text;
  return n;
};
const icon = (name) => {
  const t = document.createElement("template");
  t.innerHTML = icons[name];
  return t.content.firstElementChild;
};

/** repo -> AppView from the backend */
let apps = new Map();
/** repo -> { busy, stage, received, total, msg: {kind, text, actions:[{label, fn, style}]} } */
const ops = new Map();
/** repo -> row element (kept across renders so expanded state and progress survive) */
const rows = new Map();
let refreshing = false;
let updatingAll = false;
let lastSnapshot = null;

// ---------------------------------------------------------------- helpers

function fmtSize(bytes) {
  if (!bytes) return "";
  const mb = bytes / (1024 * 1024);
  return mb >= 10 ? `${Math.round(mb)} MB` : `${mb.toFixed(1)} MB`;
}

function fmtDate(iso) {
  if (!iso) return "";
  return new Intl.DateTimeFormat(undefined, { day: "numeric", month: "short", year: "numeric" }).format(new Date(iso));
}

function fmtAgo(ms) {
  if (!ms) return "";
  const s = Math.max(0, (Date.now() - ms) / 1000);
  if (s < 90) return "a minute ago";
  if (s < 3600) return `${Math.round(s / 60)} minutes ago`;
  if (s < 5400) return "an hour ago";
  if (s < 86400) return `${Math.round(s / 3600)} hours ago`;
  const d = Math.round(s / 86400);
  return d === 1 ? "yesterday" : `${d} days ago`;
}

/** Release notes are Markdown; show the first few points as plain text. */
function noteLines(md) {
  return (md || "")
    .split(/\r?\n/)
    .filter((l) => !/^\s{0,3}#{1,6}\s/.test(l))
    .map((l) =>
      l
        .replace(/<[^>]+>/g, "")
        .replace(/!\[[^\]]*\]\([^)]*\)/g, "")
        .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
        .replace(/^\s{0,3}(#{1,6}|[-*+]|\d+\.)\s+/, "")
        .replace(/(\*\*|__|`)/g, "")
        .replace(/^>\s?/, "")
        .trim(),
    )
    .filter((l) => l && !/^[-=*_]{3,}$/.test(l) && !/^full changelog/i.test(l))
    .slice(0, 5);
}

function section(app) {
  if (app.status === "update") return "update";
  if (app.status === "available") return "more";
  return "installed";
}

// ---------------------------------------------------------------- rows

function buildRow(app) {
  const li = el("li", "row");
  li.dataset.repo = app.repo;
  const detailsId = `details-${app.repo}`;

  const main = el("div", "row-main");
  const toggle = el("button", "toggle");
  toggle.type = "button";
  toggle.setAttribute("aria-expanded", "false");
  toggle.setAttribute("aria-controls", detailsId);
  toggle.addEventListener("click", () => {
    const open = !li.classList.contains("open");
    li.classList.toggle("open", open);
    toggle.setAttribute("aria-expanded", String(open));
    details.inert = !open;
  });

  const iconSlot = el("span", "icon-slot");
  const names = el("span", "names");
  names.append(el("span", "name"), el("span", "meta"));
  toggle.append(iconSlot, names, icon("caret"));
  toggle.lastElementChild.classList.add("caret");

  const action = el("div", "action");
  main.append(toggle, action);

  const msg = el("div", "msg");
  msg.hidden = true;
  msg.setAttribute("role", "status");

  const bar = el("div", "bar");
  bar.append(el("i"));

  const details = el("div", "details");
  details.id = detailsId;
  details.inert = true; // collapsed content stays out of Tab order and screen readers
  const inner = el("div", "details-inner");
  inner.append(el("div", "details-body"));
  details.append(inner);

  li.append(main, msg, details, bar);
  return li;
}

function renderIcon(slot, app) {
  const src = app.isSelf ? "logo.svg" : app.iconUrl || "";
  if (slot.dataset.src === src && slot.firstChild) return;
  slot.dataset.src = src;
  slot.replaceChildren();
  const mono = () => {
    const m = el("span", "app-icon monogram", app.name.slice(0, 1).toUpperCase());
    m.setAttribute("aria-hidden", "true");
    return m;
  };
  if (!src) return slot.append(mono());
  const img = el("img", "app-icon");
  img.alt = "";
  img.decoding = "async";
  img.src = src;
  img.onerror = () => img.replaceWith(mono());
  slot.append(img);
}

function updateRow(li, app) {
  const op = ops.get(app.repo) || {};
  const where = section(app);
  renderIcon(li.querySelector(".icon-slot"), app);
  li.querySelector(".name").textContent = app.name;

  // meta line
  const meta = li.querySelector(".meta");
  meta.replaceChildren();
  if (where === "update") {
    meta.append(app.installed || "?", el("span", "arrow", "→"), el("span", "new", app.latest));
  } else if (where === "installed") {
    meta.textContent = app.isSelf ? `${app.installed} (this app)` : app.installed || "Installed";
  } else {
    meta.textContent = app.description || `Version ${app.latest}`;
  }

  // action
  const action = li.querySelector(".action");
  action.replaceChildren();
  if (op.busy) {
    const b = el("button", "btn", stageLabel(op));
    b.disabled = true;
    action.append(b);
  } else if (where === "update" || where === "more" || app.status === "unknown") {
    const [label, style, aria] =
      where === "update"
        ? ["Update", "primary", `Update ${app.name}`]
        : where === "more"
          ? ["Install", "tonal", `Install ${app.name}`]
          : ["Reinstall", "subtle", `Reinstall the latest ${app.name}`];
    const b = button(label, style, () => runInstall(app.repo, false), aria);
    if (selfQueued) {
      b.disabled = true;
      b.title = "Available after Puhdater restarts";
    }
    action.append(b);
  } else {
    const ok = el("span", "uptodate");
    ok.append(icon("check"), "Up to date");
    action.append(ok);
  }

  // progress bar
  li.classList.toggle("busy", !!op.busy && op.stage !== "queued");
  const bar = li.querySelector(".bar");
  const fill = bar.firstElementChild;
  const determinate = op.stage === "downloading" && op.total > 0;
  bar.classList.toggle("indeterminate", !!op.busy && !determinate);
  fill.style.transform = determinate ? `scaleX(${Math.min(1, op.received / op.total)})` : "";

  // message
  const msg = li.querySelector(".msg");
  const m = op.msg;
  msg.hidden = !m;
  msg.className = `msg${m && m.kind === "error" ? " error" : ""}`;
  msg.replaceChildren();
  if (m) {
    if (m.kind === "error") msg.append(icon("warning"));
    msg.append(el("span", null, m.text));
    for (const a of m.actions || []) msg.append(button(a.label, a.style || "subtle", a.fn));
  }

  // details
  const body = li.querySelector(".details-body");
  body.replaceChildren();
  if (app.description) body.append(el("p", "desc", app.description));
  const notes = noteLines(app.notes);
  if (notes.length) {
    body.append(el("p", "notes-title", `What's new in ${app.latest}`));
    const ul = el("ul", "notes");
    for (const n of notes) ul.append(el("li", null, n));
    body.append(ul);
  }
  const facts = [`Version ${app.latest}`, fmtDate(app.publishedAt), fmtSize(app.assetSize)].filter(Boolean);
  body.append(el("p", "facts", facts.join("  ·  ")));
  const links = el("div", "links");
  links.append(linkButton("View on GitHub", app.repoUrl), linkButton("Release page", app.releaseUrl));
  body.append(links);
}

function button(label, style, fn, ariaLabel) {
  const b = el("button", `btn ${style}`, label);
  b.type = "button";
  if (ariaLabel) b.setAttribute("aria-label", ariaLabel);
  b.addEventListener("click", (e) => {
    e.stopPropagation();
    fn();
  });
  return b;
}

function linkButton(label, href) {
  const b = el("button", "link", label);
  b.type = "button";
  b.append(icon("external"));
  b.addEventListener("click", () => backend.invoke("open_link", { url: href }));
  return b;
}

function stageLabel(op) {
  switch (op.stage) {
    case "downloading":
      return op.total ? `${Math.floor((op.received / op.total) * 100)}%` : "Downloading";
    case "verifying":
      return "Checking";
    case "closing":
      return "Closing app";
    case "installing":
      return "Installing";
    case "queued":
      return "Waiting";
    default:
      return "Starting";
  }
}

// ---------------------------------------------------------------- render

function render() {
  const lists = { update: $("list-update"), installed: $("list-installed"), more: $("list-more") };
  const order = [...apps.values()].sort((a, b) => {
    // Puhdater itself sits last in its section; everything else alphabetical.
    if (a.isSelf !== b.isSelf) return a.isSelf ? 1 : -1;
    return a.name.localeCompare(b.name);
  });

  // FLIP: remember where rows were, so moves between sections animate.
  const before = new Map();
  for (const [repo, li] of rows) if (li.isConnected) before.set(repo, li.getBoundingClientRect());

  const seen = new Set();
  for (const app of order) {
    seen.add(app.repo);
    let li = rows.get(app.repo);
    const fresh = !li;
    if (fresh) {
      li = buildRow(app);
      rows.set(app.repo, li);
    }
    updateRow(li, app);
    lists[section(app)].append(li);
    if (fresh && lastSnapshot) li.classList.add("enter");
  }
  for (const [repo, li] of rows) {
    if (!seen.has(repo)) {
      li.remove();
      rows.delete(repo);
    }
  }

  const reduce = matchMedia("(prefers-reduced-motion: reduce)").matches;
  if (!reduce) {
    for (const [repo, li] of rows) {
      const old = before.get(repo);
      if (!old) continue;
      const now = li.getBoundingClientRect();
      const dy = old.top - now.top;
      if (Math.abs(dy) > 1) {
        li.animate([{ transform: `translateY(${dy}px)` }, { transform: "none" }], {
          duration: 260,
          easing: "cubic-bezier(0.2, 0, 0, 1)",
        });
      }
    }
  }

  const counts = { update: 0, installed: 0, more: 0 };
  for (const a of apps.values()) counts[section(a)]++;
  $("sec-update").hidden = counts.update === 0;
  $("sec-installed").hidden = counts.installed === 0;
  $("sec-more").hidden = counts.more === 0;
  $("count-update").textContent = counts.update;

  const busyAny = [...ops.values()].some((o) => o.busy);
  const ua = $("update-all");
  ua.hidden = counts.update < 2 && !updatingAll;
  ua.disabled = busyAny;
  $("refresh").disabled = refreshing || busyAny;
  ua.textContent = updatingAll ? "Updating" : "Update all";

  renderSummary(counts);
}

function renderSummary(counts) {
  const s = $("summary");
  const n = apps.size;
  if (refreshing && n === 0) s.textContent = "Looking for apps";
  else if (n === 0) s.textContent = lastSnapshot?.error ? "Nothing to show yet" : "No apps found";
  else if (counts.update === 1) s.textContent = "1 update available";
  else if (counts.update > 1) s.textContent = `${counts.update} updates available`;
  else if (counts.installed > 0) s.textContent = refreshing ? "Checking for updates" : "Everything is up to date";
  else s.textContent = `${n} apps available`;
}

function applySnapshot(snap, { fromCache }) {
  if (!snap) return;
  // A failed refresh never wipes a list we already have: keep it, and the
  // notice explains why it may be out of date.
  const failedRefresh = !fromCache && snap.error;
  if (snap.apps.length || (!fromCache && !(failedRefresh && apps.size))) {
    apps = new Map(snap.apps.map((a) => [a.repo, a]));
  }
  if (!fromCache) lastSnapshot = snap;
  const haveApps = apps.size > 0;
  $("sec-skeleton").hidden = haveApps || (!refreshing && !!snap.error) || (!fromCache && !refreshing);
  $("sec-error").hidden = haveApps || fromCache;
  if (!fromCache && !haveApps) {
    const rate = snap.problem === "rateLimited";
    const [title, text, retry] = !snap.error
      ? ["No apps yet", "When H4ck3rPr0G4m3r publishes a Windows app on GitHub, it shows up here.", "Check again"]
      : rate
        ? ["GitHub needs a short break", "GitHub limits how often apps can check for updates without an account. Try again in a few minutes.", "Try again"]
        : ["Can't reach GitHub", "Puhdater looks up apps on GitHub, so it needs an internet connection the first time. Check your connection and try again.", "Try again"];
    $("error-title").textContent = title;
    $("error-text").textContent = text;
    $("error-retry").textContent = retry;
    $("error-icon").replaceChildren(icon(snap.error ? "warning" : "down"));
  }
  renderNotice(snap, fromCache);
  render();
}

function renderNotice(snap, fromCache) {
  const n = $("notice");
  if (fromCache || !(snap.problem || snap.error) || apps.size === 0) {
    n.hidden = true;
    return;
  }
  const when = snap.checkedAt ? ` from ${fmtAgo(snap.checkedAt)}` : "";
  const text =
    snap.problem === "rateLimited"
      ? `GitHub is limiting requests right now. Showing results${when}.`
      : `Can't reach GitHub. Showing results${when}.`;
  n.replaceChildren(icon("warning"), el("span", null, text));
  n.hidden = false;
}

// ---------------------------------------------------------------- actions

async function refresh() {
  if (refreshing || [...ops.values()].some((o) => o.busy)) return;
  refreshing = true;
  const btn = $("refresh");
  btn.classList.add("spinning");
  btn.disabled = true;
  render();
  let snap;
  try {
    snap = await backend.invoke("refresh");
  } catch (e) {
    snap = { apps: [], error: String(e), problem: "offline" };
  }
  refreshing = false;
  btn.classList.remove("spinning");
  btn.disabled = false;
  applySnapshot(snap, { fromCache: false });
}

function setOp(repo, patch) {
  const cur = ops.get(repo) || {};
  ops.set(repo, { ...cur, ...patch });
  const li = rows.get(repo);
  const app = apps.get(repo);
  if (li && app) updateRow(li, app);
}

/** Installers never run side by side: every install waits its turn. */
let queue = Promise.resolve();
/** Once Puhdater's own update is queued nothing else may join: it restarts the app. */
let selfQueued = false;

function runInstall(repo, closeFirst) {
  const app = apps.get(repo);
  if (!app || ops.get(repo)?.busy || selfQueued) return Promise.resolve("busy");
  if (app.isSelf) selfQueued = true;
  setOp(repo, { busy: true, stage: "queued", received: 0, total: app.assetSize, msg: null });
  render();
  const job = queue.then(() => doInstall(repo, closeFirst));
  queue = job.catch(() => {});
  return job;
}

async function doInstall(repo, closeFirst) {
  let result = "error";
  try {
    result = await installNow(repo, closeFirst);
    return result;
  } finally {
    // Whatever happened, this row is no longer busy (unless Puhdater is restarting).
    if (result !== "restarting") {
      const op = ops.get(repo);
      if (op?.busy) ops.set(repo, { busy: false, msg: op.msg || null });
      if (apps.get(repo)?.isSelf) selfQueued = false;
      render();
    }
  }
}

async function installNow(repo, closeFirst) {
  const app = apps.get(repo);
  if (!app) return "gone"; // disappeared from the list while it waited
  setOp(repo, { busy: true, stage: "starting" });
  let res;
  try {
    res = await backend.invoke("install", { repo, closeFirst });
  } catch (e) {
    res = { result: "error", message: String(e) };
  }
  if (res.app) apps.set(repo, res.app);
  const name = app.name;
  const retry = { label: "Try again", fn: () => runInstall(repo, closeFirst) };
  let msg = null;
  switch (res.result) {
    case "done":
      msg = null;
      break;
    case "running":
      msg = {
        kind: "info",
        text: `${name} is open. It needs to close to update.`,
        actions: [{ label: "Close and update", style: "primary", fn: () => runInstall(repo, true) }],
      };
      break;
    case "cancelled":
      msg = { kind: "info", text: "The installer was cancelled.", actions: [retry] };
      break;
    case "unchanged":
      msg = { kind: "info", text: "The installer closed without updating.", actions: [retry] };
      break;
    case "cantWrite":
      msg = {
        kind: "error",
        text: "Can't update here. Move Puhdater to a folder you own, like Downloads, or get the new version from GitHub.",
        actions: [{ label: "Open release page", fn: () => backend.invoke("open_link", { url: app.releaseUrl }) }],
      };
      break;
    case "restarting":
      setOp(repo, { busy: true, stage: "installing" });
      return "restarting";
    default:
      msg = { kind: "error", text: res.message || "Something went wrong.", actions: [retry] };
  }
  ops.set(repo, { busy: false, msg });
  render();
  return res.result;
}

async function updateAll() {
  if (updatingAll) return;
  updatingAll = true;
  render();
  try {
    const todo = [...apps.values()]
      .filter((a) => a.status === "update")
      .sort((a, b) => (a.isSelf === b.isSelf ? a.name.localeCompare(b.name) : a.isSelf ? 1 : -1));
    // Puhdater restarts itself, so it is queued last.
    const results = await Promise.all(todo.map((a) => runInstall(a.repo, false)));
    if (results.includes("restarting")) return;
  } finally {
    updatingAll = false;
    render();
  }
}

// ---------------------------------------------------------------- start

async function start() {
  $("refresh").append(icon("refresh"));
  $("refresh").addEventListener("click", refresh);
  $("error-retry").addEventListener("click", refresh);
  $("update-all").addEventListener("click", updateAll);
  document.querySelector(".foot .link").addEventListener("click", (e) =>
    backend.invoke("open_link", { url: e.currentTarget.dataset.href }),
  );
  $("own-version").textContent = `Puhdater ${window.PUHDATER_VERSION || ""}`.trim();
  document.addEventListener("keydown", (e) => {
    if (e.key === "F5" || (e.ctrlKey && e.key.toLowerCase() === "r")) {
      e.preventDefault();
      refresh();
    }
  });

  await backend.listen("progress", (ev) => {
    const p = ev.payload;
    setOp(p.repo, { busy: true, stage: p.stage, received: p.received, total: p.total });
  });

  // 1. Whatever we knew last time, instantly.
  refreshing = true;
  try {
    applySnapshot(await backend.invoke("cached"), { fromCache: true });
  } catch {
    /* first run: nothing cached */
  }
  render();

  // 2. Show the window only after the first paint: no blank white flash.
  requestAnimationFrame(() => requestAnimationFrame(() => backend.invoke("show").catch(() => {})));

  // 3. Then ask GitHub.
  refreshing = false;
  refresh();
}

start();
