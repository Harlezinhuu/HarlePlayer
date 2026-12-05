// HUD Cosmos: o wallpaper animado inteiro à mostra, a capa vira um planeta em
// preto e branco com o espectro do som em volta, a letra aparece palavra por
// palavra à esquerda e a fila fica num arco em volta de um disco no canto.
// Feita pra ser leve: nada de vidro desfocado; só um canvas pequeno se mexe.

/** Palavras "pequenas" que ficam menores na letra (como tipografia de clipe). */
const SMALL = new Set(
  "a an the of in on to at by for my your our his her its is am are was be and or but so as i me we you it de da do das dos o os as e em no na nos nas um uma que pra pro por com se te me eu tu ele ela".split(" "),
);

export function isSmallWord(w) {
  return SMALL.has(w.toLowerCase().replace(/[^\p{L}']/gu, ""));
}

/**
 * Quando cada palavra da linha aparece: espalha pelo tempo da linha (75% dele,
 * no máximo 4,5 s), proporcional ao tamanho da palavra.
 */
export function wordTimes(words, start, end) {
  const span = Math.min(4500, Math.max(400, (end - start) * 0.75));
  const total = words.reduce((s, w) => s + w.length + 2, 0) || 1;
  let acc = 0;
  return words.map((w) => {
    const t = start + (acc / total) * span;
    acc += w.length + 2;
    return t;
  });
}

/** `app` = o que esta parte usa do resto do app (ver app.js). */
export function initCosmos(app) {
  const { $, api, esc, IS_WALLPAPER } = app;
  const root = $("#cosmos");
  const canvas = $("#cosCanvas");
  const ctx = canvas.getContext("2d");
  const lyr = $("#cosLyrics");
  let on = false;
  let spectrum = null, spectrumAt = 0;
  const smooth = new Float32Array(64);
  let size = 0;
  let lineIdx = -2, lineKey = null, wordEls = [], times = [];

  api.listen("audio-spectrum", (sp) => {
    spectrum = sp;
    spectrumAt = performance.now();
  });

  function setOn(v) {
    if (on === v) return;
    on = v;
    root.hidden = !v;
    // sem o planeta (camada por cima do wallpaper) ninguém precisa do espectro
    if (!app.noSpectrum) api.invoke("visualizer_spectrum", { on: v }).catch(() => {});
    if (v) {
      resize();
      lineIdx = -2;
      lineKey = null;
    }
  }

  function resize() {
    const box = canvas.getBoundingClientRect();
    const dpr = Math.min(2, devicePixelRatio || 1);
    const s = Math.round(Math.max(10, box.width) * dpr);
    if (s !== size) {
      size = s;
      canvas.width = canvas.height = s; // apaga o canvas: precisa redesenhar
      still = false;
    }
  }
  addEventListener("resize", () => on && resize());

  // ---------- tocando agora + fila em arco ----------
  // `app.arcItems(agora)` pode trocar o que vai no arco (a camada por cima do
  // wallpaper põe fila, playlists e recentes); `app.onArc(item)` recebe o clique.
  let lastArgs = null, lastArc = [];
  function update(args) {
    lastArgs = args;
    const { key, title, artist, cover, playing, queue } = args;
    if (!on) return;
    for (const id of ["#cosPlanet img", "#cosDisc img"]) {
      const img = root.querySelector(id);
      if (cover) img.src = cover;
      else img.removeAttribute("src");
    }
    root.classList.toggle("no-cover", !cover);
    root.classList.toggle("is-playing", !!playing);
    $("#cosPlay").innerHTML = playing ? "❚❚" : "▶";
    // agora + até 4 próximas, num arco em volta do disco
    const items = app.arcItems?.({ key, title, artist, cover }) || [{ title: key ? title : "Nada tocando", artist: key ? artist : "", cover, now: true }, ...(queue || []).slice(0, 4)];
    lastArc = items;
    $("#cosArc").innerHTML = items
      .map(
        (t, i) => `<li style="--i:${i}" data-k="${i}" class="${t.now ? "now" : ""}${t.nav ? " nav" : ""}" ${t.now || t.nav ? "" : `data-up="${i - 1}"`}>
          <span class="ca-cover">${t.nav ? `<i>${esc(t.icon || "›")}</i>` : t.cover ? `<img src="${esc(t.cover)}" alt="" loading="lazy" draggable="false">` : ""}</span>
          <span class="ca-text">${t.now ? `<small>TOCANDO</small>` : ""}<b>${esc(t.title || "")}</b>${t.artist ? `<em>${esc(t.artist)}</em>` : ""}</span>
        </li>`,
      )
      .join("");
    app.onArcRendered?.();
  }
  /** Redesenha o arco com o último "tocando agora" (o menu mudou). */
  function refresh() {
    if (lastArgs) update(lastArgs);
  }

  // ---------- letra palavra por palavra ----------
  function showLine(lines, idx) {
    lineIdx = idx;
    const l = idx >= 0 ? lines[idx] : null;
    const text = (l?.text || "").trim();
    if (!text) {
      lyr.innerHTML = "";
      wordEls = [];
      times = [];
      return;
    }
    const words = text.split(/\s+/);
    const end = lines[idx + 1]?.t ?? l.t + 4000;
    times = wordTimes(words, l.t, end);
    lyr.innerHTML = words.map((w) => `<span class="cw${isSmallWord(w) ? " sm" : ""}">${esc(w)}</span>`).join(" ");
    wordEls = [...lyr.children];
  }

  function tickLyrics(pos, lyrics, key) {
    const L = lyrics && lyrics.key === key ? lyrics : null;
    if (!L) {
      if (lineKey !== null) {
        lineKey = null;
        lyr.innerHTML = "";
        wordEls = [];
      }
      return;
    }
    if (lineKey !== key) {
      lineKey = key;
      lineIdx = -2;
    }
    let idx = -1;
    for (let lo = 0, hi = L.lines.length - 1; lo <= hi; ) {
      const mid = (lo + hi) >> 1;
      if (L.lines[mid].t <= pos) { idx = mid; lo = mid + 1; } else hi = mid - 1;
    }
    if (idx !== lineIdx) showLine(L.lines, idx);
    for (let i = 0; i < wordEls.length; i++) {
      if (!wordEls[i].classList.contains("in") && pos >= times[i]) wordEls[i].classList.add("in");
    }
  }

  // ---------- espectro em volta do planeta ----------
  function bands(t, beat) {
    // sem espectro do Rust (demo, ou analisador desligado): inventa um a partir do grave
    const live = spectrum && t - spectrumAt < 400;
    for (let i = 0; i < 64; i++) {
      let v;
      if (live) v = (spectrum[i] || 0) / 255;
      else {
        const tilt = 1 - i / 80;
        v = Math.max(0, beat * tilt * (0.55 + 0.45 * Math.sin(t / 260 + i * 0.7) * Math.sin(t / 610 + i * 1.3)));
      }
      // sobe rápido, desce devagar (como um VU)
      smooth[i] += (v - smooth[i]) * (v > smooth[i] ? 0.55 : 0.14);
    }
    return smooth;
  }

  let still = false; // já desenhou parado: não redesenha igual
  function draw(t, beat) {
    const live = spectrum && t - spectrumAt < 400;
    if (still && beat === 0 && !live) return;
    if (!size) resize();
    const s = size, c = s / 2;
    ctx.clearRect(0, 0, s, s);
    const b = bands(t, beat);
    const inner = s * 0.3, maxLen = s * 0.2;
    const N = 64;
    // grave em cima, espelhado pros dois lados, agudo embaixo
    const bar = (i, side) => {
      const ang = -Math.PI / 2 + side * (i + 0.5) / N * Math.PI;
      const len = 0.04 + b[i] * b[i] * 0.96;
      const r1 = inner + maxLen * len;
      ctx.moveTo(c + Math.cos(ang) * inner, c + Math.sin(ang) * inner);
      ctx.lineTo(c + Math.cos(ang) * r1, c + Math.sin(ang) * r1);
    };
    ctx.lineCap = "round";
    // brilho: o mesmo traço largo e transparente por baixo (bem mais barato que shadowBlur)
    for (const [w, a] of [[s * 0.022, 0.1], [s * 0.0065, 0.95]]) {
      ctx.beginPath();
      for (let i = 0; i < N; i++) {
        bar(i, 1);
        bar(i, -1);
      }
      ctx.lineWidth = w;
      ctx.strokeStyle = `rgba(245, 236, 214, ${a})`;
      ctx.stroke();
    }
    let m = 0;
    for (let i = 0; i < 64; i++) m = Math.max(m, b[i]);
    still = beat === 0 && !live && m < 0.003;
  }

  /** ~30x por segundo (vem do frame do app). */
  let cbShown = -1;
  function tick(pos, lyrics, key, beat) {
    if (!on) return;
    if (!app.noSpectrum) draw(performance.now(), beat);
    if (Math.abs(beat - cbShown) > 0.004) {
      cbShown = beat;
      root.style.setProperty("--cb", beat.toFixed(3));
    }
    tickLyrics(pos, lyrics, key);
  }

  // controles do disco
  root.addEventListener("click", (e) => {
    const b = e.target.closest("[data-cc]");
    if (b) return app.control(b.dataset.cc);
    const li = e.target.closest("#cosArc li[data-k]");
    if (li && app.onArc) return app.onArc(lastArc[+li.dataset.k]);
    const up = e.target.closest("li[data-up]");
    if (up && app.player?.active) {
      const info = app.player.queue.info();
      app.player.queue.jump(info.index + 1 + +up.dataset.up);
    }
  });

  return { setOn, update, refresh, tick, get on() { return on; }, isWallpaper: IS_WALLPAPER };
}
