// Gera a Cosmos pro Wallpaper Engine (wallpaper-engine/cosmos/index.html) a
// partir do template + o código e o CSS da Cosmos do app. Assim as duas nunca
// ficam diferentes. Rode: node wallpaper-engine/build.mjs
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.join(here, "..");

/** Separa o CSS em comentários e regras inteiras (contando as chaves). */
export function splitRules(css) {
  const out = [];
  let cur = "", depth = 0;
  for (let i = 0; i < css.length; i++) {
    if (depth === 0 && css.startsWith("/*", i)) {
      const end = css.indexOf("*/", i) + 2;
      out.push(cur + css.slice(i, end));
      cur = "";
      i = end - 1;
      continue;
    }
    const ch = css[i];
    cur += ch;
    if (ch === "{") depth++;
    else if (ch === "}" && --depth === 0) {
      out.push(cur);
      cur = "";
    }
  }
  if (cur.trim()) out.push(cur);
  return out;
}

export function buildCosmosPage() {
  const tpl = fs.readFileSync(path.join(here, "template.html"), "utf8");
  // o módulo vira código comum (o Wallpaper Engine abre o arquivo direto do disco,
  // onde "import/export" não funciona)
  const js = fs.readFileSync(path.join(root, "src/features/cosmos.js"), "utf8").replace(/^export /gm, "");
  // o CSS da Cosmos no styles.css: do comentário "HUD Cosmos" até o fim do bloco,
  // tirando as regras que só fazem sentido dentro do app (body.hud-cosmos …)
  const css = fs.readFileSync(path.join(root, "src/styles.css"), "utf8");
  const start = css.indexOf("HUD Cosmos");
  const end = css.indexOf("body.paused #cosDisc", start);
  if (start < 0 || end < 0) throw new Error("não achei o CSS da Cosmos no styles.css");
  const block = css.slice(css.lastIndexOf("/*", start), css.indexOf("\n", end) + 1);
  const cosmosCss = splitRules(block)
    .filter((rule) => !/^body\.(hud-cosmos|paused)/.test(rule.trim()))
    .join("");
  return tpl.replace("/*COSMOS_CSS*/", () => cosmosCss).replace("/*COSMOS_JS*/", () => js);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const out = path.join(here, "cosmos", "index.html");
  fs.mkdirSync(path.dirname(out), { recursive: true });
  fs.writeFileSync(out, buildCosmosPage());
  console.log("gerado:", path.relative(root, out));
}
