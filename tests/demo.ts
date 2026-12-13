// Runs the real loopback binary in a disposable room. Requires installed Chrome.
import { chromium, type Page } from "playwright-core";
import assert from "node:assert/strict";
import { identify, launch, cleanup, url } from "./server";

async function at(page: Page, entry: number, playing: boolean) {
  await page.waitForFunction(({entry, playing}) => {
    const video = document.querySelector("video")!;
    return document.querySelector("#status")!.textContent! === "Test clip " + entry
      && document.querySelector(".play")!.ariaPressed === String(playing)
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
  await page.waitForSelector("#seek:enabled");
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
  for (const page of pages) {
    page.setDefaultTimeout(10000);
    page.on("pageerror", error => console.error(error.message));
    page.on("response", response => {
      if (response.status() >= 400) console.error(response.status(), response.url());
    });
    await page.goto(url);
    await page.waitForSelector("#identity[open]");
    await page.keyboard.press("Escape");
    await page.fill("#display-name","   ");
    await page.press("#display-name","Enter");
    assert(await page.isVisible("#identity"));
    await identify(page);
    await page.waitForSelector(".play:enabled");
    await page.click("#toggle-queue");
    assert(await page.evaluate(() => document.body.scrollWidth <= innerWidth));
  }
  await Promise.all(pages.map(page => page.click(".add")));
  await a.waitForSelector("#queue li:nth-child(3)");
  await a.click('[aria-label="Up test clip 3"]');
  await b.waitForSelector('#queue li:nth-child(2) [aria-label="Down test clip 3"]');
  await a.click("#toggle-queue");
  await b.goto("about:blank");
  await a.click(".play");
  await at(a,1,true);
  await Bun.sleep(2000);
  await b.goto(url);
  await identify(b);
  await b.waitForSelector('.play:enabled[aria-pressed="false"]');
  await b.waitForFunction(() => document.querySelector("video")!.readyState >= 2);
  assert(await b.evaluate(() => document.querySelector("video")!.paused));
  await b.click("#start-playback");
  await at(b,1,true);
  assert(await b.isHidden("#start-playback"));
  assert(await b.evaluate(() => !document.querySelector("video")!.muted));
  assert.equal(await b.textContent("#playback-toast"), "");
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
  // already be fully cached. The other viewer must keep playing.
  await a.evaluate(() => {
    const v = document.querySelector("video")!;
    Object.defineProperty(v, "readyState", {configurable:true,value:2});
    v.dispatchEvent(new Event("waiting"));
  });
  const before = await position(b);
  await b.waitForFunction(t=>document.querySelector("video")!.currentTime>t+3.2,before);
  // A stale HAVE_CURRENT_DATA alone doesn't mean playback stopped.
  assert(await a.isHidden("#loading"));
  assert(!(await b.innerText("#status")).includes("Waiting"));
  assert.equal(await a.textContent("#playback-toast"), "");
  await b.click(".play");
  await a.evaluate(() => {
    const v = document.querySelector("video")!;
    Reflect.deleteProperty(v, "readyState");
    v.dispatchEvent(new Event("canplay"));
  });
  await at(a,1,false);
  assert.equal(await a.textContent("#playback-toast"), "Alex paused");
  assert(await a.isVisible("#playback-toast"));
  await a.waitForSelector("#status", {state:"hidden"});
  assert.equal(await b.textContent("#playback-toast"), "");
  await a.waitForSelector("#status:visible");
  assert.equal(await a.innerText("#status"), "Test clip 1");
  await b.click("#viewer-count");
  await b.click("#edit-name");
  await b.fill("#display-name","Jamie");
  await b.press("#display-name","Enter");
  await seek(b, 18000);
  await a.waitForFunction(() => Math.abs(document.querySelector("video")!.currentTime - 18) < 0.1);
  await b.click(".play");
  await at(a,1,true);
  assert.equal(await a.textContent("#playback-toast"), "Jamie pressed play");
  // A track change before this page's first Play must still offer local join.
  await b.reload();
  await identify(b, "Jamie");
  await b.waitForSelector("#start-playback");
  await a.click("#skip");
  await at(b,3,false);
  await b.click("#start-playback");
  await Promise.all(pages.map(p => at(p,3,true)));
  assert.equal(await a.textContent("#playback-toast"), "");
  assert(await a.isVisible("#status"));
  await seek(a,59000);
  await Promise.all(pages.map(p => at(p,2,true)));
  // A decoder may never settle at the exact end of the last HLS segment.
  await seek(a,59000);
  await a.waitForSelector("#prompt:visible");
  assert.match(await a.innerText("#prompt"), /Press Play to replay/);
  for (const page of pages) {
    await page.waitForSelector("video:not([src])", {state:"attached"});
    assert(await page.isHidden("#loading"));
  }
  await a.click(".play");
  await Promise.all(pages.map(p => at(p,2,true)));
  await Promise.all(pages.map(async page => {
    const first = await position(page);
    await frame(page);
    await frame(page);
    assert(await position(page) > first);
    assert(await position(page) < 3);
    assert(await page.isHidden("#loading"));
  }));
  // Freeze the local clock, then resume with a stale seeking flag.
  const freeze = () => a.evaluate(() => {
    const video = document.querySelector("video")!;
    Object.defineProperty(video, "currentTime", {configurable:true,writable:true,value:video.currentTime});
  });
  const oldSource = await a.evaluate(() => {
    const video = document.querySelector("video")!;
    Object.defineProperty(video, "seeking", {configurable:true,value:true});
    video.addEventListener("emptied", () => {
      Reflect.deleteProperty(video, "seeking");
      Reflect.deleteProperty(video, "currentTime");
    }, {once:true});
    return video.src;
  });
  await freeze();
  await Bun.sleep(1000);
  assert(await a.isHidden("#loading"));
  await a.waitForSelector("#loading:visible");
  await a.evaluate(() => Reflect.deleteProperty(document.querySelector("video")!, "currentTime"));
  await a.waitForSelector("#loading",{state:"hidden"});
  await a.waitForFunction(t => document.querySelector("video")!.currentTime > t + 2.3, await position(a));
  assert(await a.isHidden("#loading"));
  // A subsequent real stall still needs feedback and restart recovery.
  await freeze();
  await a.waitForSelector("#loading:visible");
  await a.click("#toggle-queue");
  await a.click('#queue [title="Restart"]');
  await a.waitForFunction(src => document.querySelector("video")!.src !== src, oldSource);
  await at(a,2,true);
  await frame(a);
  assert(await a.isHidden("#loading"));
  await seek(a,60000);
  await a.waitForSelector("#prompt:visible");
  await seek(a,12000);
  await at(a,2,false);
  assert(Math.abs(await position(a) - 12) < 0.2);
  await a.click(".play");
  await at(a,2,true);
  await b.close();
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
} catch (error) {
  for (const context of browser.contexts()) {
    for (const page of context.pages()) {
      console.error(await page.evaluate(() => {
        const v=document.querySelector("video")!;
        return {
          status:document.querySelector("#status")?.textContent,
          notice:document.querySelector("#notice")?.textContent,
          position:v.currentTime, ready:v.readyState, paused:v.paused, seeking:v.seeking,
          buffered:Array.from({length:v.buffered.length},(_,i)=>[v.buffered.start(i),v.buffered.end(i)])
        };
      }));
    }
  }
  throw error;
} finally {
  await browser.close();
  server?.kill();
  await server?.exited;
  await cleanup();
}
