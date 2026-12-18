// End-to-end check: the real server and UI against a fake Twinkly string
// and a fake AI endpoint.
// Needs `npm run build` and a built backend (GLIMMER_BIN, default backend/target/debug/glimmer).
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdtempSync, mkdirSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { chromium } from "playwright";
import { startFakeTwinkly } from "./fake-twinkly.mjs";
import { startFakeAi } from "./fake-ai.mjs";
import { startFakeLifx } from "./fake-lifx.mjs";

const port = 3190;
const origin = `http://127.0.0.1:${port}`;
const bin = process.env.GLIMMER_BIN ?? "backend/target/debug/glimmer";
const data = mkdtempSync(join(tmpdir(), "glimmer-verify-"));
const shots = "test-results";
mkdirSync(shots, { recursive: true });

const fake = startFakeTwinkly({ port: 8099, leds: 210, rgbw: true });
const ai = startFakeAi({ port: 8097 });
const lifx = await startFakeLifx({ port: 56701, quiet: true });
const server = spawn(bin, [], {
  env: {
    ...process.env,
    GLIMMER_DATA_DIR: data,
    GLIMMER_DEV_LOGIN: "1",
    GLIMMER_ORIGIN: origin,
    GLIMMER_BIND: `127.0.0.1:${port}`,
    GLIMMER_STATIC_DIR: "dist",
    // Never the real AI endpoint, whatever the environment says.
    GLIMMER_AI_URL: "http://127.0.0.1:8097/v1",
    GLIMMER_AI_KEY: "",
    GLIMMER_AI_MODEL: "fake",
    // Scans read a made-up scene, not the browser's stand-in camera.
    GLIMMER_FAKE_CAMERA: "1",
    RUST_LOG: "glimmer=warn",
  },
  stdio: ["ignore", "inherit", "inherit"],
});
// Never leave the server behind (it would keep this script's output open).
process.on("exit", () => server.kill());

async function until(what, f, ms = 15000) {
  const start = Date.now();
  for (;;) {
    try {
      const v = await f();
      if (v) return v;
    } catch {}
    if (Date.now() - start > ms)
      throw new Error(`Timed out waiting for ${what}`);
    await delay(150);
  }
}

/** Fraction of a canvas's pixels that are lit. */
async function litFraction(page, selector) {
  return page.$eval(selector, (canvas) => {
    const ctx = canvas.getContext("2d");
    const { data } = ctx.getImageData(0, 0, canvas.width, canvas.height);
    let lit = 0;
    for (let i = 0; i < data.length; i += 4)
      if (data[i] + data[i + 1] + data[i + 2] > 120) lit++;
    return lit / (data.length / 4);
  });
}

const browser = await chromium.launch({
  executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE || undefined,
  // A stand-in camera, granted without asking: scanning a map opens it.
  args: [
    "--use-fake-device-for-media-stream",
    "--use-fake-ui-for-media-stream",
  ],
});
let failed = false;
try {
  // Startup checks every built-in script, which takes a while on a busy
  // machine with a debug build.
  await until(
    "the server",
    async () => (await fetch(`${origin}/api/ready`)).ok,
    60000,
  );
  const context = await browser.newContext({
    viewport: { width: 1280, height: 900 },
    deviceScaleFactor: 1,
  });
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  page.on(
    "console",
    (m) => m.type() === "error" && errors.push(m.text().slice(0, 200)),
  );
  page.on(
    "response",
    (r) => r.status() >= 400 && errors.push(`${r.status()} ${r.url()}`),
  );

  await page.goto(origin);
  await page.getByRole("button", { name: "Sign in for development" }).click();
  await page.getByText("No lights yet").waitFor();

  // Add the fake string.
  await page.getByRole("button", { name: "Add a device" }).click();
  await page.getByLabel("Name").fill("Test curtain");
  await page.getByLabel("IP address").fill("127.0.0.1:8099");
  await page.getByRole("button", { name: "Add", exact: true }).click();
  await page.getByRole("switch", { name: "Test curtain power" }).waitFor();

  // The gear opens the light's settings page, with its string's.
  await page.getByRole("link", { name: "Test curtain settings" }).click();
  await page.getByText("210 RGBW LEDs").waitFor();
  assert.equal(new URL(page.url()).pathname, "/lights/Test%20curtain/settings");
  await page.getByRole("slider", { name: "Effect size" }).waitFor();
  assert.ok(
    (
      await page.getByRole("combobox", { name: "Positions" }).textContent()
    ).includes("Along its length"),
    "positions offer along its length",
  );
  await page.screenshot({ path: `${shots}/settings.png`, fullPage: true });
  await page.goto(origin);

  // Turn it on from the overview.
  await page.getByRole("switch", { name: "Test curtain power" }).click();
  await until("realtime frames", () => fake.state.frames > 20);
  assert.equal(fake.state.mode, "rt");
  await until(
    "a lit mirror",
    async () => (await litFraction(page, "main canvas:nth-of-type(2)")) > 0.01,
  );
  await page.screenshot({ path: `${shots}/lights.png`, fullPage: true });

  // Verify the real engine/API and the settings UI reflect a local UDP send.
  const startup = await until("startup UDP diagnostics", async () => {
    const status = (
      await (await page.request.get(`${origin}/api/state`)).json()
    ).status;
    const sample = Object.values(status)[0]?.startup;
    return sample?.locallySentFrames > 0 && sample;
  });
  assert.ok(Number.isFinite(startup.firstLocalSendMs));
  assert.equal(
    startup.attemptedFrames,
    startup.locallySentFrames + startup.notReadyFrames + startup.failedFrames,
  );
  await page.getByRole("link", { name: "Test curtain settings" }).click();
  await page.getByText("Last playback start", { exact: true }).waitFor();
  await page.getByText(/ms after start/).waitFor();
  await page.getByText("Rendered / sent locally", { exact: true }).waitFor();
  const traceLink = page.getByRole("link", { name: "Download playback trace" });
  const traceUrl = new URL(await traceLink.getAttribute("href"), origin);
  assert.equal((await fetch(traceUrl)).status, 401);
  const [download] = await Promise.all([
    page.waitForEvent("download"),
    traceLink.click(),
  ]);
  const trace = JSON.parse(readFileSync(await download.path(), "utf8"));
  assert.equal(
    download.suggestedFilename(),
    `${trace.controller}-playback.json`,
  );
  assert.ok(
    trace.control.some((r) => r.phase === "verify" && r.error === null),
  );
  assert.ok(
    trace.frames.some(
      (f) =>
        f.outcome === "sent" && f.packetsSent === 1 && f.localSendGapUs > 0,
    ),
  );
  assert.ok(trace.changes[0].effect);
  assert.ok(trace.frames[0].atUs >= trace.changes[0].requestedAtUs);
  assert.ok(trace.capturedAtUs >= trace.frames.at(-1).atUs);
  assert.ok(!JSON.stringify(trace).includes("fakefake"));
  await page.getByText(/^\d+\.\d \/ \d+\.\d fps$/).waitFor();
  for (const [width, height, file] of [
    [390, 844, "playback-phone.png"],
    [1280, 900, "startup-diagnostics.png"],
  ]) {
    await page.setViewportSize({ width, height });
    await traceLink.evaluate((link) =>
      link.scrollIntoView({ block: "center" }),
    );
    await page.screenshot({ path: `${shots}/${file}` });
  }
  await page.goto(origin);

  // Pick an effect and change a setting on the light's page.
  await page.getByRole("heading", { name: "Test curtain" }).click();
  await page.getByRole("button", { name: /^Rainbow/ }).click();
  await page.getByText("Rainbow settings").waitFor();
  await delay(1500);
  await page.screenshot({ path: `${shots}/light.png`, fullPage: true });
  const lit = fake.state.lastFrame;
  assert.ok(lit && lit.some((b) => b > 0), "frames carry colour");

  // Save a preset and apply it.
  await page.getByRole("button", { name: "Save current look" }).click();
  await page.getByRole("dialog").getByLabel("Name").fill("Party");
  await page.getByRole("button", { name: "Save preset" }).click();
  await page.getByRole("button", { name: "Party", exact: true }).waitFor();

  // A preset needs no name: an empty one is numbered.
  const presetNamed = async (name) =>
    (await (await page.request.get(`${origin}/api/state`)).json()).presets.find(
      (p) => p.name === name,
    );
  await page.getByRole("button", { name: "Save current look" }).click();
  await page.getByRole("button", { name: "Save preset" }).click();
  await page.getByRole("button", { name: "Preset 1", exact: true }).waitFor();
  // "Name it with AI" saves it as the next number and closes the dialog at
  // once; the AI's name, from a picture of the look, replaces it.
  await page.getByRole("button", { name: "Save current look" }).click();
  await page.getByRole("dialog").getByText("Preset 2").first().waitFor();
  await page.screenshot({ path: `${shots}/preset-dialog.png` });
  const askedAt = Date.now();
  await page.getByRole("button", { name: "Name it with AI" }).click();
  await page.getByRole("dialog").waitFor({ state: "hidden", timeout: 1000 });
  assert.ok(Date.now() - askedAt < 1000, "the dialog closes at once");
  await page.getByRole("button", { name: "Preset 2", exact: true }).waitFor();
  assert.ok(await presetNamed("Preset 2"), "saved under its number first");
  await page.getByRole("button", { name: "Ember Glow", exact: true }).waitFor();
  assert.equal(await presetNamed("Preset 2"), undefined, "renamed");
  {
    const naming = ai.state.requests.filter((r) => r.kind === "name");
    assert.equal(naming.length, 1);
    assert.ok(naming[0].pngImage, "naming sends a PNG of the look");
    assert.ok(naming[0].text.includes("Rainbow"), "and the effect");
  }

  // A built-in look applies its params and colours as they are: settings
  // changed before go back to their defaults.
  {
    const lightUrl = `${origin}/api/fixtures/${encodeURIComponent("Test curtain")}/state`;
    const current = async () =>
      (await (await page.request.get(`${origin}/api/state`)).json()).fixtures[0]
        .state;
    const plasma = (
      await (await page.request.get(`${origin}/api/state`)).json()
    ).scripts.find((s) => s.id === "plasma");
    const [look] = plasma.meta.looks;
    assert.ok(look, "Plasma has looks");
    const tweaked = await page.request.post(lightUrl, {
      headers: { Origin: origin },
      data: {
        scriptId: "plasma",
        params: { speed: 1.9, scale: 7.5 },
        colors: ["#101010", "#202020", "#303030"],
      },
    });
    assert.ok(tweaked.ok(), "tweak a setting");
    await page.getByText("Plasma settings").waitFor();
    const looks = page.getByRole("group", { name: "Looks" });
    await looks.getByRole("button", { name: look.name, exact: true }).click();
    await until("the look", async () => {
      const s = await current();
      return JSON.stringify(s.look.params) === JSON.stringify(look.params);
    });
    assert.deepEqual((await current()).look.colors, look.colors);
    assert.equal((await current()).presetId, null);
    await until(
      "the look's chip to light up",
      async () =>
        (await looks
          .getByRole("button", { name: look.name, exact: true })
          .getAttribute("aria-pressed")) === "true",
    );
    await page
      .getByText("Plasma settings")
      .evaluate((h) => h.scrollIntoView({ block: "start" }));
    await delay(1000);
    await page.screenshot({ path: `${shots}/light-looks.png` });
    await looks.getByRole("button", { name: "Default", exact: true }).click();
    await until(
      "the defaults",
      async () => JSON.stringify((await current()).look.params) === "{}",
    );
    assert.deepEqual(
      (await current()).look.colors,
      plasma.meta.colors.map((c) => c.default),
    );

    // The settings shown can become the effect's own defaults: "Default"
    // then shows them, and new looks start from them, until reset.
    const plasmaInfo = async () =>
      (
        await (await page.request.get(`${origin}/api/state`)).json()
      ).scripts.find((s) => s.id === "plasma");
    await looks.getByRole("button", { name: look.name, exact: true }).click();
    await page.getByRole("button", { name: "Make these the defaults" }).click();
    await until(
      "own defaults",
      async () => (await plasmaInfo()).customDefaults,
    );
    assert.deepEqual(
      (await plasmaInfo()).meta.colors.map((c) => c.default),
      look.colors,
    );
    await until(
      "the Default chip to light up",
      async () =>
        (await looks
          .getByRole("button", { name: "Default", exact: true })
          .getAttribute("aria-pressed")) === "true",
    );
    await delay(500);
    await page.screenshot({ path: `${shots}/light-defaults.png` });
    const picked = await page.request.post(lightUrl, {
      headers: { Origin: origin },
      data: { params: {}, replaceParams: true },
    });
    assert.ok(picked.ok());
    for (const [k, v] of Object.entries(look.params))
      assert.equal((await current()).look.params[k], v, `own default ${k}`);
    await page.getByRole("button", { name: "Original defaults" }).click();
    await until("original defaults", async () => {
      const info = await plasmaInfo();
      return !info.customDefaults;
    });
    await looks.getByRole("button", { name: "Default", exact: true }).click();
    await until(
      "the defaults",
      async () => JSON.stringify((await current()).look.params) === "{}",
    );

    // Ask AI for settings: proposed looks show as cards with live
    // previews, and nothing changes until one is tried or saved.
    const before = await current();
    await page
      .getByLabel("Ask AI for Plasma settings")
      .fill("warmer and slower");
    await page.getByRole("button", { name: "Ask AI" }).click();
    const suggestions = page.getByRole("region", { name: "AI suggestions" });
    await suggestions.getByText("Slow Ember").waitFor();
    await suggestions.getByText("Frosted Pine").waitFor();
    assert.equal(
      await suggestions.getByRole("button", { name: /^Try / }).count(),
      2,
      "the look without a name is left out",
    );
    assert.deepEqual(await current(), before, "nothing applied yet");
    await until(
      "lit suggestion previews",
      async () =>
        (await litFraction(
          page,
          'section[aria-label="AI suggestions"] canvas:nth-of-type(2)',
        )) > 0.01,
    );
    await suggestions.getByRole("button", { name: "Try Slow Ember" }).click();
    await until(
      "the suggestion on the light",
      async () => (await current()).look.colors[0] === "#ff7a1a",
    );
    await suggestions
      .getByRole("button", { name: "Save Frosted Pine as a preset" })
      .click();
    await until("the saved suggestion", () => presetNamed("Frosted Pine"));
    assert.equal((await presetNamed("Frosted Pine")).look.scriptId, "plasma");
    await suggestions.evaluate((s) => s.scrollIntoView({ block: "center" }));
    await delay(1000);
    await page.screenshot({ path: `${shots}/light-ai-looks.png` });
  }

  // When the AI turns down pictures, naming asks again without one and
  // sends text only from then on.
  {
    const look = (await (await page.request.get(`${origin}/api/state`)).json())
      .fixtures[0].state.look;
    const nameOne = async () => {
      const saved = await page.request.post(`${origin}/api/presets`, {
        headers: { Origin: origin },
        data: { name: "", look },
      });
      const preset = await saved.json();
      assert.equal(preset.name, "Preset 2");
      const asked = await page.request.post(
        `${origin}/api/ai/name-preset/${preset.id}`,
        { headers: { Origin: origin } },
      );
      assert.ok(asked.ok(), `name-preset: ${await asked.text()}`);
      return preset.id;
    };
    ai.state.rejectImages = true;
    ai.state.nameDelayMs = 0;
    const before = ai.state.requests.length;
    await nameOne();
    await until("the text-only name", () => presetNamed("Quiet Harbour"));
    assert.deepEqual(
      ai.state.requests.slice(before).map((r) => r.hasImage),
      [true, false],
      "one try with the picture, then without",
    );
    await nameOne();
    await until("another name", () => presetNamed("Velvet Dusk"));
    assert.deepEqual(
      ai.state.requests.slice(before + 2).map((r) => r.hasImage),
      [false],
      "no more pictures",
    );
  }

  // Transitions: a slot can hold several, shuffled; old clients send one.
  const curtainUrl = `${origin}/api/fixtures/${encodeURIComponent("Test curtain")}`;
  const getFixture = async () =>
    (await (await page.request.get(`${origin}/api/state`)).json()).fixtures[0]
      .fixture;
  const getState = async () =>
    (await page.request.get(`${origin}/api/state`)).json();
  const fixture = await getFixture();
  // New lights follow the transitions for all lights.
  assert.deepEqual(fixture.transitions, { on: null, off: null, change: null });
  const settings = (await getState()).settings;
  assert.ok(Array.isArray(settings.transitions.on), "slots are lists");
  const single = await page.request.put(curtainUrl, {
    headers: { Origin: origin },
    data: {
      ...fixture,
      transitions: {
        ...fixture.transitions,
        on: { scriptId: "fade", durationMs: 500 },
      },
    },
  });
  assert.ok(single.ok(), `single transition: ${await single.text()}`);
  assert.deepEqual((await getFixture()).transitions.on, [
    { scriptId: "fade", durationMs: 500, params: null },
  ]);
  // Two shuffled transitions for every light changing effect.
  const twoChanges = [
    { scriptId: "iris", durationMs: 400, params: { rim: 0.8 } },
    { scriptId: "push", durationMs: 400, params: { direction: "up" } },
  ];
  const putSettings = (transitions) =>
    page.request.put(`${origin}/api/settings`, {
      headers: { Origin: origin },
      data: { ...settings, transitions },
    });
  const shuffled = await putSettings({
    ...settings.transitions,
    change: twoChanges,
  });
  assert.ok(shuffled.ok(), `two transitions: ${await shuffled.text()}`);
  const unknown = await putSettings({
    ...settings.transitions,
    change: [{ scriptId: "no-such", durationMs: 400 }],
  });
  assert.equal(unknown.status(), 400, "unknown transitions are refused");
  {
    const s = await getState();
    assert.deepEqual(s.settings.transitions.change, twoChanges);
    // The light follows them: it has no list of its own.
    assert.equal(s.fixtures[0].fixture.transitions.change, null);
    assert.deepEqual(
      (await (await page.request.get(`${origin}/api/settings`)).json())
        .transitions.change,
      twoChanges,
    );
  }
  const framesBeforeSwitching = fake.state.frames;
  for (const scriptId of ["plasma", "aurora", "fire", "plasma", "rainbow"]) {
    const r = await page.request.post(`${curtainUrl}/state`, {
      headers: { Origin: origin },
      data: { scriptId },
    });
    assert.ok(r.ok(), `switch to ${scriptId}`);
    await delay(450);
  }
  await until(
    "frames while switching",
    () => fake.state.frames > framesBeforeSwitching + 40,
  );
  const afterSwitching = (
    await (await page.request.get(`${origin}/api/state`)).json()
  ).status;
  for (const s of Object.values(afterSwitching))
    assert.deepEqual(s.fixtureErrors, {}, "no transition errors");

  // Laid out along its length at double effect size, the curtain is a flat
  // strip running left to right, and it keeps streaming.
  {
    const before = await getFixture();
    const tooBig = await page.request.put(curtainUrl, {
      headers: { Origin: origin },
      data: { ...before, scale: 5 },
    });
    assert.equal(tooBig.status(), 400, "effect size out of range");
    const r = await page.request.put(curtainUrl, {
      headers: { Origin: origin },
      data: { ...before, layout: { kind: "along" }, scale: 2 },
    });
    assert.ok(r.ok(), `along its length: ${await r.text()}`);
    const entry = (await (await page.request.get(`${origin}/api/state`)).json())
      .fixtures[0];
    assert.equal(entry.fixture.scale, 2);
    const pts = entry.layout.points;
    assert.ok(
      pts.every((p) => p[1] === 0.5),
      "flat along its length",
    );
    // Strands hang left to right, so the first strand is at the start.
    assert.ok(pts[0][0] < 0.05 && pts[pts.length - 1][0] > 0.95);
    const frames = fake.state.frames;
    await until(
      "frames along its length",
      () => fake.state.frames > frames + 20,
    );
    const restored = await page.request.put(curtainUrl, {
      headers: { Origin: origin },
      data: { ...before, layout: before.layout, scale: 1 },
    });
    assert.ok(restored.ok(), "back to the mapped layout");
  }

  // A light with its own list keeps it when the shared one changes.
  const ownChange = [{ scriptId: "fade", durationMs: 300, params: null }];
  const own = await page.request.put(curtainUrl, {
    headers: { Origin: origin },
    data: {
      ...(await getFixture()),
      transitions: { on: null, off: null, change: ownChange },
    },
  });
  assert.ok(own.ok(), `own transitions: ${await own.text()}`);
  assert.ok(
    (await putSettings({ ...settings.transitions, change: twoChanges })).ok(),
  );
  assert.deepEqual((await getFixture()).transitions.change, ownChange);

  // Settings: "Use these on every light" makes it follow again.
  page.once("dialog", (d) => d.accept());
  await page.getByRole("link", { name: "Settings", exact: true }).click();
  await page.getByText("Test curtain uses its own.").waitFor();
  await page
    .getByRole("button", {
      name: "Use these for changing effect on every light",
    })
    .click();
  await until(
    "the light to follow the shared list",
    async () => (await getFixture()).transitions.change === null,
  );
  await page.getByText("Every light uses these.").nth(2).waitFor();
  await delay(1200);
  await page.screenshot({ path: `${shots}/app-settings.png`, fullPage: true });

  // The light's own list starts as a copy of the shared one.
  await page.goto(`${origin}/lights/Test%20curtain/settings`);
  await page
    .getByRole("switch", { name: "Turning on: same as all lights" })
    .click();
  await until(
    "an own list",
    async () => (await getFixture()).transitions.on?.length === 1,
  );
  // Add two to the "Turning on" list at once with the picker.
  await page.getByRole("button", { name: "Add transition" }).first().click();
  const picker = page.getByRole("dialog");
  await picker.getByRole("button", { name: /^Starburst/ }).click();
  await picker.getByRole("button", { name: /^Melt/ }).click();
  await picker.getByRole("button", { name: "Add 2 transitions" }).click();
  await until(
    "the added transitions",
    async () => (await getFixture()).transitions.on.length === 3,
  );
  await page.getByText(/Shuffles between these/).waitFor();
  await page
    .getByRole("heading", { name: "Transitions" })
    .evaluate((h) => h.scrollIntoView({ block: "center" }));
  await delay(1200);
  await page.screenshot({ path: `${shots}/transitions.png` });
  await page.getByRole("button", { name: "Add transition" }).first().click();
  await page
    .getByRole("dialog")
    .getByRole("button", { name: /^Melt/ })
    .waitFor();
  await delay(1200);
  await page.screenshot({ path: `${shots}/transition-picker.png` });
  await page.keyboard.press("Escape");
  // "Remove all" asks first; saying no keeps the list.
  page.once("dialog", (d) => d.dismiss());
  await page.getByRole("button", { name: "Remove all" }).first().click();
  await delay(300);
  assert.equal((await getFixture()).transitions.on.length, 3);

  // Positions and effect size save from the light's settings page.
  {
    const before = await getFixture();
    await page
      .getByRole("combobox", { name: "Positions" })
      .selectOption("along");
    const size = page.getByRole("slider", { name: "Effect size" });
    await size.focus();
    for (let i = 0; i < 20; i++) await page.keyboard.press("ArrowRight");
    await page.getByText("2×", { exact: true }).waitFor();
    await page.getByRole("combobox", { name: "Group" }).selectOption("1");
    await page
      .getByRole("button", { name: "Save", exact: true })
      .first()
      .click();
    await until("the layout, size and group to save", async () => {
      const f = await getFixture();
      return f.layout.kind === "along" && f.scale === 2 && f.group === 1;
    });
    const noGroup = await page.request.put(curtainUrl, {
      headers: { Origin: origin },
      data: { ...(await getFixture()), group: 9 },
    });
    assert.equal(noGroup.status(), 400, "no such light group");
    assert.deepEqual(
      (await getFixture()).transitions.on.length,
      3,
      "saving the layout keeps the light's transitions",
    );
    const back = await page.request.put(curtainUrl, {
      headers: { Origin: origin },
      data: {
        ...(await getFixture()),
        layout: before.layout,
        scale: 1,
        group: 0,
      },
    });
    assert.ok(back.ok(), "back to the mapped layout");
  }

  // Editor: the preview renders server-side.
  await page.goto(`${origin}/effects/plasma`);
  await page.getByText("Try settings").waitFor();
  await until(
    "a lit preview",
    async () => (await litFraction(page, "main canvas:nth-of-type(2)")) > 0.01,
  );
  await page.screenshot({ path: `${shots}/editor.png`, fullPage: true });
  // Previews can also run on simulated grids, up to 50 × 50.
  const previewOptions = await page
    .getByRole("combobox", { name: "Preview on" })
    .locator("option")
    .allTextContents();
  assert.ok(
    !previewOptions.some((t) => t.includes("100")),
    "no 100 × 100 preview option",
  );
  await page
    .getByRole("combobox", { name: "Preview on" })
    .selectOption("grid:50x50");
  await delay(2000);
  assert.ok(
    (await litFraction(page, "main canvas:nth-of-type(2)")) > 0.01,
    "the grid preview is lit",
  );
  await page.screenshot({ path: `${shots}/editor-grid.png`, fullPage: true });

  // Create an effect from the template and save it.
  await page.goto(`${origin}/effects`);
  await page.getByRole("button", { name: "New", exact: true }).click();
  await page.getByRole("button", { name: "Start from code" }).click();
  await page.getByText("version 1").waitFor();

  // A picture becomes an effect that samples it.
  const png = Buffer.from(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==",
    "base64",
  );
  const uploaded = await page.request.post(`${origin}/api/images?name=Dots`, {
    headers: { Origin: origin, "Content-Type": "image/png" },
    data: png,
  });
  assert.ok(
    uploaded.ok(),
    `image upload: ${uploaded.status()} ${await uploaded.text()}`,
  );
  const imageEffect = await uploaded.json();
  assert.equal(imageEffect.meta.category, "Images");
  await page.goto(`${origin}/effects/${imageEffect.id}`);
  await page.getByText("Try settings").waitFor();

  // Custom includes user-created effects even when they have a category,
  // while All still counts each effect only once.
  await page.goto(`${origin}/effects`);
  await page.getByRole("button", { name: /^Custom \d+$/ }).click();
  await page
    .getByRole("button", { name: /^Custom \d+$/, pressed: true })
    .waitFor();
  await page.getByRole("button", { name: /^Dots\b/ }).waitFor();
  assert.equal(
    await page.getByRole("button", { name: /^Rainbow\b/ }).count(),
    0,
  );
  assert.equal(
    await page
      .getByRole("heading", { name: "Transitions", exact: true })
      .count(),
    0,
  );
  await page.getByRole("button", { name: /^All \d+$/ }).click();
  await page
    .getByRole("heading", { name: "Transitions", exact: true })
    .waitFor();

  // Movies: a looping effect is uploaded and played from the string.
  const state = await (await page.request.get(`${origin}/api/state`)).json();
  const device = state.devices[0];
  await page.request.put(`${origin}/api/devices/${device.id}`, {
    headers: { Origin: origin },
    data: { ...device, preferMovies: true },
  });
  await until(
    "a movie",
    () => fake.state.movies.length === 1 && fake.state.mode === "movie",
    20000,
  );

  // Playlists: two short entries take turns, streamed live even though the
  // string prefers movies (no movie per entry).
  const created = await page.request.post(`${origin}/api/playlists`, {
    headers: { Origin: origin },
    data: {
      name: "Test loop",
      shuffle: false,
      entries: [
        { scriptId: "rainbow", durationS: 2 },
        { scriptId: "plasma", durationS: 2 },
      ],
      // Its own transition between entries, instead of the light's.
      transitions: [{ scriptId: "water-drop", durationMs: 700, params: {} }],
    },
  });
  assert.ok(
    created.ok(),
    `playlist: ${created.status()} ${await created.text()}`,
  );
  const playlist = await created.json();
  assert.equal(playlist.transitions[0].scriptId, "water-drop");
  const fixtureUrl = `${origin}/api/fixtures/${encodeURIComponent("Test curtain")}`;
  const picked = await page.request.post(`${fixtureUrl}/state`, {
    headers: { Origin: origin },
    data: { playlist: playlist.id, power: true },
  });
  assert.ok(picked.ok(), `pick playlist: ${await picked.text()}`);
  assert.equal((await picked.json()).look.scriptId, "rainbow");
  const light = async () =>
    (await (await page.request.get(`${origin}/api/state`)).json()).fixtures[0];
  await until("live frames for the playlist", () => fake.state.mode === "rt");
  const framesBefore = fake.state.frames;
  await until("the next entry", async () => {
    const l = await light();
    return l.state.look.scriptId === "plasma" && l.playing?.entry === 1;
  });
  await until(
    "the first entry again",
    async () => (await light()).state.look.scriptId === "rainbow",
  );
  assert.equal((await light()).state.playlistId, playlist.id);
  assert.ok(fake.state.frames > framesBefore + 50, "the playlist streams");
  assert.equal(fake.state.mode, "rt", "still live");
  assert.equal(fake.state.movies.length, 1, "no movie uploaded per entry");
  const status = (await (await page.request.get(`${origin}/api/state`)).json())
    .status[device.id];
  assert.equal(status.output, "live");
  assert.ok(status.localFps > 0 && status.localFps <= status.fps);
  assert.equal(status.recorder, undefined);
  await until("playlist entry trace", async () => {
    const r = await page.request.get(traceUrl.href);
    assert.match(r.headers()["cache-control"], /no-store/);
    const changes = (await r.json()).changes.filter(
      (c) => c.playlist === playlist.id,
    );
    return (
      changes.length >= 3 &&
      changes[0].entry.index === 0 &&
      changes[1].entry.index === 1 &&
      changes[2].entry.startedAtMs > changes[0].entry.startedAtMs
    );
  });

  await page.goto(`${origin}/lights/Test%20curtain`);
  await page.getByText("Test loop").first().waitFor();
  await page.getByRole("button", { name: /^Playlists/ }).click();
  await page.getByRole("button", { name: /^Halloween/ }).waitFor();
  await delay(1500);
  await page.screenshot({
    path: `${shots}/light-playlist.png`,
    fullPage: true,
  });
  await page.goto(`${origin}/playlists`);
  await page.getByRole("button", { name: /^Christmas/ }).waitFor();
  await delay(1500);
  await page.screenshot({ path: `${shots}/playlists.png`, fullPage: true });
  // A playlist opens on its own page; it previews live on the light
  // playing it.
  await page.getByRole("button", { name: /^Test loop/ }).click();
  await page.getByText("Live: Test curtain is playing it.").waitFor();
  assert.equal(new URL(page.url()).pathname, `/playlists/${playlist.id}`);
  await page.locator("main").getByText("Rainbow").first().waitFor();
  await page.locator("main").getByText("Water drop").waitFor();
  await page.getByRole("button", { name: "Playing on Test curtain" }).waitFor();
  await delay(2000);
  await page.screenshot({ path: `${shots}/playlist.png`, fullPage: true });
  await page
    .getByText("Transitions between effects")
    .evaluate((h) => h.scrollIntoView({ block: "center" }));
  await delay(1000);
  await page.screenshot({ path: `${shots}/playlist-transitions.png` });
  await page.getByRole("button", { name: "Add effect" }).click();
  await delay(1500);
  await page.screenshot({ path: `${shots}/playlist-editor.png` });

  // "New" opens an empty playlist page; saving gives it its own.
  await page.goto(`${origin}/playlists`);
  await page.getByRole("button", { name: "New", exact: true }).click();
  await page.getByRole("heading", { name: "New playlist" }).waitFor();
  await page.getByLabel("Name").fill("Evening");
  await page.getByRole("button", { name: "Add effect" }).click();
  await page.getByRole("button", { name: /^Basics \d/ }).click();
  await page.getByRole("button", { name: /^Rainbow/ }).click();
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await page.getByRole("heading", { name: "Evening" }).waitFor();
  assert.equal(new URL(page.url()).pathname, "/playlists/evening");
  assert.equal(
    (await getState()).playlists.find((p) => p.id === "evening").entries[0]
      .scriptId,
    "rainbow",
  );
  // An entry can use one of its effect's looks.
  {
    const rainbow = (await getState()).scripts.find((s) => s.id === "rainbow");
    const look = rainbow.meta.looks.at(-1);
    await page
      .getByRole("combobox", { name: "Rainbow preset" })
      .selectOption(`look:${look.name}`);
    await page.getByRole("button", { name: "Save", exact: true }).click();
    await until("the entry's look", async () => {
      const [e] = (await getState()).playlists.find(
        (p) => p.id === "evening",
      ).entries;
      return (
        e.presetId === null &&
        JSON.stringify(e.params) === JSON.stringify(look.params) &&
        JSON.stringify(e.colors) === JSON.stringify(look.colors)
      );
    });
    assert.equal(
      await page.getByRole("combobox", { name: "Rainbow preset" }).inputValue(),
      `look:${look.name}`,
    );
  }

  // "Stop playlist" keeps the effect on now, without the playlist.
  await page.goto(`${origin}/lights/Test%20curtain`);
  await page.getByRole("button", { name: "Stop playlist" }).click();
  await until(
    "the playlist to stop",
    async () => (await light()).state.playlistId === null,
  );
  // Picking an effect ends a playlist too.
  await page.request.post(`${fixtureUrl}/state`, {
    headers: { Origin: origin },
    data: { playlist: playlist.id },
  });
  const effect = await page.request.post(`${fixtureUrl}/state`, {
    headers: { Origin: origin },
    data: { scriptId: "rainbow" },
  });
  assert.equal((await effect.json()).playlistId, null);

  // "Play on" from the playlist's page puts it on the chosen light.
  await page.goto(`${origin}/playlists/evening`);
  await page.getByRole("button", { name: "Play on Test curtain" }).click();
  await until(
    "the playlist from its page",
    async () => (await light()).state.playlistId === "evening",
  );
  await page.getByRole("button", { name: "Playing on Test curtain" }).waitFor();

  // Create with AI: the proposal is reviewed first (the playlist and each
  // new preset), and only "Create" saves, new presets before the playlist.
  {
    await page.goto(`${origin}/playlists`);
    await page.getByRole("button", { name: "Create with AI" }).click();
    await page
      .getByLabel("Describe the playlist")
      .fill("Cosy autumn evening, 4 effects, slow");
    const playlistsBefore = (await getState()).playlists.length;
    await page.getByRole("button", { name: "Propose", exact: true }).click();
    await page.getByRole("heading", { name: "New presets" }).waitFor();
    assert.equal(
      await page.getByLabel("Playlist name").inputValue(),
      "Cosy Autumn Evening",
    );
    await page.getByText(/no-such-effect.*no such effect/).waitFor();
    await page.getByText("New preset Autumn Hearth").waitFor();
    await page
      .getByRole("checkbox", { name: "Create the preset Autumn Hearth" })
      .waitFor();
    assert.equal((await getState()).playlists.length, playlistsBefore);
    assert.equal(
      await presetNamed("Autumn Hearth"),
      undefined,
      "nothing saved yet",
    );
    await delay(1500);
    await page.screenshot({ path: `${shots}/ai-playlist.png`, fullPage: true });
    await page.getByRole("button", { name: "Create (2 changes)" }).click();
    await page.getByRole("heading", { name: "Cosy Autumn Evening" }).waitFor();
    const made = (await getState()).playlists.find(
      (p) => p.name === "Cosy Autumn Evening",
    );
    assert.ok(made, "the playlist exists");
    assert.equal(new URL(page.url()).pathname, `/playlists/${made.id}`);
    assert.equal(made.entries.length, 3);
    assert.equal(made.autoEnabled, false);
    const hearth = await presetNamed("Autumn Hearth");
    assert.ok(hearth, "the new preset exists");
    assert.ok(
      made.entries.some((e) => e.presetId === hearth.id),
      "the playlist uses the new preset",
    );
    // Discard saves nothing.
    await page.goto(`${origin}/playlists/new/ai`);
    await page.getByLabel("Describe the playlist").fill("Something else");
    await page.getByRole("button", { name: "Propose", exact: true }).click();
    await page.getByRole("heading", { name: "New presets" }).waitFor();
    await page.getByRole("button", { name: "Discard" }).click();
    await page.getByRole("heading", { name: "Playlists" }).waitFor();
    assert.equal((await getState()).playlists.length, playlistsBefore + 1);
    assert.equal(
      (await getState()).presets.filter((p) =>
        p.name.startsWith("Autumn Hearth"),
      ).length,
      1,
    );
  }

  // Turning off fades out live and switches the string off.
  await page.goto(origin);
  await page.getByRole("switch", { name: "Test curtain power" }).click();
  await until("off", () => fake.state.mode === "off");

  // Phone layout.
  await page.setViewportSize({ width: 390, height: 844 });
  await page.screenshot({ path: `${shots}/lights-phone.png`, fullPage: true });
  await page.goto(`${origin}/lights/Test%20curtain`);
  await page.getByText("Rainbow settings").waitFor();
  await page.screenshot({ path: `${shots}/light-phone.png`, fullPage: true });
  await page
    .getByRole("heading", { name: "Effect", exact: true })
    .evaluate((h) => h.scrollIntoView({ block: "center" }));
  await page.screenshot({ path: `${shots}/light-phone-effects.png` });
  await page.goto(`${origin}/lights/Test%20curtain/settings`);
  await page.getByText("210 RGBW LEDs").waitFor();
  await delay(1000);
  await page.screenshot({
    path: `${shots}/light-settings-phone.png`,
    fullPage: true,
  });
  await page
    .getByRole("heading", { name: "Transitions" })
    .evaluate((h) => h.scrollIntoView({ block: "start" }));
  await delay(1000);
  await page.screenshot({ path: `${shots}/transitions-phone.png` });
  await page.goto(`${origin}/settings`);
  await page.getByText("Transitions for all lights").waitFor();
  await delay(1000);
  await page.screenshot({
    path: `${shots}/app-settings-phone.png`,
    fullPage: true,
  });
  await page.goto(`${origin}/effects/snowfall`);
  await page.getByText("Try settings").waitFor();
  await page.getByRole("button", { name: "View the code" }).waitFor();
  await page.screenshot({ path: `${shots}/editor-phone.png`, fullPage: true });
  // The AI's suggestions and playlist review on a phone.
  await page.getByLabel("Ask AI for Snowfall settings").fill("colder");
  await page.getByRole("button", { name: "Ask AI" }).click();
  const phoneSuggestions = page.getByRole("region", { name: "AI suggestions" });
  await phoneSuggestions.getByText("Slow Ember").waitFor();
  await phoneSuggestions.evaluate((s) => s.scrollIntoView({ block: "center" }));
  await delay(1500);
  await page.screenshot({ path: `${shots}/editor-ai-looks-phone.png` });
  await page.goto(`${origin}/lights/Test%20curtain`);
  await page.getByText("Rainbow settings").waitFor();
  await page.getByRole("button", { name: "Save current look" }).click();
  await page.getByRole("dialog").getByText("Name it with AI").waitFor();
  await page.screenshot({ path: `${shots}/preset-dialog-phone.png` });
  await page.keyboard.press("Escape");
  await page.getByLabel("Ask AI for Rainbow settings").fill("warmer");
  await page.getByRole("button", { name: "Ask AI" }).click();
  await phoneSuggestions.getByText("Frosted Pine").waitFor();
  await phoneSuggestions.evaluate((s) => s.scrollIntoView({ block: "center" }));
  await delay(1500);
  await page.screenshot({ path: `${shots}/light-ai-looks-phone.png` });
  await page.goto(`${origin}/playlists/new/ai`);
  await page.getByLabel("Describe the playlist").fill("Cosy autumn evening");
  await page.getByRole("button", { name: "Propose", exact: true }).click();
  await page.getByRole("heading", { name: "New presets" }).waitFor();
  await delay(1500);
  await page.screenshot({
    path: `${shots}/ai-playlist-phone.png`,
    fullPage: true,
  });
  await page.goto(`${origin}/playlists`);
  await page.getByRole("button", { name: /^Christmas/ }).waitFor();
  await delay(1500);
  await page.screenshot({ path: `${shots}/playlists-phone.png` });
  await page.getByRole("button", { name: /^Christmas/ }).click();
  await page.getByText("Start by itself").waitFor();
  await delay(1500);
  await page.screenshot({ path: `${shots}/playlist-editor-phone.png` });
  await page.screenshot({
    path: `${shots}/playlist-editor-phone-full.png`,
    fullPage: true,
  });
  // Installed from the browser, the app opens in its own window.
  const manifest = await page.request.get(`${origin}/manifest.webmanifest`);
  assert.equal((await manifest.json()).display, "standalone");
  assert.ok(
    (await page.request.get(`${origin}/icon-512.png`)).ok(),
    "app icon",
  );

  // Only cards on screen get thumbnails streamed.
  const thumbs = new Set();
  page.on("websocket", (ws) => {
    if (!ws.url().endsWith("/api/gallery")) return;
    ws.on("framereceived", ({ payload }) => {
      if (typeof payload === "string") return;
      thumbs.add(payload.subarray(1, 1 + payload[0]).toString());
    });
  });
  await page.goto(`${origin}/effects`);
  await delay(1500);
  thumbs.clear();
  await delay(1000);
  const effectCount = state.scripts.filter((s) => s.kind === "effect").length;
  assert.ok(
    thumbs.size > 0 && thumbs.size < effectCount / 2,
    `streamed ${thumbs.size} of ${effectCount} thumbnails`,
  );
  await page.screenshot({ path: `${shots}/effects-phone.png` });
  // Seasonal effects are grouped by season.
  await page.getByRole("button", { name: /^Seasonal/ }).click();
  await page.getByRole("heading", { name: /^Christmas/ }).waitFor();
  await page.getByRole("heading", { name: /^Juhannus/ }).waitFor();
  await page.screenshot({ path: `${shots}/effects-seasonal-phone.png` });
  await page.getByRole("button", { name: /^All/ }).click();

  // A hidden tab drops its frame streams and picks them up when shown again
  // (this page has two galleries: effects and transitions).
  const sockets = [];
  page.on("websocket", (ws) => sockets.push(ws));
  const open = (path) =>
    sockets.filter((ws) => ws.url().endsWith(path) && !ws.isClosed()).length;
  const setHidden = (hidden) =>
    page.evaluate((hidden) => {
      Object.defineProperty(document, "hidden", {
        configurable: true,
        get: () => hidden,
      });
      document.dispatchEvent(new Event("visibilitychange"));
    }, hidden);
  await page.reload();
  await until(
    "streams open",
    () => open("/api/live") === 1 && open("/api/gallery") === 2,
  );
  await setHidden(true);
  await until(
    "hidden tab streams closed",
    () => !open("/api/live") && !open("/api/gallery"),
  );
  await delay(2500);
  assert.equal(open("/api/live") + open("/api/gallery"), 0, "stay closed");
  await setHidden(false);
  await until(
    "shown tab streams reopened",
    () => open("/api/live") === 1 && open("/api/gallery") === 2,
  );

  // Splitting a staircase string into lights: the map shows each light's LEDs
  // where they hang and points out a split that is one LED off, all without
  // touching the string. (It stays off, so its UDP port goes unused.)
  const stairs = startFakeTwinkly({
    port: 8098,
    leds: 210,
    rgbw: false,
    udpPort: 7778,
    layout: "staircase",
  });
  try {
    await page.setViewportSize({ width: 1280, height: 900 });
    await page.goto(origin);
    await page.getByRole("button", { name: "Add a device" }).click();
    await page.getByLabel("Name").fill("Staircase");
    await page.getByLabel("IP address").fill("127.0.0.1:8098");
    await page.getByRole("button", { name: "Add", exact: true }).click();
    await page.getByRole("switch", { name: "Staircase power" }).waitFor();
    await page.getByRole("link", { name: "Staircase settings" }).click();
    const settings = page.locator("main");
    await settings.getByText("210 RGB LEDs").waitFor();
    await settings.getByRole("button", { name: "Split off a part" }).click();
    const split = page.getByRole("dialog", { name: "Split off a part" });
    // The suggested point (LED 105, the middle) is right; one lower leaves
    // the lower flight's last LED in the new light.
    await split.getByRole("button", { name: "Split point one lower" }).click();
    await split.getByLabel("Name of the new light").fill("Staircase upper");
    await split
      .getByText("LED 104 sits apart from the rest of Staircase upper")
      .waitFor();
    await page.screenshot({ path: `${shots}/split.png` });
    await split.getByRole("button", { name: "Split", exact: true }).click();
    await split.waitFor({ state: "detached" });

    const lights = async () =>
      Object.fromEntries(
        (await (await page.request.get(`${origin}/api/state`)).json()).fixtures
          .filter((f) => f.fixture.deviceId === "staircase")
          .map((f) => [f.fixture.id, [f.fixture.start, f.fixture.count]]),
      );
    assert.deepEqual(await lights(), {
      Staircase: [0, 104],
      "Staircase upper": [104, 106],
    });
    const hint = settings.getByText(
      "LED 104 sits apart from the rest of Staircase upper — it may belong to Staircase.",
    );
    await hint.waitFor();
    // Tapping an LED names it and its light.
    const led = settings.locator('[data-led="104"]');
    await led.scrollIntoViewIfNeeded();
    const box = await led.boundingBox();
    await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
    await settings.getByText("LED 104 · Staircase upper").waitFor();
    await page.screenshot({ path: `${shots}/split-hint.png` });

    // One tap moves the boundary back (shown before saving).
    await settings
      .getByRole("button", { name: "Move it to Staircase", exact: true })
      .click();
    await hint.waitFor({ state: "detached" });
    await settings.getByText("ends 104 · starts 105").waitFor();
    await settings.getByRole("button", { name: "Save split" }).click();
    await until(
      "the boundary at LED 105",
      async () =>
        JSON.stringify(await lights()) ===
        JSON.stringify({ Staircase: [0, 105], "Staircase upper": [105, 105] }),
    );
    await settings.getByRole("button", { name: "Save split" }).waitFor({
      state: "detached",
    });

    // Single-LED moves preview live and can be undone.
    await settings
      .getByRole("button", {
        name: "Move the boundary between Staircase and Staircase upper one LED up",
      })
      .click();
    await settings
      .getByText("LED 105 sits apart from the rest of Staircase")
      .waitFor();
    await page.setViewportSize({ width: 390, height: 844 });
    await delay(2600); // let the toasts fade
    await settings
      .getByText("LED 105 sits apart")
      .evaluate((e) => e.scrollIntoView({ block: "center" }));
    await page.screenshot({ path: `${shots}/split-hint-phone.png` });
    await settings
      .getByRole("img", { name: /Map of the string/ })
      .evaluate((e) => e.scrollIntoView({ block: "center" }));
    await page.screenshot({ path: `${shots}/split-map-phone.png` });
    await settings.getByRole("button", { name: "Undo", exact: true }).click();
    await settings.getByRole("button", { name: "Edit exact ranges" }).click();
    await settings
      .getByLabel("Staircase upper first LED")
      .evaluate((e) => e.scrollIntoView({ block: "center" }));
    await page.screenshot({ path: `${shots}/split-exact-phone.png` });
    await settings.getByRole("button", { name: "Split off a part" }).click();
    await split.getByLabel("Name of the new light").waitFor();
    await delay(2600);
    await page.screenshot({ path: `${shots}/split-phone.png` });
    await page.keyboard.press("Escape");
    assert.deepEqual(await lights(), {
      Staircase: [0, 105],
      "Staircase upper": [105, 105],
    });
    // Along its length, the upper flight (climbing right to left) becomes a
    // flat strip from its bottom step to its top.
    const upperUrl = `${origin}/api/fixtures/${encodeURIComponent("Staircase upper")}`;
    const upperEntry = async () =>
      (
        await (await page.request.get(`${origin}/api/state`)).json()
      ).fixtures.find((f) => f.fixture.id === "Staircase upper");
    const along = await page.request.put(upperUrl, {
      headers: { Origin: origin },
      data: {
        ...(await upperEntry()).fixture,
        layout: { kind: "along" },
        scale: 2,
      },
    });
    assert.ok(along.ok(), `staircase along its length: ${await along.text()}`);
    const steps = (await upperEntry()).layout.points;
    assert.ok(
      steps.every((p) => p[1] === 0.5),
      "flat along its length",
    );
    assert.ok(
      steps.every((p, i) => i === 0 || p[0] > steps[i - 1][0]),
      "in order up the stairs",
    );
    assert.equal(stairs.state.frames, 0, "nothing streamed to the staircase");
  } finally {
    stairs.close();
  }

  // LIFX: add a Candle, paint its 26 zones with a warm white, then switch it
  // off. The fake records exactly what the bulb was sent.
  await page.goto(origin);
  await page.getByRole("button", { name: "Add a device" }).click();
  await page.getByLabel("Device type").selectOption("lifx");
  await page.getByLabel("Name").fill("Candle");
  await page.getByLabel("IP address").fill("127.0.0.1:56701");
  await page.getByRole("button", { name: "Add", exact: true }).click();
  await page.getByRole("switch", { name: "Candle power" }).waitFor();
  const candle = (
    await (await page.request.get(`${origin}/api/state`)).json()
  ).devices.find((d) => d.id === "candle");
  assert.equal(candle.kind, "lifx");
  assert.equal(candle.ledCount, 26);
  assert.equal(candle.lifx.product, 57);
  const candleEntry = async () =>
    (
      await (await page.request.get(`${origin}/api/state`)).json()
    ).fixtures.find((f) => f.fixture.id === "Candle");
  assert.equal((await candleEntry()).layout.points.length, 26);
  const setCandle = (data) =>
    page.request.post(`${origin}/api/fixtures/Candle/state`, {
      headers: { Origin: origin },
      data,
    });
  assert.ok(
    (
      await setCandle({
        power: true,
        brightness: 1,
        scriptId: "solid",
        color: "#ffd9b0",
        transition_ms: 0,
      })
    ).ok(),
    "turn the candle on",
  );
  const zones = () => [lifx.state.colors[0], ...lifx.state.colors.slice(5, 30)];
  await until(
    "the candle to reach full brightness",
    async () =>
      lifx.state.frames > 2 &&
      zones().every(
        ([, saturation, brightness]) => saturation === 0 && brightness > 60000,
      ),
  );
  assert.ok(
    zones().every(([, saturation]) => saturation === 0),
    "every zone uses the white LEDs",
  );
  assert.ok(
    zones().every(([, , brightness]) => brightness > 60000),
    "every zone is at full brightness",
  );
  const kelvins = zones().map((z) => z[3]);
  const average = kelvins.reduce((a, b) => a + b, 0) / kelvins.length;
  assert.ok(
    kelvins.every((k) => Math.abs(k - average) <= 20) &&
      Math.abs(average - 4249) < 250,
    `warm white at ~4249 K, got ${kelvins.join(",")}`,
  );
  assert.ok((await setCandle({ power: false })).ok(), "turn it off");
  await until(
    "the fake LIFX to switch off",
    async () => lifx.state.power === 0,
  );
  // The Twinkly-only output and movie controls stay out of a bulb's settings.
  await page.goto(`${origin}/lights/Candle/settings`);
  await page.getByText("LIFX Candle Colour").waitFor();
  assert.equal(await page.getByText("Stored movies").count(), 0);
  assert.equal(await page.getByText("White LED share").count(), 0);
  await page.screenshot({ path: `${shots}/lifx-settings.png`, fullPage: true });

  // Linking the phone app: it makes up a secret, the signed-in user approves
  // its challenge on a page of ours, and the app trades the secret for a
  // session of its own that works as a bearer token.
  {
    const { createHash, randomBytes } = await import("node:crypto");
    const secret = randomBytes(32).toString("hex");
    const challenge = createHash("sha256").update(secret).digest("hex");
    const claim = () =>
      fetch(`${origin}/api/auth/app-token`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Origin: origin },
        body: JSON.stringify({ secret }),
      });
    assert.equal(
      (await claim()).status,
      400,
      "nothing to claim before approval",
    );
    // Someone who isn't signed in is sent to sign in and comes back.
    const fresh = await browser.newContext();
    const sheet = await fresh.newPage();
    await sheet.goto(`${origin}/auth/app?challenge=${challenge}`);
    await sheet.getByRole("heading", { name: "Link this iPhone?" }).waitFor();
    await sheet.getByText("signed in as Sam").waitFor();
    assert.equal((await claim()).status, 400, "not before the user says yes");
    // The app's own address ends the sheet; a browser can't open it.
    await sheet.route("glimmer://**", (r) => r.abort());
    await sheet.getByRole("button", { name: "Link" }).click();
    await sheet.getByRole("heading", { name: "Linked" }).waitFor();
    await fresh.close();
    const claimed = await claim();
    assert.equal(claimed.status, 200, await claimed.clone().text());
    const { token, user } = await claimed.json();
    assert.equal(user, "Sam");
    assert.equal((await claim()).status, 400, "a link is claimed once");
    const asApp = (path, init = {}) =>
      fetch(`${origin}${path}`, {
        ...init,
        headers: { Authorization: `Bearer ${token}`, Origin: origin },
      });
    assert.equal((await asApp("/api/state")).status, 200, "the token signs in");
    assert.equal((await fetch(`${origin}/api/state`)).status, 401);
    // Unlinking ends the app's session.
    assert.equal(
      (await asApp("/api/auth/logout", { method: "POST" })).status,
      200,
    );
    assert.equal((await asApp("/api/state")).status, 401, "unlinked");
  }

  // Maps: binary code scan (as the iOS app drives it) + web map management.
  {
    // What the string's LEDs show: [r, g, b] each (the bytes are W, R, G, B).
    const shown = () => {
      const f = fake.state.lastFrame;
      if (!f || f.length < 840) return [];
      return Array.from({ length: 210 }, (_, i) => [
        f[i * 4 + 1],
        f[i * 4 + 2],
        f[i * 4 + 3],
      ]);
    };
    const all = (test) => shown().length === 210 && shown().every(test);
    const call = async (method, path, data) => {
      const r = await page.request.fetch(`${origin}${path}`, {
        method,
        data,
        headers: { Origin: origin, "Content-Type": "application/json" },
      });
      assert.ok(r.ok(), `${method} ${path}: ${r.status()} ${await r.text()}`);
      return r.json();
    };
    await page.setViewportSize({ width: 1280, height: 900 });
    await page.goto(`${origin}/maps`);
    await page.getByText("No maps yet").waitFor();
    await page.getByRole("button", { name: "New map" }).click();
    await page.getByLabel("Name").fill("Front yard");
    await page.getByRole("switch", { name: "Include Test curtain" }).click();
    await page.screenshot({ path: `${shots}/map-new.png` });
    await page.getByRole("button", { name: "Create map" }).click();
    await page.getByText(/Scan angles in the Glimmer iPhone app/).waitFor();

    const maps = await (await page.request.get(`${origin}/api/maps`)).json();
    const mapId = maps[0].id;

    // Start aiming + begin binary code cycle, verify binary pattern on string.
    const started = await call("POST", `/api/maps/${mapId}/scan`, {
      brightness: 90,
    });
    assert.ok(started.frames >= 14 && started.stepMs > 0);
    await until("the string to light up white for aiming", () =>
      all(([r, g, b]) => r === 45 && g === 45 && b === 45),
    );
    await call("POST", `/api/maps/${mapId}/scan/${started.scanId}/begin`, {});
    await until("the string to show binary bit frames", () => {
      const s = shown();
      if (s.length !== 210) return false;
      const lit = s.filter(
        ([r, g, b]) => r === 90 && g === 90 && b === 90,
      ).length;
      const off = s.filter(([r, g, b]) => r === 0 && g === 0 && b === 0).length;
      return lit > 40 && off > 40 && lit + off === 210;
    });

    // Project a 210-LED 3D curtain from two ARKit camera positions and submit
    // pre-decoded sightings to POST /api/maps/{id}/views (as iOS does).
    const projectView = (camX) => {
      const [w, h, f] = [960, 720, 720];
      const sightings = [];
      for (let i = 0; i < 210; i++) {
        const lx = -1.2 + ((i % 15) / 14) * 2.4;
        const ly = 2.2 - (Math.floor(i / 15) / 13) * 1.8;
        const lz = -3.0 + 0.05 * Math.sin(i * 0.4);
        const cx = lx - camX;
        const cy = -(ly - 1.3);
        const cz = -lz;
        sightings.push({
          led: i,
          x: w / 2 + (f * cx) / cz,
          y: h / 2 + (f * cy) / cz,
          quality: 0.95,
          depthM: cz,
        });
      }
      return {
        width: w,
        height: h,
        sightings,
        camera: {
          fx: f,
          fy: f,
          cx: w / 2,
          cy: h / 2,
          width: w,
          height: h,
          transform: [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, camX, 1.3, 0, 1],
          session: "walk",
          trackingNormal: true,
        },
      };
    };

    const first = await call(
      "POST",
      `/api/maps/${mapId}/views`,
      projectView(-0.6),
    );
    assert.equal(first.found, 210);
    await page.getByText(/One angle gives a flat picture/).waitFor();
    await until("the string to show how sure the map is", () =>
      all(([r, g, b]) => b === 0 && (r === 90 || g === 90)),
    );

    const second = await call(
      "POST",
      `/api/maps/${mapId}/views`,
      projectView(0.6),
    );
    assert.equal(second.found, 210);
    await page.getByText(/LEDs\s+placed in space/).waitFor();
    const summary = async () =>
      (await (await page.request.get(`${origin}/api/maps`)).json())[0];
    const { counts, views } = await summary();
    assert.equal(views, 2);
    assert.ok(counts.crossed > 180, `${counts.crossed} LEDs placed in space`);
    assert.equal(counts.unknown, 0, "every LED has a place");
    await until("some LEDs to show green", () =>
      shown().some(([r, g, b]) => g === 90 && r < 60 && b === 0),
    );
    await page.screenshot({ path: `${shots}/map.png`, fullPage: true });

    // Putting the map to use lays the string's lights out by it.
    await page.getByRole("switch", { name: "Use this map" }).click();
    const state = async () =>
      (await page.request.get(`${origin}/api/state`)).json();
    await until(
      "the string to be laid out by the map",
      async () => (await state()).mapped.length === 1,
    );
    // The phone's scan showed confidence automatically. Stop it through the
    // same endpoint the phone uses; the web switch hasn't been turned on yet.
    const isQualityFrame = () =>
      all(([r, g, b]) => b === 0 && (r === 90 || g === 90));
    await call("DELETE", `/api/maps/${mapId}/scan`);
    await until(
      "the string to stop showing the phone scan",
      () => !isQualityFrame(),
    );

    // Independently verify the web switch starts and stops the display.
    const showQuality = page.getByRole("switch", {
      name: "Show how sure the map is",
    });
    const checked = (on) =>
      showQuality.and(page.locator(`[aria-checked="${on}"]`));
    await checked(false).click();
    await checked(true).waitFor();
    await until("the web switch to paint the string", isQualityFrame);
    await checked(true).click();
    await checked(false).waitFor();
    await until(
      "the web switch to stop painting the string",
      () => !isQualityFrame(),
    );
    await page.setViewportSize({ width: 390, height: 844 });
    await page.screenshot({ path: `${shots}/map-phone.png`, fullPage: true });
    await page.goto(`${origin}/maps`);
    await page.getByText("In use").waitFor();
    await page.screenshot({ path: `${shots}/maps-phone.png` });
    await page.setViewportSize({ width: 1280, height: 900 });
  }

  assert.deepEqual(errors, [], "no browser errors");
  console.log(
    "UI checks passed: add string, light settings page, stream, effects, presets, shared and own shuffled transitions, settings, editor preview, new script, movie upload, playlist pages, AI preset names (with and without pictures), AI looks, AI playlists, power off, splitting a string, LIFX zones, linking the phone app, scanning a map, scanning from video.",
  );
} catch (e) {
  failed = true;
  console.error(e);
  // What the page looked like when it went wrong.
  for (const context of browser.contexts())
    for (const page of context.pages())
      await page.screenshot({ path: `${shots}/failure.png` }).catch(() => {});
} finally {
  await browser.close();
  server.kill();
  fake.close();
  ai.close();
  lifx.close();
  rmSync(data, { recursive: true, force: true });
}
process.exit(failed ? 1 : 0);
