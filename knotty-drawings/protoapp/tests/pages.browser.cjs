// Serve the built site beneath a repository prefix, as on GitHub Pages.
const assert = require("node:assert/strict");
const { createServer } = require("node:http");
const { readFile } = require("node:fs/promises");
const path = require("node:path");
const { chromium } = require("playwright");
const root = path.resolve(__dirname, "../../../dist");
const types = { ".js": "text/javascript", ".css": "text/css", ".svg": "image/svg+xml",
  ".html": "text/html", ".json": "application/json", ".wasm": "application/wasm" };
const server = createServer(async (req, res) => {
  try {
    const pathname = new URL(req.url, "http://localhost").pathname;
    if (!pathname.startsWith("/knotty/")) throw Error();
    const file = path.join(root, pathname.slice(8), pathname.endsWith("/") ? "index.html" : "");
    const bytes = await readFile(file);
    res.writeHead(200, { "Content-Type": types[path.extname(file)] || "text/plain" }).end(bytes);
  } catch { res.writeHead(404).end(); }
});

async function checkLanternWaddle(page) {
  const stage = page.locator("#stage");
  const leadScarf = stage.locator("#lead-scarf");
  const moon = stage.locator("#moon");
  const chicks = stage.locator("#chicks > g");
  const snow = stage.locator("#snow > circle");
  const source = () => page.evaluate(async () =>
    (await (await window.drawingGraphHost.request("/api/scene")).json()).source);
  const chickSlider = page.getByRole("slider", { name: "Trailing chicks" });
  await page.getByRole("heading", { name: "Application properties" }).waitFor();
  assert.equal(await page.getByRole("combobox", { name: "Locked fields" }).count(), 0);
  await page.getByRole("tab", { name: "Options" }).click();
  await page.getByLabel("Locked fields").selectOption("lock");
  assert(await page.locator("#properties").evaluate(el => el.classList.contains("locked-lock")));
  await page.getByRole("tab", { name: "Log" }).click();
  await page.getByRole("log").getByText(/Loaded lantern-waddle/).first().waitFor();
  await page.getByRole("tab", { name: "Properties" }).click();
  const toolbar = page.locator("#shape-tools");
  await toolbar.locator("summary").click();
  assert(await toolbar.getByRole("button", { name: "Rectangle" }).isHidden());
  await toolbar.locator("summary").click();
  const beforeShapes = await source();
  for (const kind of ["rect", "ellipse"]) {
    await page.locator("#add-" + kind).click();
    await page.waitForFunction(() => shapeTool?.ready || document.querySelector("#creation-status").classList.contains("error"));
    assert(await page.evaluate(() => shapeTool.ready), await page.locator("#creation-status").innerText());
    const canvas = await page.locator("#canvas").boundingBox();
    const x = canvas.x + canvas.width * 0.62, y = canvas.y + canvas.height * 0.58;
    await page.mouse.move(x, y);
    await page.mouse.down();
    await page.mouse.move(x - 32, y - 18, { steps: 4 });
    await page.locator("#creation-overlay " + kind).waitFor();
    await page.mouse.up();
    await page.waitForFunction(() => !shapeTool);
    assert.equal(await page.evaluate(() => findNode(state.selected)?.kind), kind);
    const added = await source();
    assert.notEqual(added, beforeShapes);
    const dimension = kind === "rect" ? "width" : "rx";
    await page.locator("#field-" + dimension).click();
    await page.locator("dialog input").fill("18");
    await page.waitForFunction(name => Number(findNode(state.selected)?.props[name]) === 18, dimension);
    await page.locator("dialog [data-action=ok]").click();
    await page.locator("dialog").waitFor({ state: "detached" });
    await page.locator("#undo-edit").click();
    await page.waitForFunction(name => Number(findNode(state.selected)?.props[name]) !== 18, dimension);
    assert.equal(await source(), added);
    await page.locator("#undo-edit").click();
    await chickSlider.waitFor();
    assert.equal(await source(), beforeShapes);
  }
  assert.equal(await chickSlider.inputValue(), "3");
  await leadScarf.click();
  assert.equal(await chickSlider.count(), 0);
  await page.keyboard.press("Escape");
  await chickSlider.press("End");
  await chicks.nth(3).waitFor();
  assert.match(await source(), /chickCount = \(4\)/);
  assert.equal(await page.getByRole("slider", { name: "Snowflakes" }).count(), 0);

  await moon.click();
  const snowSlider = page.getByRole("slider", { name: "Snowflakes" });
  await snowSlider.press("ArrowRight");
  await snow.nth(28).waitFor();
  const beforeGust = await source();
  await snowSlider.press("ArrowRight");
  await snow.nth(29).waitFor();
  const afterGust = await source();
  assert.match(afterGust, /gusts = \(5\)/);
  assert.match(afterGust, /strays = \(0\)/);
  assert(afterGust.includes("snowCount = snowfall gusts strays"));
  await page.locator("#undo-edit").click();
  await snow.nth(29).waitFor({ state: "detached" });
  assert.equal(await source(), beforeGust);
  await snowSlider.press("Home");
  await snow.first().waitFor({ state: "detached" });
  assert.equal(await chicks.count(), 4);
  assert.equal(await page.getByRole("slider", { name: "Trailing chicks" }).count(), 0);

  // The first chick and the scout wear the negative of the leader's yarn.
  const original = await source();
  // Select the shape itself: a plain click selects the group that holds it.
  await chicks.first().locator("rect").first().click({ modifiers: ["ControlOrMeta"] });
  await page.locator("#field-fill-paint").click();
  await page.locator(".paint-hex").fill("#c08040");
  await page.waitForFunction(() => document.querySelector("#lead-scarf").getAttribute("fill") === "rgb(63,127,191)");
  await page.locator("dialog [data-action=ok]").click();
  await page.locator("dialog").waitFor({ state: "detached" });
  assert.equal(await stage.locator("#scout > rect").first().getAttribute("fill"), "rgb(192,128,64)");
  assert.notEqual(await source(), original);
  await page.locator("#undo-edit").click();
  await page.waitForFunction(() => document.querySelector("#lead-scarf").getAttribute("fill") === "rgb(238,114,85)");
  assert.equal(await source(), original);

  // Changing the scout's halo from 13 to 16 sets flame to 12. The leader's
  // glass grows to 14, the chick's to 8, and each halo stays five units wider.
  const halo = stage.locator("#scout > circle[fill-opacity]");
  await halo.scrollIntoViewIfNeeded();
  // The glass covers the centre, so select a point on the exposed rim.
  const point = await halo.evaluate(el => {
    const point = new DOMPoint(el.cx.baseVal.value, el.cy.baseVal.value + el.r.baseVal.value - 2)
      .matrixTransform(el.getScreenCTM());
    return { x: point.x, y: point.y };
  });
  await page.keyboard.down("ControlOrMeta");
  await page.mouse.click(point.x, point.y);
  await page.keyboard.up("ControlOrMeta");
  await page.locator("#field-r").click();
  await page.locator("dialog input").fill("16");
  await page.waitForFunction(() => Number(document.querySelector("#leader > circle:last-of-type").getAttribute("r")) === 14);
  await page.locator("dialog [data-action=ok]").click();
  await page.locator("dialog").waitFor({ state: "detached" });
  assert.equal(Number(await chicks.first().locator("circle:last-of-type").getAttribute("r")), 8);
  assert.equal(Number(await halo.getAttribute("r")), 16);
  assert.match(await source(), /flame = \(12(?:\.0)?\)/);
  await page.locator("#undo-edit").click();
  await page.waitForFunction(() => Number(document.querySelector("#leader > circle:last-of-type").getAttribute("r")) === 10);
  assert.equal(await source(), original);
}

(async () => {
  await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
  const browser = await chromium.launch();
  try {
    const base = `http://127.0.0.1:${server.address().port}/knotty/`;
    const page = await browser.newPage({ viewport: { width: 1440, height: 960 } });
    const errors = [];
    page.on("pageerror", e => errors.push(e.message));
    page.on("response", r => { if (r.status() >= 400) errors.push(r.url()); });
    await page.goto(base);
    const storyLink = page.getByRole("link", { name: "Open storybook" });
    for (const width of [390, 1440]) {
      await page.setViewportSize({ width, height: 900 });
      const button = await storyLink.boundingBox(), card = await page.locator("a.drawing").first().boundingBox();
      assert(button.height >= 44 && button.y + button.height < card.y && button.y + button.height < 900);
    }
    const demos = await page.locator("a.drawing").evaluateAll(links => links.map(link => link.href));
    assert.equal(demos.length, 4);
    for (const demo of demos) {
      await page.goto(demo);
      await page.locator("#stage svg").first().waitFor();
      await page.locator("#source-editor .monaco-editor").waitFor();
      assert.match(await page.locator("#file-status").textContent(), /Up to date/);
    }
    // The source panel divider drags, remembers its width and resets on double-click.
    const panelWidth = () => page.locator("#source-panel").evaluate(e => e.getBoundingClientRect().width);
    const before = await panelWidth();
    const grip = await page.locator("#split-handle").boundingBox();
    await page.mouse.move(grip.x + grip.width / 2, grip.y + 200);
    await page.mouse.down();
    await page.mouse.move(grip.x + grip.width / 2 - 120, grip.y + 200, { steps: 4 });
    await page.mouse.up();
    assert(Math.abs(await panelWidth() - before - 120) < 3, `${before} → ${await panelWidth()}`);
    const toolbarSplit = () => page.locator(".toolbar").evaluate(e => getComputedStyle(e).gridTemplateColumns);
    assert.match(await toolbarSplit(), new RegExp(`${Math.round(before + 120)}px$`));
    await page.reload();
    await page.locator("#stage svg").first().waitFor();
    assert(Math.abs(await panelWidth() - before - 120) < 3);
    await page.locator("#split-handle").focus();
    await page.keyboard.press("ArrowRight");
    assert(Math.abs(await panelWidth() - before - 100) < 3);
    await page.locator("#split-handle").dblclick();
    assert(Math.abs(await panelWidth() - before) < 3);
    await page.goto(base + "drawings/lantern-waddle/");
    await checkLanternWaddle(page);
    await page.goto(base + "drawings/bezier/");
    const density = page.getByRole("slider", { name: "Shape density" });
    await page.locator("#select-curve").click();
    assert.equal(await density.inputValue(), "64");
    await page.keyboard.press("Escape");
    assert.equal(await density.count(), 0);
    // Click a painted ribbon pixel, clear of the dashed stroke and decorations.
    const ribbon = page.locator("#stage #snake-ribbon");
    const hit = await ribbon.evaluate(path => {
      const length = path.getTotalLength(), transform = path.getScreenCTM();
      for (let n = 1; n < 100; n++) {
        const p = path.getPointAtLength(length * n / 100);
        for (const dx of [-2, 0, 2]) {
          const { x, y } = new DOMPoint(p.x + dx, p.y).matrixTransform(transform);
          if (document.elementFromPoint(x, y) === path) return { x, y };
        }
      }
    });
    assert.ok(hit, "a visible section of ribbon is selectable");
    await page.mouse.click(hit.x, hit.y);
    assert.match(await page.locator("#properties-title").textContent(), /snake-ribbon/);
    assert.equal(await density.inputValue(), "64");
    await density.focus();
    await density.press("ArrowLeft");
    await page.waitForFunction(() => document.querySelector(".view-lines")?.innerText.replaceAll("\u00a0", " ").includes("shapeCount = (63)"));
    await page.locator("#toggle-tangle").click();
    const graph = page.frameLocator("#drawing-graph");
    const picker = graph.getByRole("combobox", { name: "Drawing definition" });
    await graph.getByRole("region", { name: "program scope", exact: true }).waitFor();
    await picker.selectOption("shapeCount");
    // The program graph, with its many literals, stays up until the picked definition loads.
    await page.waitForFunction(() => document.querySelector("#drawing-graph").contentDocument.querySelectorAll("input.literal").length === 1);
    const number = graph.locator("input.literal");
    assert.equal(await number.inputValue(), "63");
    await number.fill("31");
    assert(await graph.locator("header").isHidden());
    await number.press("Enter");
    await page.waitForFunction(() => document.querySelector(".drawing-slider input").value === "31");
    await page.locator("#toggle-source").click();
    await page.waitForFunction(() => document.querySelector(".view-lines").innerText.replaceAll("\u00a0", " ").includes("shapeCount = (31)"));
    await page.locator("#toggle-tangle").click();
    await page.locator("#undo-edit").click();
    await page.waitForFunction(() => document.querySelector(".drawing-slider input").value === "63");
    // A rejected graph edit can be discarded without changing the drawing.
    await page.waitForFunction(() => document.querySelector("#drawing-graph").contentDocument.querySelector("input.literal")?.value === "63");
    await number.fill("oops");
    await number.press("Enter");
    await graph.getByRole("button", { name: "Discard edits", exact: true }).click();
    await page.waitForFunction(() => document.querySelector("#drawing-graph").contentDocument.querySelector("input.literal")?.value === "63");
    await page.locator("#toggle-source").click();
    // Unravelling stories: a storybook whose every story is a small editable drawing.
    await page.goto(base + "unravel/");
    const storyLinks = page.getByRole("navigation", { name: "Unravelling stories" }).locator("li a");
    assert((await storyLinks.count()) >= 60);
    assert.equal(await page.locator("#badge").textContent(), "Works");
    const story = page.frameLocator("#drawing");
    await story.locator("#stage svg circle").waitFor();
    await story.locator("#stage svg circle").click({ force: true });
    await story.locator("#field-cx").click();
    await story.locator("dialog input").fill("120");
    await story.locator("dialog [data-action=ok]").click();
    await story.locator("dialog").waitFor({ state: "detached" });
    await page.waitForFunction(() => /circle \(120/.test(document.querySelector("#drawing").contentDocument.querySelector(".view-lines")?.innerText.replaceAll("\u00a0", " ")));
    // Dragging a window of the building moves that window and changes only its entry.
    await page.goto(base + "unravel/?story=drag-a-group");
    const windowGroup = story.locator('#stage [data-key="3"]');
    await windowGroup.waitFor();
    const drawingText = () => page.evaluate(async () =>
      (await (await document.querySelector("#drawing").contentWindow.drawingGraphHost.request("/api/scene")).json()).source);
    const centre = async () => { const b = await windowGroup.boundingBox(); return [b.x + b.width / 4, b.y + b.height / 4]; };
    const [startX, startY] = await centre();
    await page.mouse.click(startX, startY);
    await story.locator(".geometry-move").waitFor({ state: "attached" });
    const beforeDrag = await drawingText();
    await page.mouse.move(startX, startY);
    await page.mouse.down();
    await page.mouse.move(startX + 20, startY + 10, { steps: 3 });
    await page.mouse.move(startX + 40, startY + 20, { steps: 3 });
    await page.mouse.up();
    await page.waitForFunction(() => { const w = document.querySelector("#drawing").contentWindow; return w.eval("!geometryDrag && !paintPicker && Boolean(state.geometry?.route)"); });
    const [endX, endY] = await centre();
    assert(Math.abs(endX - startX - 40) < 1.5 && Math.abs(endY - startY - 20) < 1.5, `${endX - startX} ${endY - startY}`);
    const changed = (await drawingText()).split("\n").filter((line, i) => line !== beforeDrag.split("\n")[i]);
    assert.equal(changed.length, 1, changed.join("\n"));
    const zoom = await windowGroup.evaluate(el => el.getScreenCTM().a);
    const [, x, y] = changed[0].match(/^    , Opening \{ x = \((.*?)\), y = \((.*?)\), width = 40, height = 50 \}$/);
    assert(Math.abs(x - 105 - 40 / zoom) < 0.5 && Math.abs(y - 45 - 20 / zoom) < 0.5, `${changed[0]} at ${zoom}`);
    // The story list folds away and stays folded on the next story.
    const listToggle = page.getByRole("button", { name: "☰ Stories" });
    await listToggle.click();
    assert(await page.getByRole("navigation", { name: "Unravelling stories" }).isHidden());
    assert.equal(await listToggle.getAttribute("aria-expanded"), "false");
    // Every source edit is linted for line length, including ones the drawing makes.
    // A fancy whip shows and changes the panes of the selected window alone.
    await page.goto(base + "drawings/unravel-a-whip-on-one-window/");
    await page.locator('#stage svg [data-key="2"]').first().waitFor();
    const panes = page.getByRole("slider", { name: "Panes" });
    const panesShown = value => page.waitForFunction(value => {
      const range = document.querySelector('.drawing-slider input[type="range"]');
      return range && !range.disabled && range.value === value;
    }, value);
    for (const [key, value] of [["1", "2"], ["2", "3"]]) {
      await page.evaluate(key => select(key), key);
      await panesShown(value);
    }
    await panes.evaluate(range => {
      range.value = "5";
      range.dispatchEvent(new Event("input", { bubbles: true }));
      range.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await page.waitForFunction(() => document.querySelectorAll('#stage svg [data-key^="2."]').length === 6);
    await panesShown("5");
    const edited = await page.evaluate(async () =>
      (await (await window.drawingGraphHost.request("/api/scene")).json()).source);
    assert.deepEqual([...edited.matchAll(/^    [\[,].*panes = \(?(\d)\)? }$/gm)].map(m => m[1]), ["2", "5", "2"]);
    // A drag moves one window and keeps its panes.
    const firstWindow = await page.locator('#stage svg [data-key="1"]').first().boundingBox();
    const dragX = firstWindow.x + firstWindow.width / 2, dragY = firstWindow.y + firstWindow.height / 2;
    await page.mouse.click(dragX, dragY);
    await page.locator(".geometry-move").waitFor({ state: "attached" });
    await page.mouse.move(dragX, dragY);
    await page.mouse.down();
    await page.mouse.move(dragX - 20, dragY + 15, { steps: 5 });
    await page.mouse.up();
    await page.waitForFunction(() => !geometryDrag && !paintPicker);
    const dragged = (await page.evaluate(async () =>
      (await (await window.drawingGraphHost.request("/api/scene")).json()).source)).split("\n");
    const draggedLines = dragged.filter((line, i) => line !== edited.split("\n")[i]);
    assert.equal(draggedLines.length, 1, draggedLines.join("\n"));
    assert.match(draggedLines[0], /Opening \{ x = \(.*\), y = \(.*\), panes = 2 \}/);
    // A drag of the wall is kept when the edit makes its line longer than the lint allows.
    const wall = await page.locator('#stage svg [data-key="0"]').boundingBox();
    await page.mouse.click(wall.x + 10, wall.y + 10);
    await page.locator(".geometry-move").waitFor({ state: "attached" });
    await page.mouse.move(wall.x + 10, wall.y + 10);
    await page.mouse.down();
    await page.mouse.move(wall.x + 35, wall.y + 25, { steps: 5 });
    await page.waitForTimeout(300);
    await page.mouse.up();
    await page.waitForFunction(() => !geometryDrag && !paintPicker);
    const walled = (await page.evaluate(async () =>
      (await (await window.drawingGraphHost.request("/api/scene")).json()).source)).split("\n");
    const wallLines = walled.filter((line, i) => line !== dragged[i]);
    assert.equal(wallLines.length, 1, await page.locator("#edit-status").innerText());
    assert(wallLines[0].length > 100, wallLines[0]);
    await page.goto(base + "unravel/?story=tidy-source-after-growth");
    assert(await page.getByRole("navigation", { name: "Unravelling stories" }).isHidden());
    const grown = page.frameLocator("#drawing");
    await grown.locator("#stage svg circle").waitFor();
    assert(await grown.locator("#source-lint").isHidden());
    await grown.getByRole("button", { name: "Circle" }).click();
    await grown.locator("#creation-status", { hasText: "Drag from the center" }).waitFor();
    const stageBox = await grown.locator("#stage svg").boundingBox();
    await page.mouse.move(stageBox.x + stageBox.width * 0.7, stageBox.y + stageBox.height * 0.5);
    await page.mouse.down();
    await page.mouse.move(stageBox.x + stageBox.width * 0.8, stageBox.y + stageBox.height * 0.6, { steps: 4 });
    await page.mouse.up();
    await grown.locator("#source-lint").waitFor();
    assert.match(await grown.locator("#source-lint").textContent(), /over 100 characters/);
    await page.getByRole("button", { name: "☰ Stories" }).click();
    assert(await page.getByRole("navigation", { name: "Unravelling stories" }).isVisible());
    // A story that does not work yet is still listed, with what is missing.
    await page.goto(base + "unravel/?story=the-bezier-shapes");
    assert.equal(await page.locator("#badge").textContent(), "Needs work");
    assert.match(await page.locator("#note").textContent(), /^What is missing: /);
    await page.frameLocator("#drawing").locator("#stage svg polygon").first().waitFor();
    await page.frameLocator("#drawing").getByRole("link", { name: "← Unravelling stories" }).waitFor();
    // Review notes: one per story, kept in the browser, copied out together and cleared together.
    await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
    assert(await page.locator("#comments").isHidden());
    await page.getByRole("button", { name: "✎ Notes" }).click();
    assert(await page.getByRole("button", { name: "Copy comments for agent" }).isDisabled());
    await page.getByLabel("Notes on this story").fill("The handles should scale every shape.");
    await page.goto(base + "unravel/?story=tidy-source-after-growth");
    assert.equal(await page.getByLabel("Notes on this story").inputValue(), "");
    await page.getByLabel("Notes on this story").fill("Wrap the new element.\nSecond line.");
    assert.equal(await page.locator("#story-list .comment-mark").count(), 2);
    await page.getByRole("button", { name: "Copy comments for agent (2)" }).click();
    await page.locator("#comment-status", { hasText: "Copied 2" }).waitFor();
    const notes = await page.evaluate(() => navigator.clipboard.readText());
    assert.match(notes, /^# Review comments on the Unravelling stories\n\n2 of \d+ stories have a comment\./);
    assert.match(notes, /## A new shape is written as a call \(works\)\nFile: knotty-drawings\/examples\/unravel\/\S+\.knot\nStory: unravel\/\?story=tidy-source-after-growth\n\nWrap the new element\.\nSecond line\./);
    assert.match(notes, /\(needs work\)\nFile: \S+\nStory: unravel\/\?story=the-bezier-shapes\n\nThe handles should scale every shape\./);
    await page.goto(base + "unravel/?story=the-bezier-shapes");
    assert.equal(await page.getByLabel("Notes on this story").inputValue(), "The handles should scale every shape.");
    page.once("dialog", dialog => dialog.accept());
    await page.getByRole("button", { name: "Clear all comments" }).click();
    assert.equal(await page.getByLabel("Notes on this story").inputValue(), "");
    assert.equal(await page.locator("#story-list .comment-mark").count(), 0);
    assert.equal(await page.evaluate(() => localStorage.getItem("unravel.comments")), "{}");
    await page.getByRole("button", { name: "✎ Notes" }).click();
    assert(await page.locator("#comments").isHidden());
    await page.goto(base + "drawings/circle-creation/");
    await page.locator("#stage svg circle").first().click();
    const code = page.locator("#source-editor .view-lines");
    const sourceLines = await code.elementHandle();
    await page.waitForFunction(lines => lines.innerText.replaceAll("\u00a0", " ").includes("radius = 24"), sourceLines);
    const original = await code.innerText();
    for (const finish of ["cancel", "ok"]) {
      await page.locator("#field-r").click();
      await page.locator("dialog input").fill("42");
      await page.waitForFunction(() => Number(document.querySelector("#stage svg circle").getAttribute("r")) === 42);
      await page.waitForFunction(lines => /radius = \(42/.test(lines.innerText.replaceAll("\u00a0", " ")), sourceLines);
      await page.locator(`dialog [data-action=${finish}]`).click();
      await page.locator("dialog").waitFor({ state: "detached" });
      if (finish === "ok") await page.locator("#undo-edit").click();
      await page.waitForFunction(() => Number(document.querySelector("#stage svg circle").getAttribute("r")) === 24);
      await page.waitForFunction(({ lines, expected }) => lines.innerText === expected, { lines: sourceLines, expected: original });
    }
    // Typed source applies live; invalid source is marked and not applied; a
    // drawing edit replaces the invalid buffer; Undo steps back through both.
    const radius = () => page.evaluate(() => Number(document.querySelector("#stage svg circle").getAttribute("r")));
    // Double-click the number token and type over it, as a person would.
    const retype = async (word, text) => {
      await page.locator("#source-editor .view-line span span", { hasText: new RegExp(`^${word}$`) }).first().dblclick();
      await page.keyboard.type(text);
    };
    await retype("24", "30");
    await page.waitForFunction(() => Number(document.querySelector("#stage svg circle").getAttribute("r")) === 30);
    await page.locator("#source-status", { hasText: "Applied" }).waitFor();
    await retype("30", "(");
    await page.locator("#source-status", { hasText: /Error on line \d+/ }).waitFor();
    await page.locator("#source-editor .squiggly-error").first().waitFor();
    assert.equal(await radius(), 30);
    assert.match(await page.locator("#file-status").textContent(), /Up to date/);
    await page.locator("#field-r").click();
    await page.locator("dialog input").fill("35");
    await page.locator("dialog [data-action=ok]").click();
    await page.locator("dialog").waitFor({ state: "detached" });
    await page.waitForFunction(lines => /radius = \(35/.test(lines.innerText.replaceAll(" ", " ")), sourceLines);
    await page.locator("#source-editor .squiggly-error").waitFor({ state: "detached" });
    await page.locator("#undo-edit").click();
    await page.waitForFunction(() => Number(document.querySelector("#stage svg circle").getAttribute("r")) === 30);
    await page.locator("#undo-edit").click();
    await page.waitForFunction(() => Number(document.querySelector("#stage svg circle").getAttribute("r")) === 24);
    await page.waitForFunction(({ lines, expected }) => lines.innerText === expected, { lines: sourceLines, expected: original });
    // Copy for AI names the repository file and the circle's source line.
    await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
    // The selection's move handle may cover the circle; the menu hit-tests beneath it.
    await page.locator("#stage svg circle").first().click({ button: "right", force: true });
    await page.getByRole("menuitem", { name: "Copy for AI" }).click();
    await page.locator("#copy-toast", { hasText: "Copied reference for AI." }).waitFor();
    const copied = await page.evaluate(() => navigator.clipboard.readText());
    assert.match(copied, /^Knotty drawing element in knotty-drawings\/examples\/mapped-creation\.knot\n/);
    assert.match(copied, /circle · scene key "\d+(\.\d+)*" · svg › /);
    assert.match(copied, /line +\d+: .*radius = 24.*← .*r/);
    await page.locator("#stage svg").first().click({position: { x: 4, y: 4 }});
    await page.locator("#add-circle").click();
    await page.waitForFunction(() => shapeTool?.ready);
    const points = await page.locator("#stage svg").first().evaluate(svg =>
      [280, 300].map(x => {
        const p = new DOMPoint(x, 200).matrixTransform(svg.getScreenCTM());
        return { x: p.x, y: p.y };
      }));
    await page.mouse.move(points[0].x, points[0].y);
    await page.mouse.down();
    await page.mouse.move(points[1].x, points[1].y, { steps: 5 });
    await page.mouse.up();
    await page.waitForFunction(() => document.querySelectorAll("#stage svg circle").length === 3);
    assert((await code.innerText()).replaceAll("\u00a0", " ").includes("growMap circleFromInput dots"));
    await page.locator("#undo-edit").click();
    await page.waitForFunction(() => document.querySelectorAll("#stage svg circle").length === 2);
    await page.setViewportSize({ width: 390, height: 844 });
    await page.reload();
    await page.locator("#stage svg").first().waitFor();
    assert((await page.locator("#canvas").boundingBox()).width > 300);
    assert(await page.locator("#properties-panel").isHidden());
    assert(await page.locator("#tree-panel").isHidden());
    assert((await page.locator("#source-editor").boundingBox()).height > 100);
    await page.goto(base + "tangle/?definition=Garden");
    await page.locator(".import-node").first().hover();
    await page.locator("#port-tip", { hasText: "Finite maps with ordered keys" }).waitFor();
    await page.goto(base + "tangle/?definition=incomplete_case");
    await page.getByText("⚠ Incomplete match").waitFor();
    const stories = page.locator("#stories a");
    assert.equal(await stories.count(), 97);
    await stories.filter({ hasText: "unreachable case" }).click();
    await page.getByText("⚠ Unreachable arm").waitFor();
    // Wheel zooms about the cursor; the middle button pans.
    const viewport = page.locator("#viewport");
    const box = await viewport.boundingBox();
    const scale = () => page.locator("#board").evaluate(b => b.getBoundingClientRect().width / b.offsetWidth);
    const at = { x: box.x + box.width * 0.4, y: box.y + box.height * 0.4 };
    const under = () => page.evaluate(({ x, y }) => {
      const b = document.querySelector("#board"), r = b.getBoundingClientRect(), s = r.width / b.offsetWidth;
      return [(x - r.left) / s, (y - r.top) / s];
    }, at);
    const anchor = await under(), zoomBefore = await scale();
    await page.mouse.move(at.x, at.y);
    await page.mouse.wheel(0, -400);
    await page.waitForFunction(s => {
      const b = document.querySelector("#board");
      return b.getBoundingClientRect().width / b.offsetWidth > s * 1.5;
    }, zoomBefore);
    const anchored = await under();
    assert(Math.hypot(anchored[0] - anchor[0], anchored[1] - anchor[1]) < 2, `${anchor} → ${anchored}`);
    assert.equal(await page.locator("#fit").textContent(), "Fit graph");
    const scrolled = () => viewport.evaluate(v => [v.scrollLeft, v.scrollTop]);
    const [left, top] = await scrolled();
    await page.mouse.down({ button: "middle" });
    await page.mouse.move(at.x - 60, at.y - 40, { steps: 3 });
    await page.mouse.up({ button: "middle" });
    const [panLeft, panTop] = await scrolled();
    assert(Math.abs(panLeft - left - 60) < 2 && Math.abs(panTop - top - 40) < 2, `${left},${top} → ${panLeft},${panTop}`);
    await page.locator("#fit").click();
    assert(await scale() <= 1);
    // Saved source is read-only Monaco and follows the chosen story.
    const saved = page.locator("aside #source .monaco-editor");
    await saved.locator(".view-lines").waitFor();
    await page.waitForFunction(() => /unreachable_case/.test(document.querySelector("aside #source .view-lines")?.innerText));
    assert((await saved.boundingBox()).height > 40);
    await stories.filter({ hasText: "incomplete case" }).click();
    await page.waitForFunction(() => /incomplete_case/.test(document.querySelector("aside #source .view-lines")?.innerText));
    // Story source is editable: the graph follows valid edits, errors are marked, Reset restores.
    await page.goto(base + "tangle/?definition=operators");
    const storyLines = page.locator("aside #source .view-lines");
    await storyLines.waitFor();
    await page.getByRole("heading", { name: "Story source" }).waitFor();
    const literals = () => page.locator("#board input.literal").evaluateAll(inputs => inputs.map(i => i.value));
    assert.deepEqual(await literals(), ["3"]);
    const storyWord = async (word, typed) => {
      await page.locator("aside #source .view-line span span", { hasText: new RegExp(`^${word}$`) }).last().dblclick();
      await page.keyboard.type(typed);
    };
    await storyWord("3", "7");
    await page.waitForFunction(() => [...document.querySelectorAll("#board input.literal")].some(i => i.value === "7"));
    await page.getByRole("button", { name: "Reset story" }).waitFor();
    await storyWord("7", "(");
    await page.locator("aside #source .squiggly-error").first().waitFor();
    await page.locator("#status.error").waitFor();
    assert.deepEqual(await literals(), ["7"]);
    await page.getByRole("button", { name: "Reset story" }).click();
    await page.waitForFunction(() => [...document.querySelectorAll("#board input.literal")].map(i => i.value).join() === "3");
    await page.locator("aside #source .squiggly-error").waitFor({ state: "detached" });
    assert.match((await storyLines.innerText()).replaceAll("\u00a0", " "), /b \* 3/);
    // The source pane divider resizes the aside, is remembered and resets on double-click.
    assert(await page.locator("#aside-handle").isHidden(), "no divider at phone width");
    await page.setViewportSize({ width: 1440, height: 960 });
    const asideWidth = () => page.locator("aside").evaluate(a => a.getBoundingClientRect().width);
    const asideBefore = await asideWidth();
    // The divider follows the pane once the wider layout settles.
    const aligned = () => page.waitForFunction(() => {
      const handle = document.querySelector("#aside-handle").getBoundingClientRect();
      return handle.width && Math.abs(handle.left + handle.width / 2 - document.querySelector("aside").getBoundingClientRect().left) < 2;
    });
    await aligned();
    const divider = await page.locator("#aside-handle").boundingBox();
    await page.mouse.move(divider.x + 4, divider.y + 300);
    await page.mouse.down();
    await page.mouse.move(divider.x + 4 - 150, divider.y + 300, { steps: 5 });
    await page.mouse.up();
    assert(Math.abs(await asideWidth() - asideBefore - 150) < 3, `${asideBefore} → ${await asideWidth()}`);
    await page.reload();
    await page.locator("aside #source .view-lines").waitFor();
    assert(Math.abs(await asideWidth() - asideBefore - 150) < 3);
    await aligned();
    await page.locator("#aside-handle").dblclick();
    assert(Math.abs(await asideWidth() - asideBefore) < 3);
    assert.deepEqual(errors, []);
    console.log("Static drawing, live Monaco, preview/cancel/accept/undo, mobile and storybook checks passed.");
  } finally { await browser.close(); }
})().catch(error => { console.error(error); process.exitCode = 1; }).finally(() => server.close());
