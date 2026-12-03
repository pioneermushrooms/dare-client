// The browser client's page for any SubSpace zone. Everything zone-specific is in config.json
// beside this file: the zone, the gateway that carries the game's packets to it, and the page's
// wording. The game itself is pkg/ (from web/build-client.sh); transport.mjs is its WebTransport link.
import { setupProblem } from "./setup.mjs";

const here = (path) => new URL(path, import.meta.url);
const $ = (id) => document.getElementById(id);
const entry = $("entry");
const form = $("login");
const button = $("start");
const label = $("start-label");
const status = $("status");

function say(text, isError = false) {
  status.textContent = text;
  status.classList.toggle("error", isError);
}

// ---- the page's settings --------------------------------------------------------------------
const config = await fetch(here("config.json"), { cache: "no-cache" })
  .then((r) => (r.ok ? r.json() : Promise.reject(new Error(`config.json: ${r.status}`))))
  .catch((error) => { say(`This page isn't set up yet (${error.message}).`, true); throw error; });
const zoneName = String(config.name || "SubSpace");
document.title = `Play ${zoneName}`;
$("zone-name").textContent = zoneName;
if (config.blurb) $("zone-blurb").textContent = config.blurb;
const links = config.links ?? {};
const linkLine = $("links");
for (const [key, text] of [["website", `${zoneName} website`], ["register", "Make an account"], ["forgot", "Forgot your password?"]]) {
  if (!links[key]) continue;
  const a = document.createElement("a");
  a.href = links[key];
  a.textContent = text;
  a.target = "_blank";
  a.rel = "noopener";
  if (linkLine.childNodes.length) linkLine.append(" · ");
  linkLine.append(a);
}
const STORE = `subspace-web.${String(config.zone ?? "").toLowerCase()}.`; // per zone, if one origin hosts several

// The exact source of this build, for the footer (build.json comes from build-client.sh).
const build = await fetch(here("build.json"), { cache: "no-cache" }).then((r) => (r.ok ? r.json() : {})).catch(() => ({}));
if (build.source) $("source").href = build.source;

// ---- the game's link to the zone (WebTransport to the gateway) --------------------------------
let connectZone = null;
globalThis.openDareGateway = () => {
  const queue = [];
  const unsent = []; // what the game sends before the link is open (its first connect packet)
  let link;
  let closed = false;
  const bridge = {
    serverIp: 0,
    boundPort: 0,
    error: undefined,
    receive: () => queue.shift(),
    send: (packet) => {
      if (link) link.send(packet);
      else if (!closed && unsent.length < 16) unsent.push(packet.slice());
    },
    close() {
      closed = true;
      queue.length = 0;
      link?.close();
    },
  };
  const failed = (error) => {
    if (!closed) bridge.error = error?.message ?? String(error ?? "The gateway disconnected.");
  };
  const onPacket = (packet) => {
    if (!closed && queue.length < 256) queue.push(packet);
  };
  connectZone(config.gateway, onPacket, failed, { certHash: config.certHash || undefined })
    .then((connected) => {
      if (closed) return connected.close();
      link = connected;
      bridge.serverIp = link.serverIp;
      bridge.boundPort = link.boundPort;
      for (const packet of unsent.splice(0)) link.send(packet);
    })
    .catch((error) => failed(new Error(`Couldn't reach the zone's gateway (${error?.message ?? error}).`)));
  return bridge;
};

// ---- hooks the game calls (all optional) ------------------------------------------------------
// No arena list from this page: the game's own ?arena list works in the zone.
globalThis.foundationArenas = () => null;
globalThis.foundationStartArena = () => $("arena").value.trim() || undefined;
// Leaving the zone (Exit, or a lost connection) comes back to this page, with why.
const LEFT_KEY = `${STORE}left`;
globalThis.foundationLeaveZone = (reason) => {
  try { sessionStorage.setItem(LEFT_KEY, reason ? String(reason) : ""); } catch {}
  location.reload();
};
// The game's account dialogs link to these, when the zone has them.
const PAGE_LINKS = { "/account/signup": links.register, "/account/forgot": links.forgot, "/build.html": links.website };
globalThis.openFoundationPage = (path) => {
  if (PAGE_LINKS[path]) window.open(PAGE_LINKS[path], "_blank", "noopener");
};

// The game's settings (zoom, HUD, keys, sound...), kept per pilot in this browser.
const settingsKey = (name) => `${STORE}settings.${name.toLowerCase()}`;
function localSettings(name) {
  try { return localStorage.getItem(settingsKey(name)) ?? ""; } catch { return ""; }
}
function keepSettings(name) {
  globalThis.dareSaveSettings = (text) => {
    try { localStorage.setItem(settingsKey(name), String(text)); return true; } catch { return false; }
  };
}

// The zone's maps, LVZ and news, kept in IndexedDB so a return visit needn't download them again.
const CACHE_DB = `${STORE}files`;
function cacheDb() {
  return new Promise((resolve, reject) => {
    const open = indexedDB.open(CACHE_DB, 1);
    open.onupgradeneeded = () => open.result.createObjectStore("files");
    open.onsuccess = () => resolve(open.result);
    open.onerror = () => reject(open.error);
  });
}
async function cachedFiles() {
  const read = (async () => {
    try {
      const db = await cacheDb();
      const files = await new Promise((resolve, reject) => {
        const store = db.transaction("files").objectStore("files");
        const keys = store.getAllKeys();
        const values = store.getAll();
        values.onsuccess = () => resolve(keys.result.map((key, i) => [key, values.result[i]]));
        values.onerror = () => reject(values.error);
      });
      db.close();
      return files;
    } catch {
      return [];
    }
  })();
  // (storage that is slow, blocked or broken just means downloading)
  return Promise.race([read, new Promise((resolve) => setTimeout(() => resolve([]), 2000))]);
}
globalThis.dareCacheSave = (name, data) => {
  const bytes = data.slice(); // a copy: the game's memory may move
  void cacheDb().then((db) => {
    const tx = db.transaction("files", "readwrite");
    tx.objectStore("files").put(bytes, String(name));
    tx.oncomplete = tx.onerror = () => db.close();
  }).catch(() => {});
};

// ---- the download ---------------------------------------------------------------------------
async function missingFeature() {
  if (typeof WebTransport === "undefined" || !navigator.gpu) {
    return "This browser can't run the game yet. Use a recent desktop Chrome or Edge.";
  }
  const adapter = await navigator.gpu.requestAdapter().catch(() => null);
  if (!adapter) return "Graphics acceleration (WebGPU) is off or unavailable in this browser.";
  return null;
}

let game = null;
let loading = null;
function progress(value) {
  button.style.setProperty("--p", `${value}%`);
  label.textContent = value < 100 ? `Loading ${value}%` : "Enter";
}
async function download() {
  const response = await fetch(here("pkg/oss_client_bg.wasm"));
  if (!response.ok || !response.body) throw new Error(`The game download failed (${response.status}).`);
  const total = build.wasmBytes ?? 0; // uncompressed: the response's own length may be compressed
  let received = 0;
  const counted = response.body.pipeThrough(new TransformStream({
    transform(chunk, controller) {
      received += chunk.length;
      if (total > 0) progress(Math.min(99, Math.floor((received / total) * 100)));
      controller.enqueue(chunk);
    },
  }));
  return WebAssembly.compileStreaming(new Response(counted, { headers: { "Content-Type": "application/wasm" } }));
}
function loadGame() {
  loading ??= (async () => {
    const [glue, transport, module, files] = await Promise.all([
      import(here("pkg/oss_client.js")), import(here("transport.mjs")), download(), cachedFiles(),
    ]);
    connectZone = transport.connectZone;
    await glue.default({ module_or_path: module });
    game = glue;
    game.configure_zone(String(config.zone ?? ""), String(config.security ?? ""), String(config.checksum ?? ""));
    game.use_page_cache();
    for (const [name, data] of files) game.preload_cached_file(name, data);
    progress(100);
  })();
  loading.catch(() => { loading = null; });
  return loading;
}

// The sounds come after the game has started (pkg/sounds.pack: a 1-byte name length, the name,
// a 4-byte little-endian size, the file; repeated).
let sounds = null;
async function loadSounds() {
  try {
    const response = await fetch(here("pkg/sounds.pack"), { priority: "low" });
    if (!response.ok) throw new Error(`sounds: ${response.status}`);
    const pack = new Uint8Array(await response.arrayBuffer());
    const view = new DataView(pack.buffer);
    const names = new TextDecoder();
    let at = 0;
    while (at < pack.length) {
      const length = pack[at];
      const name = names.decode(pack.subarray(at + 1, at + 1 + length));
      at += 1 + length;
      const size = view.getUint32(at, true);
      at += 4;
      game.provide_asset(name, pack.subarray(at, at + size));
      at += size;
    }
  } catch (error) {
    console.warn(`sounds: ${error?.message ?? error}`);
  } finally {
    game.assets_provided();
  }
}

// ---- Enter ----------------------------------------------------------------------------------
const NAME_KEY = `${STORE}name`;
try { $("name").value = localStorage.getItem(NAME_KEY) ?? ""; } catch {}
$("arena").value = new URLSearchParams(location.search).get("arena") ?? config.arena ?? "";

form.addEventListener("submit", async (event) => {
  event.preventDefault();
  const name = $("name").value.trim();
  if (!name) return;
  button.disabled = true;
  say("");
  try {
    await loadGame();
    try { localStorage.setItem(NAME_KEY, name); } catch {}
    entry.hidden = true;
    document.body.classList.add("playing");
    new MutationObserver((_, observer) => {
      const canvas = document.querySelector("body > canvas");
      if (canvas) { canvas.tabIndex = 0; canvas.focus(); observer.disconnect(); }
    }).observe(document.body, { childList: true });
    const stage = globalThis.dareLoadingStage;
    globalThis.dareLoadingStage = (step, ...rest) => {
      if (step === "playing") sounds ??= loadSounds();
      return stage?.(step, ...rest);
    };
    setTimeout(() => { sounds ??= loadSounds(); }, 30000); // (a game that never says)
    startReport(name);
    keepSettings(name);
    const password = $("password").value;
    $("password").value = "";
    game.start_dare_in(name, password, $("arena").value.trim(), "", localSettings(name));
  } catch (error) {
    entry.hidden = false;
    document.body.classList.remove("playing");
    say(error?.message ?? String(error), true);
    button.disabled = false;
  }
});

// ---- the game's log, optionally sent to the zone's staff (config.logUrl) ----------------------
// What the game writes to the console (connecting, its "perf:" figures every ten seconds,
// errors) goes to logUrl every 30 s and when the page closes. The game writes no chat, keys or
// passwords there. Off unless logUrl is set.
const report = { id: "", pilot: "", seq: 0, started: 0, lines: [], dropped: 0 };
if (config.logUrl) {
  for (const level of ["info", "warn", "error"]) {
    const original = console[level].bind(console);
    console[level] = (...args) => { note(level, args); original(...args); };
  }
  addEventListener("pagehide", () => sendReport(true));
}
function note(level, args) {
  if (!report.started) return;
  if (report.lines.length >= 400) { report.dropped++; return; }
  const text = args.map((a) => (typeof a === "string" ? a : a?.message ?? String(a))).join(" ");
  report.lines.push([Math.round(performance.now() - report.started), level, text.slice(0, 2000)]);
}
function sendReport(closing) {
  if (!config.logUrl || !report.started || (!report.lines.length && !closing)) return;
  const body = JSON.stringify({
    id: report.id, seq: report.seq++, version: build.client ?? "", pilot: report.pilot, arena: $("arena").value.trim(),
    seconds: Math.round((performance.now() - report.started) / 1000), closing,
    ua: navigator.userAgent, screen: `${screen.width}x${screen.height}@${devicePixelRatio}`,
    lines: report.lines, dropped: report.dropped,
  });
  report.lines = [];
  report.dropped = 0;
  const blob = new Blob([body], { type: "application/json" });
  if (closing && navigator.sendBeacon?.(config.logUrl, blob)) return;
  fetch(config.logUrl, { method: "POST", body: blob, keepalive: true }).catch(() => {});
}
function startReport(pilot) {
  if (!config.logUrl) return;
  report.id = crypto.randomUUID?.() ?? `${Date.now()}-${Math.random().toString(36).slice(2)}`;
  report.pilot = pilot;
  report.started = performance.now();
  setInterval(() => sendReport(false), 30000);
}

// ---- start ----------------------------------------------------------------------------------
try {
  const left = sessionStorage.getItem(LEFT_KEY);
  if (left !== null) {
    sessionStorage.removeItem(LEFT_KEY);
    if (left) say(left, true);
  }
} catch {}
const missing = setupProblem(config) || (await missingFeature());
if (missing) {
  say(missing, true);
} else {
  button.disabled = false;
  // Get the game ready while the pilot types (a failure here is retried on Enter).
  setTimeout(() => loadGame().catch(() => {}), 0);
}
