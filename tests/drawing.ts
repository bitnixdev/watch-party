import { chromium, type Page } from "playwright-core";
import assert from "node:assert/strict";
import { identify, launch, cleanup, url } from "./server";

const browser = await chromium.launch({channel:"chrome"});
const proc = await launch();

async function join(page: Page) {
  page.setDefaultTimeout(10000);
  await page.goto(url);
  await identify(page);
  await page.waitForSelector("#quality:enabled");
  assert.equal(await page.getAttribute("#quality","value"),"auto");
  await page.waitForSelector("#ink:visible");
}

// Read the shared overlay independently of the decoded video underneath.
async function painted(page: Page, expected: boolean) {
  await page.waitForFunction(expected => {
    const c = document.querySelector<HTMLCanvasElement>("#ink")!;
    const pixels = c.getContext("2d")!.getImageData(c.width/2-4, c.height/2-4, 8, 8);
    return pixels.data.some(n => n !== 0) === expected;
  }, expected);
}

try {
  const a = await browser.newPage();
  const b = await browser.newPage({viewport:{width:390,height:844}});
  await Promise.all([join(a),join(b)]);
  // A blocked first attempt should allow an audible retry, not force mute.
  await b.evaluate(() => {
    const video = document.querySelector("video")!;
    video.play = () => {
      Reflect.deleteProperty(video,"play");
      return Promise.reject(new DOMException("Gesture required","NotAllowedError"));
    };
  });
  assert.equal(await a.getAttribute("#mute","aria-pressed"),"true");
  await a.click("#mute");
  assert.equal(await a.getAttribute("#mute","aria-pressed"),"false");
  await a.click("#mute");
  await a.click(".play");
  await b.waitForSelector("#playback-toast:not(:empty)");
  assert(await b.evaluate(() => document.querySelector("video")!.paused));
  await b.click(".play");
  await b.waitForSelector("#notice:not(:empty)");
  assert(await b.evaluate(() => !document.querySelector("video")!.muted));
  await b.click("#start-playback");
  await b.waitForFunction(()=>!document.querySelector("video")!.paused);
  assert(await b.isHidden("#start-playback"));
  assert.equal(await b.getAttribute("#mute","aria-pressed"),"true");
  await a.mouse.move(50,60);
  await a.waitForFunction(() => Number(getComputedStyle(document.querySelector("footer")!).opacity) < 0.3);
  await a.mouse.move(100,100);
  await a.waitForFunction(() => getComputedStyle(document.querySelector("footer")!).opacity === "1");
  await a.click(".play");
  await a.waitForSelector('.play[aria-pressed="false"]');
  const positions = () => a.locator(".bar button").evaluateAll(buttons=>buttons.map(b=>b.getBoundingClientRect().x));
  const before = await positions();
  await a.click("#draw");
  assert.deepEqual(await positions(),before);
  const grip = (await a.locator("#grip").boundingBox())!;
  await a.mouse.move(grip.x+10,grip.y+10);
  await a.mouse.down();
  await a.mouse.move(grip.x-100,grip.y+50);
  await a.mouse.up();
  assert(Math.abs((await a.locator("#grip").boundingBox())!.x - (grip.x-110)) < 1);
  const rect = (await a.locator("#ink").boundingBox())!;
  const x = rect.x + rect.width/2, y = rect.y + rect.height/2;
  const line = async () => {
    await a.mouse.move(x-100,y);
    await a.mouse.down();
    await a.mouse.move(x+100,y,{steps:10});
    await a.mouse.up();
  };
  await a.mouse.move(x,y);
  await painted(b,true);
  await painted(b,false);
  await line();
  await painted(b,true);
  await painted(b,false);
  await a.click("#viewer-count");
  await a.click("#edit-name");
  await a.fill("#display-name","Sky Blue");
  await a.press("#display-name","Enter");
  await a.keyboard.press("Escape");
  await b.waitForFunction(()=>document.querySelector("#presence")?.getAttribute("title")?.includes("Sky Blue"));
  await a.fill("#ink-color","#ef1234");
  const keep = a.getByRole("switch",{name:"Keep ink"});
  assert(!await keep.isChecked());
  await keep.click();
  assert(await keep.isChecked());
  await keep.press("Space");
  assert(!await keep.isChecked());
  await a.click("#keep-label");
  await line();
  await painted(b,true);
  await join(b);
  await painted(b,true);
  await b.click("#draw");
  await b.click("#clear-mine");
  await painted(a,true);
  await b.waitForFunction(()=>{
    const c=document.querySelector<HTMLCanvasElement>("#ink")!;
    return c.getContext("2d")!.getImageData(c.width/2,c.height/2,1,1).data[0]===239;
  });
  await a.click("#clear-mine");
  await painted(b,false);
  await line();
  await painted(b,true);
  await b.click("#clear");
  await painted(a,false);
  await painted(b,false);
  await a.click("#toggle-queue");
  assert(await a.isHidden("#palette"));
  assert.deepEqual(await positions(),before);
  await a.click(".add");
  await a.waitForSelector("#queue li:nth-child(2)");
  await a.keyboard.press("Escape");
  assert(await a.locator("#playlist").isHidden());
  await a.click("#toggle-queue");
  await a.click("#draw");
  assert(await a.locator("#playlist").isHidden());
  await line();
  await painted(b,true);
  await a.click("#skip");
  await b.waitForSelector("#status:has-text('Test clip 2')");
  await painted(b,false);
  await a.click("#toggle-queue");
  await a.click('[data-id="1"] [data-action="play_entry"]');
  await b.waitForSelector("#status:has-text('Test clip 1')");
  await b.click(".play");
  await b.waitForSelector('.play[aria-pressed="true"]');
  await b.waitForFunction(()=>document.querySelector("video")!.currentTime > .3);
  await b.mouse.click(15,15);
  await b.keyboard.press("Space");
  await a.waitForSelector('.play[aria-pressed="false"]');
  const position = async () => Number(await a.inputValue("#seek")) / 1000;
  await a.waitForFunction(()=>document.querySelector("video")!.paused && !document.querySelector("video")!.seeking);
  const start = await position();
  await b.waitForSelector("#seek:enabled");
  await b.keyboard.press(".");
  await a.waitForFunction(t=>Math.abs(document.querySelector("video")!.currentTime-t-.04)<.003,start);
  await b.waitForSelector("#seek:enabled");
  await b.keyboard.press(",");
  await a.waitForFunction(t=>Math.abs(document.querySelector("video")!.currentTime-t)<.003,start);
  await join(a);
  await a.click("#viewer-count");
  await a.click("#edit-name");
  assert.equal(await a.inputValue("#display-name"),"Sky Blue");
  await a.keyboard.press("Escape");
  assert.equal(await a.inputValue("#ink-color"),"#ef1234");
  console.log("Shared cursors, fading ink, retained ink, reconnect, clear and clip changes passed");
} finally {
  await browser.close();
  proc.kill();
  await proc.exited;
  await cleanup();
}
