// Run against both built examples. See docs/web-backend.md.
import assert from "node:assert/strict";
import { chromium } from "playwright-core";

const origin = "http://127.0.0.1:" + (process.env.PORT || "8080");
const browser = await chromium.launch({ executablePath: process.env.CHROME_BIN });
try {
  const page = await browser.newPage({ permissions: ["clipboard-read", "clipboard-write"] });
  page.setDefaultTimeout(5000);
  const errors = [];
  page.on("pageerror", error => errors.push(error));
  const field = name => page.locator(`[name=${name}]`);
  // Check the rows xterm actually rendered, independently of the editor controls.
  const rendered = hasText => page.locator("#term [role=list]").filter({ hasText }).waitFor();

  // Hold WASM until we inspect the page exactly as it is during a slow load.
  const enabledDuringLoad = [];
  await page.route("**/*.wasm", async route => {
    enabledDuringLoad.push(...await page.locator("#settings :enabled").evaluateAll(controls =>
      controls.map(control => control.name || control.id)
    ));
    await route.continue();
  });
  await page.goto(origin + "/hello/");
  await rendered("count: 0");
  await field("label").fill("Vu & <Łódź>");
  await field("count").fill("7");
  await field("step").fill("5");
  await page.waitForURL(/&step=5&/);
  await field("border").selectOption("Double");
  await rendered("Vu & <Łódź>: 7");
  await rendered("╔");
  await page.focus("#reset");
  await page.keyboard.press("Tab");
  const shortcuts = await page.evaluate(() => {
    const press = options => document.activeElement.dispatchEvent(new KeyboardEvent("keydown", {
      bubbles: true, cancelable: true, ...options,
    }));
    return [
      press({ key: "=", ctrlKey: true }),
      press({ key: "+", ctrlKey: true, shiftKey: true }),
      press({ key: "-", ctrlKey: true }),
      press({ key: "+", shiftKey: true, metaKey: true }),
      press({ key: "_", shiftKey: true, altKey: true }),
    ];
  });
  assert.deepEqual(shortcuts, [true, true, true, true, true]);
  await page.keyboard.press("Shift++");
  await rendered("Vu & <Łódź>: 12");
  await page.keyboard.press("Shift+Tab");
  assert.equal(await page.evaluate(() => document.activeElement.id), "reset");

  await page.click("#copy");
  await page.waitForFunction(() => navigator.clipboard.readText().then(text => text === location.href));
  const link = page.url();
  await page.reload();
  await rendered("Vu & <Łódź>: 7");
  assert.equal(await field("step").inputValue(), "5");

  for (const bad of [
    link.replace("step=5", "step=0"),
    link.replace("Vu", "%1B"),
    link.replace("Vu", "a".repeat(41)),
    link + "&step=9",
  ]) {
    await page.goto(bad);
    await rendered("count: 0");
    assert.ok(await page.textContent("#status"));
    await page.goto(link);
    await rendered("Vu & <Łódź>: 7");
  }
  await field("step").fill("0");
  assert.ok(await page.isDisabled("#copy"));
  await page.click("#reset");
  await rendered("count: 0");
  assert.equal(page.url(), origin + "/hello/");

  await page.goto(origin + "/search_palette/");
  await rendered("9/9");
  await field("entries").fill("# Demo\nRaspberry | pi\nBlueberry | cake");
  await rendered("2/2");
  await page.focus("#term textarea");
  await page.keyboard.type("rasp");
  await rendered("1/2");
  await field("entries").fill("Sage\nGold");
  await rendered("2/2"); // The previous filter must not hide the edited entries.
  await page.focus("#term textarea");
  await page.keyboard.type("gold");
  await rendered("1/2");
  await page.keyboard.press("Enter");
  await rendered("Opened: Gold");

  await page.context().clearPermissions();
  await page.context().grantPermissions([]);
  await page.click("#copy");
  await page.waitForSelector("#link:visible");
  const fallback = await page.inputValue("#link");
  assert.equal(fallback, page.url());
  await page.goto("about:blank");
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(fallback);
  await rendered("Gold");
  await rendered("2/2");
  assert.equal(await field("entries").inputValue(), "Sage\nGold");
  assert.deepEqual(enabledDuringLoad, []);
  assert.deepEqual(errors, []);
} finally {
  await browser.close();
}
