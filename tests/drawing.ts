import { chromium, type Page } from "playwright-core";
import assert from "node:assert/strict";
import { launch, cleanup, url } from "./server";

const browser = await chromium.launch({channel:"chrome"});
const proc = await launch();

async function join(page: Page) {
  page.setDefaultTimeout(10000);
  await page.goto(url);
  await page.click(".join");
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
  await a.waitForFunction(() => Number(getComputedStyle(document.querySelector("footer")!).opacity) < 0.3);
  await a.mouse.move(100,100);
  await a.waitForFunction(() => getComputedStyle(document.querySelector("footer")!).opacity === "1");
  await a.click("#draw");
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
  await a.click("#keep");
  await line();
  await painted(b,true);
  await join(b);
  await painted(b,true);
  await b.click("#draw");
  await b.click("#clear");
  await painted(a,false);
  await painted(b,false);
  await a.click("#toggle-queue");
  await a.click(".add");
  await a.waitForSelector("#queue li:nth-child(2)");
  await a.keyboard.press("Escape");
  assert(await a.locator("#playlist").isHidden());
  await line();
  await painted(b,true);
  await a.click("#skip");
  await b.waitForSelector("#status:has-text('Test clip 2')");
  await painted(b,false);
  console.log("Shared cursors, fading ink, retained ink, reconnect, clear and clip changes passed");
} finally {
  await browser.close();
  proc.kill();
  await proc.exited;
  await cleanup();
}
