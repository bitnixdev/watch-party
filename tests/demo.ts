// Runs the real loopback binary in a disposable room. Requires installed Chrome.
import { chromium, type Page } from "playwright-core";
import assert from "node:assert/strict";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { resolve } from "node:path";

const url = "http://127.0.0.1:3781";
const dir = await mkdtemp(resolve(tmpdir(), "watch-party-"));
const binary = resolve("target/debug/watch-party");
async function launch() {
  const proc = Bun.spawn([binary], {cwd: dir, stdout: "pipe", stderr: "inherit"});
  for await (const chunk of proc.stdout) {
    if (new TextDecoder().decode(chunk).includes(url)) return proc;
  }
  throw new Error("Service did not start. Is the demo already running?");
}

async function at(page: Page, entry: number, playing: boolean) {
  await page.waitForFunction(({entry, playing}) => {
    const video = document.querySelector("video")!;
    return document.querySelector("#status")!.textContent!.startsWith("Test clip " + entry + " · " + (playing ? "Playing" : "Paused"))
      && !video.seeking && video.paused !== playing && video.readyState >= 3;
  }, {entry,playing});
}

// Frame PTS corresponds to the fixture's burned-in timecode. Compare both
// presentations at a common instant on this machine, not sequential reads.
function frame(page: Page) {
  return page.evaluate(() => new Promise<number>((resolve,reject) => {
    const timeout = setTimeout(() => reject(new Error("No presented frame")), 3000);
    document.querySelector("video")!.requestVideoFrameCallback((_, frame) => {
      clearTimeout(timeout);
      resolve(frame.mediaTime * 1000 - (performance.timeOrigin + frame.expectedDisplayTime));
    });
  }));
}

function position(page: Page) {
  return page.locator("video").evaluate(v => (v as HTMLVideoElement).currentTime);
}

async function seek(page: Page, ms: number) {
  await page.locator("#seek").evaluate((input, ms) => {
    (input as HTMLInputElement).value = String(ms);
    input.dispatchEvent(new Event("input"));
    input.dispatchEvent(new Event("change"));
  }, ms);
}

const browser = await chromium.launch({channel:"chrome"});
let server: Awaited<ReturnType<typeof launch>> | undefined;
try {
  server = await launch();
  const a = await browser.newPage();
  const b = await browser.newPage({viewport:{width:390,height:844}});
  const pages = [a,b];
  const media = new Set<Page>();
  for (const page of pages) {
    page.setDefaultTimeout(6000);
    page.on("request", req => { if (req.url().endsWith("/fixture.mp4")) media.add(page); });
    await page.goto(url);
    await page.waitForSelector(".join:enabled");
    assert(await page.evaluate(() => document.body.scrollWidth <= innerWidth));
  }
  assert.equal(media.size, 0);
  await Promise.all(pages.map(page => page.click(".add")));
  await a.waitForSelector("#queue li:nth-child(3)");
  await a.click('[aria-label="Up test clip 3"]');
  await b.waitForSelector('#queue li:nth-child(2) [aria-label="Down test clip 3"]');
  await a.click(".join");
  await a.click(".play");
  await at(a,1,true);
  await Bun.sleep(2000);
  assert(!media.has(b));
  await b.click(".join");
  await at(b,1,true);
  await Bun.sleep(1200);
  assert((await position(b)) > 2);
  const drift = [];
  for (let i = 0; i < 10; i++) {
    const [x,y] = await Promise.all([frame(a), frame(b)]);
    drift.push(Math.round(Math.abs(x-y)));
    await Bun.sleep(150);
  }
  console.log("Late-join absolute drift (ms):", drift);
  assert(Math.max(...drift) < 250);
  // Simulate a decoder waiting for data even though this tiny file may
  // already be fully cached. Exercise the actual browser reporting path.
  await a.evaluate(() => {
    const v = document.querySelector("video")!;
    Object.defineProperty(v, "readyState", {configurable:true,value:2});
    v.dispatchEvent(new Event("waiting"));
  });
  await b.waitForFunction(() => document.querySelector("#status")!.textContent!.includes("Waiting for viewer"));
  await b.click(".play");
  await a.evaluate(() => {
    const v = document.querySelector("video")!;
    Reflect.deleteProperty(v, "readyState");
    v.dispatchEvent(new Event("canplay"));
  });
  await at(a,1,false);
  await seek(b, 18000);
  await a.waitForFunction(() => Math.abs(document.querySelector("video")!.currentTime - 18) < 0.1);
  await b.click(".play");
  await at(a,1,true);
  await a.click("#skip");
  await Promise.all(pages.map(p => at(p,3,true)));
  await seek(a,59000);
  await Promise.all(pages.map(p => at(p,2,true)));
  await b.click("#leave");
  await a.waitForFunction(() => document.querySelector("#presence")!.textContent!.includes("1 watching"));
  await seek(a,25000);
  await a.waitForFunction(() => document.querySelector("video")!.currentTime > 25.1);
  await Bun.sleep(2200);
  server.kill();
  await server.exited;
  server = await launch();
  await a.waitForSelector(".play:enabled");
  await at(a,2,false);
  const restored = await position(a);
  assert(restored >= 25 && restored < 29);
  console.log("Restart: paused at", restored);
} finally {
  await browser.close();
  server?.kill();
  await server?.exited;
  await rm(dir,{recursive:true,force:true});
}
