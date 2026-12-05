// Painel rápido (Ctrl+Alt+H): busca, tocando agora, fila, playlists e
// recentes, por cima de tudo. Quem toca a música é a janela principal: daqui
// só saem comandos ("hp-control") e chegam estados ("hp-now", "hp-launcher-*").

const T = window.__TAURI__;
const $ = (s) => document.querySelector(s);
const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);

// ---------- ponte: Tauri no app; postMessage com a janela de fora no demo ----------
const bus = (() => {
  if (T) {
    return {
      on: (ev, cb) => T.event.listen(ev, (e) => cb(e.payload)),
      send: (payload) => T.event.emit("hp-control", payload),
      invoke: (cmd, args) => T.core.invoke(cmd, args),
      hide: () => T.window.getCurrentWindow().hide(),
    };
  }
  const handlers = {};
  let n = 0;
  const waits = new Map();
  addEventListener("message", (e) => {
    const d = e.data || {};
    if (d.__hp) (handlers[d.__hp] || []).forEach((cb) => cb(d.payload));
    if (d.__hpReply && waits.has(d.__hpReply)) {
      const [ok, ko] = waits.get(d.__hpReply);
      waits.delete(d.__hpReply);
      d.error ? ko(d.error) : ok(d.result);
    }
  });
  return {
    on: (ev, cb) => (handlers[ev] ||= []).push(cb),
    send: (payload) => parent.postMessage({ __hpEmit: "hp-control", payload }, "*"),
    invoke: (cmd, args) => new Promise((ok, ko) => {
      const id = ++n;
      waits.set(id, [ok, ko]);
      parent.postMessage({ __hpInvoke: id, cmd, args }, "*");
    }),
    hide: () => parent.postMessage({ __hpEmit: "launcher-hide-demo" }, "*"),
  };
})();

// ---------- estado ----------
let now = { title: "", artist: "", playing: false, positionMs: 0, durationMs: 0, at: Date.now() };
let state = { queue: [], playlists: [], recents: [], service: "ytmusic" };
let service = "ytmusic";
let query = "";
let results = null; // null = sem busca; [] = nada achado
let searching = false;
let openPl = null; // { id, name, tracks } — playlist aberta no painel
let items = []; // o que está na lista, na ordem (pra navegar com as setas)
let sel = 0;
const cache = new Map();

const SVC = { ytmusic: "YouTube", soundcloud: "SoundCloud" };

function setNow(n) {
  if (!n) return;
  if (n.cover !== undefined) {
    const img = $("#nowCover");
    if (n.cover) img.src = n.cover;
    else img.removeAttribute("src");
  }
  if (n.accent) document.documentElement.style.setProperty("--accent", n.accent);
  now = { ...now, ...n, at: Date.now() };
  $("#nowTitle").textContent = now.title || "Nada tocando";
  $("#nowArtist").textContent = now.title ? now.artist || "" : "Busque algo pra tocar";
  document.body.classList.toggle("playing", !!now.playing);
}

// barra de progresso: só enquanto o painel está aberto, 4x por segundo
setInterval(() => {
  if (document.hidden) return;
  const pos = now.playing ? now.positionMs + (Date.now() - now.at) : now.positionMs;
  const pct = now.durationMs > 0 ? Math.min(1, pos / now.durationMs) : 0;
  $("#nowFill").style.transform = `scaleX(${pct.toFixed(3)})`;
}, 250);

// ---------- lista ----------
const row = (it, i, extra = "") => `
  <div class="item${i === sel ? " sel" : ""}" data-i="${i}" role="option">
    <span class="cv">${it.cover ? `<img src="${esc(it.cover)}" alt="" loading="lazy" draggable="false">` : `<i>${it.icon || "♪"}</i>`}</span>
    <span class="tx"><b>${it.tag ? `<em class="tag tag-${esc(it.tag.toLowerCase())}">${esc(it.tag)}</em>` : ""}${esc(it.title)}</b><small>${esc(it.sub || "")}</small></span>
    ${extra}
  </div>`;

function render() {
  items = [];
  let html = "";
  const section = (title, list, hint = "") => {
    if (!list.length) return;
    html += `<div class="sec">${esc(title)}${hint ? `<span>${esc(hint)}</span>` : ""}</div>`;
    for (const it of list) {
      html += row(it, items.length, it.kind === "playlist" ? `<span class="go" title="Abrir (→)">›</span>` : "");
      items.push(it);
    }
  };
  if (openPl) {
    html += `<div class="crumb"><button data-back>‹ Voltar</button><b>${esc(openPl.name)}</b><button data-plplay>▶ Tocar tudo</button><button data-plshuf>⤨ Aleatório</button></div>`;
    section(`${openPl.tracks.length} músicas`, openPl.tracks.map((t, i) => ({ kind: "pltrack", i, title: t.title, sub: t.artist, cover: t.cover, tag: t.tag, track: t })));
    if (!openPl.tracks.length) html += `<div class="empty">Playlist vazia.</div>`;
  } else if (query) {
    if (searching && !results) html += `<div class="empty">Buscando…</div>`;
    else if (results && !results.length) html += `<div class="empty">Nada encontrado pra “${esc(query)}”.</div>`;
    else section(`Resultados · ${SVC[service]}`, (results || []).map((t, i) => ({ kind: "result", i, title: t.title, sub: t.artist, cover: t.cover, tag: t.tag, track: t })));
  } else {
    section("A seguir", state.queue.slice(0, 6).map((t, i) => ({ kind: "queue", i, title: t.title, sub: t.artist, cover: t.cover, tag: t.tag, track: t })), state.queue.length > 6 ? `+${state.queue.length - 6}` : "");
    section("Playlists", state.playlists.map((p) => ({ kind: "playlist", id: p.id, title: p.name, sub: `${p.count} músicas`, cover: p.cover, icon: "☰" })));
    section("Recentes", state.recents.slice(0, 8).map((h) => ({ kind: "recent", key: h.key, title: h.title, sub: h.artist, cover: h.cover })));
    if (!items.length) html += `<div class="empty">Digite pra buscar. A fila, as playlists e o que você ouviu aparecem aqui.</div>`;
  }
  sel = Math.min(sel, Math.max(0, items.length - 1));
  $("#list").innerHTML = html;
  scrollSel();
}

function scrollSel() {
  const el = $(`#list .item[data-i="${sel}"]`);
  $$sel(el);
  el?.scrollIntoView({ block: "nearest" });
}
function $$sel(el) {
  document.querySelectorAll("#list .item.sel").forEach((x) => x !== el && x.classList.remove("sel"));
  el?.classList.add("sel");
}

// ---------- ações ----------
function act(it, how = "play") {
  if (!it) return;
  const t = it.track;
  if (how !== "play" && t?.url) {
    // Shift+Enter: fila · Ctrl+Enter: tocar a seguir
    bus.send({ action: how === "next" ? "playnext" : "queue", track: { ...t, service: t.service || service } });
    flash(how === "next" ? "Vai tocar a seguir" : "Adicionada à fila");
    return;
  }
  switch (it.kind) {
    case "result":
      bus.send({ action: "launcher-play-list", tracks: results, index: it.i, service });
      break;
    case "queue":
      bus.send({ action: "launcher-jump", index: it.i });
      break;
    case "recent":
      bus.send({ action: "launcher-play-recent", key: it.key });
      break;
    case "playlist":
      bus.send({ action: "launcher-play-playlist", id: it.id });
      break;
    case "pltrack":
      bus.send({ action: "launcher-play-playlist", id: openPl.id, index: it.i });
      break;
  }
  flash("Tocando");
}

let flashT = 0;
function flash(text) {
  const f = $("#flash") || Object.assign(document.createElement("div"), { id: "flash" });
  if (!f.parentNode) $("#panel").appendChild(f);
  f.textContent = text;
  f.classList.add("on");
  clearTimeout(flashT);
  flashT = setTimeout(() => f.classList.remove("on"), 1100);
}

function openPlaylist(id) {
  bus.send({ action: "launcher-playlist", id });
}

// ---------- busca ----------
let searchT = 0, searchSeq = 0;
function search() {
  clearTimeout(searchT);
  const q = query.trim();
  if (!q) {
    results = null;
    searching = false;
    sel = 0;
    return render();
  }
  const key = `${service}|${q.toLowerCase()}`;
  if (cache.has(key)) {
    results = cache.get(key);
    sel = 0;
    return render();
  }
  searching = true;
  results = null;
  render();
  searchT = setTimeout(async () => {
    const my = ++searchSeq;
    try {
      const r = await bus.invoke("search_music", { service, query: q });
      const list = (r?.tracks || []).slice(0, 25);
      cache.set(key, list);
      if (my !== searchSeq) return;
      results = list;
    } catch {
      if (my !== searchSeq) return;
      results = [];
    }
    searching = false;
    sel = 0;
    render();
  }, 220);
}

$("#q").addEventListener("input", (e) => {
  query = e.target.value;
  openPl = null;
  search();
});

$("#svc").addEventListener("click", () => toggleService());
function toggleService() {
  service = service === "ytmusic" ? "soundcloud" : "ytmusic";
  $("#svc").textContent = SVC[service];
  if (query) search();
  $("#q").focus();
}

addEventListener("keydown", (e) => {
  if (e.key === "Escape") {
    e.preventDefault();
    if (openPl) {
      openPl = null;
      return render();
    }
    if (query) {
      $("#q").value = query = "";
      return search();
    }
    return bus.hide();
  }
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    e.preventDefault();
    if (!items.length) return;
    sel = (sel + (e.key === "ArrowDown" ? 1 : -1) + items.length) % items.length;
    return scrollSel();
  }
  if (e.key === "Tab") {
    e.preventDefault();
    return toggleService();
  }
  if (e.key === "ArrowRight" && items[sel]?.kind === "playlist" && !$("#q").value) {
    e.preventDefault();
    return openPlaylist(items[sel].id);
  }
  if (e.key === "ArrowLeft" && openPl && !$("#q").value) {
    e.preventDefault();
    openPl = null;
    return render();
  }
  if (e.key === "Enter") {
    e.preventDefault();
    act(items[sel], e.shiftKey ? "queue" : e.ctrlKey ? "next" : "play");
  }
});

$("#list").addEventListener("click", (e) => {
  if (e.target.closest("[data-back]")) {
    openPl = null;
    return render();
  }
  if (e.target.closest("[data-plplay]")) return bus.send({ action: "launcher-play-playlist", id: openPl.id });
  if (e.target.closest("[data-plshuf]")) return bus.send({ action: "launcher-play-playlist", id: openPl.id, shuffle: true });
  const el = e.target.closest(".item");
  if (!el) return;
  const it = items[+el.dataset.i];
  sel = +el.dataset.i;
  $$sel(el);
  if (e.target.closest(".go")) return openPlaylist(it.id);
  act(it, e.shiftKey ? "queue" : "play");
});
$("#list").addEventListener("mousemove", (e) => {
  const el = e.target.closest(".item");
  if (el && +el.dataset.i !== sel) {
    sel = +el.dataset.i;
    $$sel(el);
  }
});

document.querySelector(".now-ctrl").addEventListener("click", (e) => {
  const b = e.target.closest("[data-c]");
  if (b) bus.send({ action: b.dataset.c });
});

// ---------- estados vindos da janela principal ----------
bus.on("hp-now", setNow);
bus.on("hp-launcher-state", (s) => {
  state = { ...state, ...s };
  if (!query && !openPl) render();
  if (s.service && !query) {
    service = s.service in SVC ? s.service : "ytmusic";
    $("#svc").textContent = SVC[service];
  }
});
bus.on("hp-launcher-playlist", (p) => {
  openPl = p;
  sel = 0;
  render();
});
function opened() {
  $("#q").focus();
  $("#q").select();
  bus.send({ action: "launcher-hello" });
}
bus.on("launcher-open", opened);
addEventListener("focus", () => $("#q").focus());

render();
opened();
