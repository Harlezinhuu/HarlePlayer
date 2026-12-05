// A Cosmos do Wallpaper Engine é gerada do mesmo código da Cosmos do app.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import { buildCosmosPage, splitRules } from "../wallpaper-engine/build.mjs";

test("index.html do Wallpaper Engine está em dia com a Cosmos do app", () => {
  const disk = fs.readFileSync(new URL("../wallpaper-engine/cosmos/index.html", import.meta.url), "utf8");
  assert.equal(disk, buildCosmosPage(), "rode: node wallpaper-engine/build.mjs");
});

test("página gerada não tem import/export nem regras só do app", () => {
  const html = buildCosmosPage();
  assert.ok(!/^export /m.test(html));
  assert.ok(!html.includes("body.hud-cosmos"));
  assert.ok(html.includes(".cos-center {"));
  assert.ok(html.includes("function initCosmos"));
});

test("separa regras de CSS de várias linhas sem sobrar chave", () => {
  const parts = splitRules("/* a */\na { x: 1;\n  y: 2;\n}\nb{c:d}\n");
  assert.deepEqual(parts.map((p) => p.trim()), ["/* a */", "a { x: 1;\n  y: 2;\n}", "b{c:d}"]);
});

test("project.json aponta pro index.html e pede o áudio", () => {
  const pj = JSON.parse(fs.readFileSync(new URL("../wallpaper-engine/cosmos/project.json", import.meta.url), "utf8"));
  assert.equal(pj.file, "index.html");
  assert.equal(pj.type, "web");
  assert.equal(pj.general.supportsaudioprocessing, true);
  assert.ok(fs.existsSync(new URL("../wallpaper-engine/cosmos/preview.jpg", import.meta.url)));
});
