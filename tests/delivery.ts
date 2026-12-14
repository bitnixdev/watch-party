// Requires Chrome and Playwright WebKit on macOS (native HLS).
import { chromium, webkit, type Page } from "playwright-core";
import assert from "node:assert/strict";
import { identify, chooseQuality, launch, cleanup, url } from "./server";

function observe(page: Page) {
  page.setDefaultTimeout(16000);
  const requests: string[] = [];
  const commands: string[] = [];
  let served = 0;
  page.on("request", r => {
    if (r.url().includes("/hls/")) requests.push(new URL(r.url()).pathname);
  });
  page.on("websocket", ws => {
    ws.on("framesent", ({payload}) => {
      const msg = JSON.parse(payload.toString());
      if (msg.type === "command") commands.push(msg.action);
    });
    ws.on("framereceived", ({payload}) => {
      const msg = JSON.parse(payload.toString());
      if (msg.type === "pong") served = msg.bytes;
    });
  });
  return {requests,commands,bytes:()=>served};
}

async function playing(page: Page, audio: boolean) {
  await page.waitForFunction(audio => {
    const v=document.querySelector("video")!;
    return !v.paused && !v.seeking && v.readyState >= 3 && v.currentTime > 0.3 &&
      (v.videoHeight === 0) === audio;
  }, audio);
}

function check(requests:string[],cap:number) {
  const tracks = new Set(requests.filter(p=>p.endsWith(".m4s")).map(p=>p.split("/").at(-2)));
  assert(tracks.has("audio"), "missing audio");
  for (const track of tracks) if (track !== "audio") assert(Number(track)<=cap, "over cap: "+track);
  assert.equal(tracks.size > 1,cap > 0);
}

const chrome=await chromium.launch({channel:"chrome"});
const safari=await webkit.launch();
const proc=await launch();
try {
  const mobile={isMobile:true,hasTouch:true};
  const slow=await chrome.newPage({...mobile,viewport:{width:390,height:844}});
  const fast=await safari.newPage({...mobile,viewport:{width:1024,height:768}});
  const a=observe(slow), b=observe(fast);
  // Exercise the iPhone video-only path without opening a system player.
  await fast.addInitScript(() => {
    Object.defineProperty(document,"fullscreenEnabled",{value:false});
    Object.defineProperty(HTMLVideoElement.prototype,"webkitEnterFullscreen",{value() {
      this.dataset.fullscreen = "requested";
    }});
  });
  await slow.addInitScript(() => {
    Object.defineProperty(navigator,"connection",{value:{saveData:true}});
    Object.defineProperty(window,"localStorage",{get(){throw new Error("Storage disabled");}});
  });
  const cdp = await slow.context().newCDPSession(slow);
  await cdp.send("Network.emulateNetworkConditions",{
    offline:false,latency:140,downloadThroughput:55000,uploadThroughput:100000
  });
  await Promise.all([slow,fast].map(async p=>{
    await p.goto(url);
    await identify(p);
    await p.waitForSelector(".play:enabled");
    assert.equal(await p.getAttribute("#quality","value"),p===slow ? "240" : "auto");
  }));
  assert(await fast.isDisabled("#fullscreen"));
  await fast.tap(".play");
  await playing(fast,false);
  await fast.tap("#fullscreen");
  assert.equal(await fast.getAttribute("video","data-fullscreen"),"requested");
  await slow.tap(".play");
  await playing(slow,false);
  await Bun.sleep(2000);
  assert(await slow.locator("video").evaluate(v=>(v as HTMLVideoElement).currentSrc.startsWith("blob:")));
  assert(await fast.locator("video").evaluate(v=>(v as HTMLVideoElement).currentSrc.endsWith(".m3u8")));
  check(a.requests,240);
  const firstVideo = a.requests.find(path=>/\/\d+\/\d+\.m4s$/.test(path));
  assert(firstVideo?.includes("/144/"), "hls.js should start on the lowest rendition");
  check(b.requests,1080);
  await fast.waitForFunction(() => {
    const height = document.querySelector("video")!.videoHeight;
    return document.querySelector("#quality")!.textContent === `Auto (${height}p)`;
  });
  assert(a.bytes()>0 && b.bytes()>0);
  console.log("Served HLS bytes at last ping: Chrome",a.bytes(),"WebKit",b.bytes());
  await fast.click("#quality");
  assert.equal(await fast.locator("#qualities small").count(),8);
  assert.match(await fast.innerText("#qualities [value=audio] small"),/^\d+ MB\/hour$/);
  await fast.waitForSelector("#qualities [value=auto]:focus");
  await fast.keyboard.press("ArrowDown");
  await fast.waitForSelector("#qualities [value=audio]:focus");
  await fast.keyboard.press("Enter");
  await playing(fast,true);
  assert(await fast.isDisabled("#fullscreen"));
  assert.equal(await fast.textContent('#qualities button[value="auto"] span'),"Auto");
  // Even with Data Saver enabled, a saved audio-only choice must take
  // precedence before the first request, not just after a player switch.
  await fast.addInitScript(()=>Object.defineProperty(navigator,"connection",{value:{saveData:true}}));
  const reloadAt=b.requests.length;
  await fast.reload();
  await fast.tap(".play");
  await playing(fast,true);
  assert.equal(await fast.getAttribute("#quality","value"),"audio");
  check(b.requests.slice(reloadAt),0);
  const master=b.requests.findLast(p=>p.endsWith("master.m3u8"))!;
  const prefix=master.slice(0,master.lastIndexOf("/")+1);
  check(b.requests.filter(p=>p.startsWith(prefix)),0);
  const forbidden = await fetch(url + prefix + "144/0.m4s");
  assert.equal(forbidden.status,404);
  await chooseQuality(fast,"144");
  await playing(fast,false);
  assert.equal((await fetch(url+master)).status,404);
  assert.equal(await fast.locator("video").evaluate(v=>(v as HTMLVideoElement).videoHeight),144);
  await slow.setViewportSize({width:844,height:390});
  const rail = slow.locator("#toggle-controls");
  const pictureWidth = () => slow.locator("video").evaluate(video => {
    const rect = video.getBoundingClientRect();
    if (document.body.scrollWidth > innerWidth || rect.left !== 0 || rect.right !== document.querySelector("footer")!.getBoundingClientRect().left ||
        rect.height !== innerHeight) throw new Error("Video must fill the space beside the controls");
    return rect.width;
  });
  const railPositions = () => slow.evaluate(() =>
    ["#quality", ".play", "#mute", "#draw", "#viewer-count", "#toggle-controls"].map(selector => {
      const {x,y,width,height} = document.querySelector(selector)!.getBoundingClientRect();
      return {x,y,width,height};
    }));
  assert(await slow.locator(".now-playing").evaluate(e => getComputedStyle(e).backgroundColor === "rgba(0, 0, 0, 0)"));
  assert(await slow.locator(":is(.play,#mute,#draw,#viewer-count) svg").evaluateAll(icons =>
    icons.every(icon => icon.clientWidth === 22 && icon.clientHeight === 22)));
  const buttons = await railPositions();
  for (const [i,button] of buttons.entries()) {
    assert(button.width >= 44 && button.height >= 44 && button.x + button.width/2 === buttons[0].x + buttons[0].width/2);
    assert(button.y >= (i ? buttons[i-1].y + buttons[i-1].height : 0) && button.y + button.height <= 390);
  }
  assert.equal(await slow.getAttribute("#quality","data-resolution"),
    await slow.locator("video").evaluate(v => (v as HTMLVideoElement).videoHeight + "p"));
  const collapsed = await pictureWidth();
  assert(collapsed > 760);
  assert(await slow.isHidden("#seek"));
  await rail.tap();
  assert.equal(await rail.getAttribute("aria-expanded"),"true");
  assert(await slow.isVisible("#seek"));
  assert(await pictureWidth() < collapsed);
  assert.deepEqual(await railPositions(),buttons);
  await slow.tap("#fullscreen");
  await slow.waitForSelector('#fullscreen[aria-pressed="true"]');
  assert(await slow.evaluate(()=>document.fullscreenElement === document.documentElement));
  await slow.tap("#fullscreen");
  await slow.waitForSelector('#fullscreen[aria-pressed="false"]');
  assert(await slow.evaluate(()=>!document.fullscreenElement));
  await fast.setViewportSize({width:768,height:1024});
  await slow.tap("#toggle-queue");
  assert(await slow.isVisible("#playlist"));
  await rail.tap();
  assert(await slow.isHidden("#playlist"));
  assert.equal(await pictureWidth(),collapsed);
  assert(await fast.evaluate(()=>{
    const video=document.querySelector("video")!.getBoundingClientRect();
    const footer=document.querySelector("footer")!.getBoundingClientRect();
    const bar=document.querySelector(".bar")!;
    return document.body.scrollWidth<=innerWidth && video.bottom<=footer.top &&
      bar.scrollWidth<=bar.clientWidth && footer.height<=100;
  }));
  await Bun.sleep(1800);
  const positions=await Promise.all([slow,fast].map(p=>p.locator("video").evaluate(v=>(v as HTMLVideoElement).currentTime)));
  console.log("After audio-only and back:",positions);
  assert(Math.abs(positions[0]-positions[1])<0.25);
  assert.deepEqual(a.commands,[]);
  assert.deepEqual(b.commands,["play"]);
  await slow.waitForSelector("body.idle");
  assert(await slow.locator("footer").evaluate(f => getComputedStyle(f).opacity === "1"));
  await fast.waitForSelector("body.idle");
  assert(await fast.evaluate(() => document.querySelector("video")!.clientHeight < innerHeight));
  // Larger touch layouts still hide the bottom bar and restore it on tap or pause.
  await slow.setViewportSize({width:1024,height:540});
  await slow.waitForFunction(() => document.querySelector("video")!.clientHeight === innerHeight);
  await slow.tap("video");
  assert(await slow.evaluate(() => document.querySelector("video")!.clientHeight < innerHeight));
  await slow.setViewportSize({width:844,height:390});
  await chooseQuality(slow,"audio");
  assert.equal(await slow.getAttribute("#quality","data-resolution"),"Audio");
  await playing(slow,true);
  const audioMaster=a.requests.findLast(p=>p.endsWith("master.m3u8"))!;
  check(a.requests.filter(p=>p.startsWith(audioMaster.slice(0,audioMaster.lastIndexOf("/")+1))),0);
  await fast.reload();
  await fast.waitForSelector(".play:enabled");
  assert.equal(await fast.getAttribute("#quality","value"),"144");
  await fast.tap(".play");
  await playing(fast,false);
  await fast.setViewportSize({width:1024,height:540});
  await fast.waitForFunction(() => document.querySelector("video")!.clientHeight === innerHeight);
  await slow.waitForSelector("body.idle");
  assert.equal(await slow.locator("footer").evaluate(f => getComputedStyle(f).opacity),"1");
  await slow.tap(".play");
  await fast.waitForFunction(() => {
    const video = document.querySelector("video")!;
    return video.paused && video.clientHeight < innerHeight;
  });
  console.log("Touch layout, saved ceiling, cap enforcement and local quality switching passed");
} finally {
  await Promise.all([chrome.close(),safari.close()]);
  proc.kill();
  await proc.exited;
  await cleanup();
}
