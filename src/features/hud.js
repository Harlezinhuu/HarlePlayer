// Estilos de HUD: Clássica (carrossel), Vinil, Estúdio, Minimal e Órbita.
// Vinil, Estúdio e Órbita desenham o "tocando agora" no #hudScene; a Minimal
// mostra só relógio + cartão e revela a fila/barra quando o mouse chega perto.

export const HUDS = ["classic", "vinyl", "studio", "minimal", "orbit", "cosmos"];
const SCENE_HUDS = ["vinyl", "studio", "orbit"];

/** `app` = o que esta parte usa do resto do app (ver app.js). */
export function initHud(app, cosmos) {
  const { $, settings, esc, IS_WALLPAPER } = app;
  const scene = $("#hudScene");
  const lyr = $("#hsLyrics");
  let hud = "classic";
  let lyricsFor = null; // objeto `lyrics` já desenhado na lista
  let curLine = -2;
  let lastSec = -1;
  let lastOrbitLine = null;

  const fmt = (ms) => {
    const s = Math.max(0, Math.floor((ms || 0) / 1000));
    return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
  };

  function apply() {
    // a área de trabalho tem o visual dela (Cosmos por padrão: é o que aparece com o
    // app minimizado); a tela do app segue a HUD escolhida (Clássica por padrão)
    if (app.IS_OVERLAY) hud = "cosmos"; // a camada por cima do fundo é só a Cosmos
    else if (IS_WALLPAPER) hud = settings.wallHud === "classic" ? "classic" : "cosmos";
    else hud = HUDS.includes(settings.hud) ? settings.hud : "classic";
    cosmos?.setOn(hud === "cosmos");
    for (const h of HUDS) document.body.classList.toggle(`hud-${h}`, h === hud);
    scene.hidden = !SCENE_HUDS.includes(hud);
    if (hud === "orbit") sizeOrbit();
    lyricsFor = null;
    curLine = -2;
    revealDock(false);
    revealQueue(false);
  }

  /** Troca de música / play / pause (vem do renderMini). */
  function update({ key, title, artist, cover, durationMs, playing, queue }) {
    if (hud === "cosmos") return cosmos?.update({ key, title, artist, cover, playing, queue });
    if (scene.hidden) return;
    $("#hsTitle").textContent = key ? title : "Nada tocando";
    $("#hsArtist").textContent = key ? artist || "" : "Escolha uma música na busca ou na fila";
    for (const id of ["#hsCover", "#hsLabel", "#hsOrbCover"]) {
      const img = $(id);
      if (cover) img.src = cover;
      else img.removeAttribute("src");
    }
    scene.classList.toggle("no-cover", !cover);
    $("#hsDur").textContent = key ? fmt(durationMs) : "";
    if (!key) {
      $("#hsCur").textContent = "";
      $("#hsFill").style.transform = "scaleX(0)";
    }
    scene.classList.toggle("is-playing", !!playing);
  }

  function drawLyrics(lyrics) {
    lyricsFor = lyrics;
    curLine = -2;
    const lines = lyrics?.lines?.filter((l) => l.text?.trim()) || [];
    if (!lines.length) {
      lyr.innerHTML = `<li class="hs-nolyr">Sem letra sincronizada pra essa música</li>`;
      lyr.style.transform = "";
      return;
    }
    lyr.innerHTML = lyrics.lines.map((l, i) => `<li data-l="${i}">${esc(l.text || "♪")}</li>`).join("");
  }

  // ---------- Órbita: anel de barras que pulsa no grave ----------
  const orbit = $("#hsOrbitCanvas");
  const octx = orbit.getContext("2d");
  const BARS = 120;
  const phase = Float32Array.from({ length: BARS }, (_, i) => (i * 2.399) % (Math.PI * 2)); // espalha as ondas
  const heights = new Float32Array(BARS);
  let orbitSize = 0, colors = null, colorsAt = 0;
  function sizeOrbit() {
    const box = orbit.getBoundingClientRect();
    const dpr = Math.min(2, devicePixelRatio || 1);
    const s = Math.round(Math.max(box.width, 10) * dpr);
    if (s !== orbitSize) {
      orbitSize = s;
      orbit.width = orbit.height = s; // apaga o canvas: precisa redesenhar
      orbitStill = false;
    }
  }
  addEventListener("resize", () => hud === "orbit" && sizeOrbit());
  function accentColors() {
    // lê as cores do fundo no máximo 1x por segundo
    if (!colors || performance.now() - colorsAt > 1000) {
      const st = getComputedStyle(document.documentElement);
      colors = [st.getPropertyValue("--accent").trim() || "120, 170, 255", st.getPropertyValue("--accent2").trim() || "140, 120, 255"];
      colorsAt = performance.now();
    }
    return colors;
  }
  let orbitStill = false; // já desenhou parado: não precisa redesenhar igual
  function drawOrbit(t, beat) {
    if (beat === 0 && orbitStill) return;
    if (!orbitSize) sizeOrbit();
    const s = orbitSize, c = s / 2, ctx = octx;
    ctx.clearRect(0, 0, s, s);
    const [a1, a2] = accentColors();
    const inner = s * 0.33, maxLen = s * 0.13;
    const rot = t / 9000; // gira devagar
    const grad = ctx.createLinearGradient(0, 0, s, s);
    grad.addColorStop(0, `rgba(${a2}, 0.95)`);
    grad.addColorStop(1, `rgba(${a1}, 0.95)`);
    ctx.strokeStyle = grad;
    ctx.lineCap = "round";
    ctx.lineWidth = Math.max(2, s * 0.0085);
    ctx.shadowColor = `rgba(${a1}, 0.7)`;
    ctx.shadowBlur = s * 0.02;
    ctx.beginPath();
    for (let i = 0; i < BARS; i++) {
      // onda suave por barra + o grave empurrando tudo pra fora
      const wave = 0.5 + 0.5 * Math.sin(t / 420 + phase[i]) * Math.sin(t / 970 + phase[(i * 7) % BARS]);
      // a onda só mexe com som; parado, as barras assentam e o canvas para
      const target = 0.08 + beat * (0.35 + 0.65 * wave) + (beat > 0 ? 0.06 * wave : 0);
      heights[i] += (target - heights[i]) * (target > heights[i] ? 0.45 : 0.12);
      const ang = (i / BARS) * Math.PI * 2 + rot;
      const r0 = inner, r1 = inner + maxLen * heights[i];
      const cs = Math.cos(ang), sn = Math.sin(ang);
      ctx.moveTo(c + cs * r0, c + sn * r0);
      ctx.lineTo(c + cs * r1, c + sn * r1);
    }
    ctx.stroke();
    let moving = 0;
    for (let i = 0; i < BARS; i++) moving = Math.max(moving, Math.abs(heights[i] - 0.08));
    orbitStill = beat === 0 && moving < 0.002;
  }

  /** ~30x por segundo (vem do frame): progresso, letra do Estúdio e anel da Órbita. */
  function tick(pos, durationMs, lyrics, lyricsKey, beat = 0) {
    if (hud === "cosmos") return cosmos?.tick(pos, lyrics, lyricsKey, beat);
    if (scene.hidden) return;
    const pct = durationMs > 0 ? Math.min(1, Math.max(0, pos / durationMs)) : 0;
    $("#hsFill").style.transform = `scaleX(${pct.toFixed(4)})`;
    const sec = Math.floor(pos / 1000);
    if (sec !== lastSec) {
      lastSec = sec;
      $("#hsCur").textContent = fmt(pos);
    }
    if (hud === "orbit") {
      drawOrbit(performance.now(), beat);
      $("#hsRingFg").style.strokeDashoffset = String(1 - pct);
      $("#hsPlanet").style.transform = `rotate(${(pct * 360).toFixed(2)}deg)`;
      // linha atual da letra embaixo
      const L = lyrics && lyrics.key === lyricsKey ? lyrics : null;
      let text = "";
      if (L) {
        for (const l of L.lines) {
          if (l.t > pos) break;
          text = l.text || "♪";
        }
      }
      if (text !== lastOrbitLine) {
        lastOrbitLine = text;
        const el = $("#hsLine");
        el.classList.remove("in");
        void el.offsetWidth;
        el.textContent = text;
        if (text) el.classList.add("in");
      }
      return;
    }
    if (hud !== "studio") return;
    const L = lyrics && lyrics.key === lyricsKey ? lyrics : null;
    if (L !== lyricsFor) drawLyrics(L);
    if (!L) return;
    let idx = -1;
    for (let lo = 0, hi = L.lines.length - 1; lo <= hi; ) {
      const mid = (lo + hi) >> 1;
      if (L.lines[mid].t <= pos) { idx = mid; lo = mid + 1; } else hi = mid - 1;
    }
    if (idx === curLine) return;
    lyr.querySelector("li.cur")?.classList.remove("cur");
    curLine = idx;
    const li = idx >= 0 ? lyr.querySelector(`li[data-l="${idx}"]`) : null;
    li?.classList.add("cur");
    // centraliza a linha atual (transform: não recalcula o layout da tela)
    const box = lyr.parentElement.clientHeight;
    const y = li ? li.offsetTop + li.offsetHeight / 2 - box * 0.42 : 0;
    lyr.style.transform = `translateY(${-Math.max(0, y)}px)`;
  }

  // ---------- Minimal: fila e barra aparecem com o mouse perto ----------
  let dockTimer = 0, queueTimer = 0;
  function revealDock(on) {
    clearTimeout(dockTimer);
    if (on) document.body.classList.add("reveal-dock");
    else dockTimer = setTimeout(() => document.body.classList.remove("reveal-dock"), on === false ? 0 : 1200);
  }
  function revealQueue(on) {
    clearTimeout(queueTimer);
    if (on) document.body.classList.add("reveal-queue");
    else queueTimer = setTimeout(() => document.body.classList.remove("reveal-queue"), on === false ? 0 : 1200);
  }
  let moveQueued = false;
  addEventListener("mousemove", (e) => {
    if ((hud !== "minimal" && hud !== "cosmos") || moveQueued) return;
    moveQueued = true;
    requestAnimationFrame(() => {
      moveQueued = false;
      const nearBottom = e.clientY > innerHeight - 150 || !!e.target.closest?.("#dock, #serviceMenu");
      const nearLeft = e.clientX < 90 || !!e.target.closest?.("#queue");
      if (nearBottom) revealDock(true);
      else if (document.body.classList.contains("reveal-dock")) revealDock(null);
      if (nearLeft && hud === "minimal") revealQueue(true);
      else if (document.body.classList.contains("reveal-queue")) revealQueue(null);
    });
  }, { passive: true });
  document.addEventListener("mouseleave", () => {
    if (hud !== "minimal" && hud !== "cosmos") return;
    revealDock(null);
    revealQueue(null);
  });

  // clicar no cartão / capa abre o "tocando agora" da fila
  $("#nowCard").addEventListener("click", () => hud === "minimal" && revealQueue(true));

  return { apply, update, tick, get hud() { return hud; } };
}
