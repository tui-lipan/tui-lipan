import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { build } from "esbuild";
import { chromium } from "playwright-core";

// Bundle the two real consumers and serve the example WASM inside Chromium.
// No server process, open ports, external requests or shared browser state.
const bundle = await build({
  entryPoints: [process.argv[2] ?? "adapters/fixture.ts"],
  bundle: true,
  format: "esm",
  write: false,
  define: { "process.env.NODE_ENV": '"development"' },
});
const css = await readFile("node_modules/@xterm/xterm/css/xterm.css", "utf8");
const wasm = await readFile("hello/pkg/tui_lipan_web_hello_bg.wasm");
const html = `<!doctype html>
  <style>${css}
    .large, .small { height: 240px; width: 700px; }
    .small { width: 320px; }
  </style>
  <button id="before">Before</button>
  <div id="root"></div>
  <button id="after">After</button>
  <script type="module" src="/fixture.js"></script>`;

const browser = await chromium.launch({ executablePath: process.env.CHROME_BIN });
try {
  const page = await browser.newPage({ permissions: ["clipboard-read", "clipboard-write"] });
  page.setDefaultTimeout(10000);
  const cdp = await page.context().newCDPSession(page);
  const errors = [];
  page.on("pageerror", error => errors.push(error));
  await page.route("**/*", route => {
    const path = new URL(route.request().url()).pathname;
    if (path === "/") return route.fulfill({ contentType: "text/html", body: html });
    if (path === "/fixture.js") {
      return route.fulfill({ contentType: "text/javascript", body: bundle.outputFiles[0].text });
    }
    if (path.endsWith(".wasm")) {
      return route.fulfill({ contentType: "application/wasm", body: wasm });
    }
    return route.abort();
  });

  for (const framework of ["react", "solid"]) {
    await page.goto("http://localhost/?" + framework);
    const count = n => page.locator("[role=list]").filter({ hasText: "count: " + n }).waitFor();
    await count(0);
    await page.focus("#before");
    await page.keyboard.press("Tab");
    // Keep the IME selection keys out of the app. A commit can contain
    // multiple Unicode scalars, including one encoded by a surrogate pair.
    await cdp.send("Input.imeSetComposition", { text: "に", selectionStart: 1, selectionEnd: 1 });
    await page.evaluate(() => {
      for (const props of [{ isComposing: true }, { keyCode: 229 }]) {
        document.activeElement.dispatchEvent(new KeyboardEvent("keydown", {
          key: "Enter", bubbles: true, ...props,
        }));
      }
    });
    await cdp.send("Input.insertText", { text: "日本🌸" });
    await page.keyboard.press("a");
    assert.deepEqual(await page.evaluate(() => window.keys), ["日", "本", "🌸", "a"]);
    await page.keyboard.press("=");
    await count(1);
    await page.keyboard.press("Tab");
    assert.equal(await page.evaluate(() => document.activeElement.id), "after");

    await page.evaluate(() => window.shrink());
    await count(2);
    await page.waitForFunction(() => document.querySelector(".xterm-screen").offsetWidth <= 320);
    assert.equal(await page.evaluate(() => window.handles()), 1);
    await page.click(".xterm-screen");
    await page.waitForSelector('[data-mouse="0,1"]');
    await page.evaluate(() => navigator.clipboard.writeText("Łódź"));
    await page.keyboard.press("Control+v");
    await page.waitForSelector('[data-paste="Łódź"]');

    await page.evaluate(() => window.replace());
    await count(0);
    assert.equal(await page.evaluate(() => window.handles()), 1);
    await page.evaluate(() => window.unmount());
    await page.waitForSelector(".xterm", { state: "detached" });
    assert.equal(await page.evaluate(() => window.handles()), 0);
    assert.deepEqual(errors, []);
    console.log(framework + " passed");
  }
} finally {
  await browser.close();
}
