// Delay room traffic in both directions without slowing the local player.
import { chromium } from "playwright-core";
import assert from "node:assert/strict";
import { identify, launch, cleanup, url } from "./server";

const browser = await chromium.launch({channel:"chrome"});
const proc = await launch();
try {
  const page = await browser.newPage();
  page.setDefaultTimeout(12000);
  const operations: string[] = [];
  let lost = false;
  let dropped = false;
  await page.routeWebSocket("**/room", client => {
    const server = client.connectToServer();
    client.onMessage(async data => {
      const msg = JSON.parse(data.toString());
      if (msg.type === "command") operations.push(msg.op);
      await Bun.sleep(250);
      server.send(data);
    });
    server.onMessage(async data => {
      const msg = JSON.parse(data.toString());
      await Bun.sleep(250);
      if (msg.type === "ack" && !lost) {
        lost = true; // client retries after three seconds
        return;
      }
      if (msg.type === "ack" && !dropped && msg.op !== operations[0]) {
        dropped = true; // commit succeeded but the connection died before ack
        await client.close();
        await server.close();
        return;
      }
      client.send(data);
    });
  });
  await page.goto(url);
  await identify(page,"Robin");
  await page.waitForSelector(".play:enabled");
  // A second viewer sees the delayed connection, not its own RTT twice.
  const peer = await browser.newPage({viewport:{width:390,height:844}});
  await peer.goto(url);
  await identify(peer);
  await peer.waitForSelector('footer #viewer-count[aria-label="2 watching"]');
  assert.equal(await peer.innerText("#viewer-count"),"2");
  assert(await peer.locator("footer").evaluate(footer =>
    footer.scrollWidth <= footer.clientWidth && footer.querySelector("#seek")!.clientWidth >= 80));
  await page.click("#viewer-count");
  await page.waitForFunction(()=>document.querySelector("video")!.readyState>=2);
  // Simulate a decoder presenting 125 ms ahead of a paused room at zero.
  await page.evaluate(()=>Object.defineProperty(document.querySelector("video")!,"currentTime",
    {configurable:true,get:()=>0.125,set:()=>{}}));
  await peer.click("#viewer-count");
  for (const [p,label] of [[page,"Robin (you)"],[peer,"Robin"]] as const) {
    await p.waitForFunction(name=>{
      const rows=Array.from(document.querySelectorAll<HTMLTableRowElement>("#viewer-stats tbody tr"));
      const cells=rows.find(row=>row.cells[0].textContent===name)?.cells;
      return rows.length===2 && cells && parseInt(cells[1].textContent!)>=480 &&
        cells[2].textContent==="125 ms ahead";
    },label,{timeout:10000});
  }
  assert((await peer.innerText("#viewer-stats")).includes("Alex (you)"));
  await peer.close();
  await page.waitForFunction(()=>document.querySelectorAll("#viewer-stats tbody tr").length===1);
  await page.evaluate(()=>Reflect.deleteProperty(document.querySelector("video")!,"currentTime"));
  await page.keyboard.press("Escape");
  await page.waitForSelector('footer #viewer-count[aria-label="1 watching"]');
  assert.equal(await page.innerText("#viewer-count"),"1");
  await page.click("#toggle-queue");
  await page.evaluate(() => {
    const add = document.querySelector<HTMLButtonElement>(".add")!;
    add.click(); add.click(); add.click();
  });
  assert(await page.isDisabled(".add"));
  await page.waitForSelector(".add:enabled");
  assert.equal(await page.locator("#queue li").count(),2);
  assert.equal(operations.length,2);
  assert.equal(operations[0],operations[1]);
  await page.click("#toggle-queue");
  await page.waitForSelector(".play:enabled");
  const settingsTop=()=>page.locator("#quality").evaluate(e=>e.getBoundingClientRect().top);
  const idleTop=await settingsTop();
  await page.click("#skip");
  assert(await page.isDisabled("#skip"));
  assert.equal(await settingsTop(),idleTop);
  await page.waitForSelector("#skip:enabled");
  assert.equal(await page.locator("#pending").count(),0);
  assert(dropped);
  assert.equal(operations.length,4);
  assert.equal(operations[2],operations[3]);
  assert.equal(await page.innerText("#status"), "Test clip 2");
  assert.equal(await page.getAttribute(".play","aria-pressed"),"false");
  assert.equal(await page.innerText("time"), "0:00 / 1:00");
  assert.equal(await page.innerText("#notice"),"");
  await page.click(".play");
  assert.equal(await page.getAttribute(".play","aria-pressed"),"true");
  assert(await page.locator("video").evaluate(v=>!(v as HTMLVideoElement).paused));
  assert(!(await page.innerText("footer")).includes("Confirming"));
  await page.waitForFunction(() => document.querySelector("video")!.currentTime > 0.5);
  assert(await page.evaluate(() => {
    document.querySelector<HTMLButtonElement>(".play")!.click();
    return !!document.querySelector("#seek:enabled[inert]");
  }));
  await page.waitForFunction(() => document.querySelector("video")!.paused);
  await page.waitForSelector("#skip:enabled");
  assert.equal(await page.getAttribute("#seek","inert"),null);
  assert.equal(operations.length,6);
  await page.evaluate(()=>{
    const play=document.querySelector<HTMLButtonElement>(".play")!;
    play.click();
    if (play.ariaPressed!=="true") throw Error("play must be immediate");
    play.click();
  });
  assert.equal(await page.getAttribute(".play","aria-pressed"),"false");
  await page.waitForSelector("#skip:enabled");
  assert.equal(operations.length,8);
  assert.equal(await page.innerText("#status"),"Test clip 2");
  console.log("500 ms RTT: duplicate clicks, lost acknowledgment and reconnect passed");
} finally {
  await browser.close();
  proc.kill();
  await proc.exited;
  await cleanup();
}
