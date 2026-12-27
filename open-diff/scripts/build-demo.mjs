// Genera demo.html: un solo archivo que se abre con doble clic, sin servidor.
import { readFileSync, writeFileSync } from "node:fs";

const read = path => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");
const inline = path => read(path).replace(/^import .*$/gm, "").replace(/^export (?=function)/gm, "").replace(/^export \{\};$/gm, "");

const html = `<!doctype html>
<html lang="es">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Comparador de código</title>
<style>
body { font-family: system-ui, sans-serif; margin: 16px; background: #fff; color: #1f2328; }
.inputs { display: flex; flex-wrap: wrap; gap: 16px; margin-bottom: 16px; }
label { flex: 1 1 280px; font-weight: 600; }
textarea { display: block; box-sizing: border-box; width: 100%; height: 180px; margin-top: 4px; font: 13px ui-monospace, Consolas, monospace; }
#diff { border: 1px solid #d0d7de; max-height: 60vh; }
${read("style.css")}</style>
</head>
<body>
<h1>Comparador de código</h1>
<div class="inputs">
<label>Versión anterior<textarea id="old" spellcheck="false">const name = "John";
console.log(name);</textarea></label>
<label>Versión nueva<textarea id="new" spellcheck="false">const name = "Peter";
console.log(name);</textarea></label>
</div>
<div id="diff" role="region" aria-label="Comparación de código" tabindex="0"></div>
<script>
${inline("dist/myers-diff.js")}
${inline("dist/render.js")}
const before = document.querySelector("#old");
const after = document.querySelector("#new");
const output = document.querySelector("#diff");
const update = () => renderDiff(output, diffLines(before.value, after.value));
before.addEventListener("input", update);
after.addEventListener("input", update);
update();
</script>
</body>
</html>
`;

writeFileSync(new URL("../demo.html", import.meta.url), html);
