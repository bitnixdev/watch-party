import { chromium } from "playwright-core";
import assert from "node:assert/strict";
import { mkdir, readdir, stat, symlink, unlink, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { launch, cleanup, dir, url } from "./server";

const library=join(dir,"library");
const managed=join(dir,".watch-party");
const file=join(library,"Motion.mp4");
async function generate(seconds:number) {
  const result=Bun.spawn(["ffmpeg","-loglevel","error","-y","-f","lavfi","-i","testsrc2=size=320x180:rate=25",
    "-t",String(seconds),"-c:v","libx264","-pix_fmt","yuv420p",file],{stderr:"inherit"});
  assert.equal(await result.exited,0);
}
const browser=await chromium.launch({channel:"chrome"});
const page=await browser.newPage();
page.setDefaultTimeout(18000);
const requests:string[]=[];
page.on("request",r=>{if(r.url().includes("/hls/")) requests.push(r.url());});
page.on("pageerror",e=>console.error(e.message));
page.on("websocket",ws=>ws.on("framereceived",({payload})=>assert(!payload.toString().includes(dir))));
let proc:Awaited<ReturnType<typeof launch>>|undefined;
async function add(name:string) {
  await page.selectOption("#source",{label:name});
  await page.click("#enqueue");
  await page.waitForSelector("#enqueue:enabled");
}
try {
  await mkdir(library);
  await generate(12);
  await writeFile(join(library,"Broken.mp4"),"bad input");
  await symlink(file,join(library,"Link.mp4"));
  process.env.WATCH_LIBRARY=library;
  delete process.env.WATCH_YOUTUBE_PROXY;
  proc=await launch();
  await page.goto(url);
  await page.waitForSelector("#sources:not([hidden])");
  assert.equal(await page.locator("#source option").count(),3);
  await add("Motion");
  await add("Motion");
  await page.waitForFunction(()=>document.querySelectorAll("li.asset").length===2);
  await page.click("#skip");
  await page.waitForFunction(()=>Array.from(document.querySelectorAll("li.asset")).every(li=>li.textContent!.includes("Ready")));
  assert.equal(requests.length,0);
  assert.match(await page.innerText("#queue"),/144p, 180p/);
  assert.equal((await readdir(join(managed,"sources"))).length,1);
  const artifacts=join(managed,"artifacts");
  const digests=await readdir(artifacts);
  assert.equal(digests.length,1);
  const folder=join(artifacts,digests[0]);
  const files=await readdir(folder,{recursive:true});
  const init=files.filter(f=>f.endsWith("init.mp4"));
  assert.equal(init.length,3);
  const originalTime=(await stat(join(folder,init[0]))).mtimeMs;
  await page.click(".join");
  await page.click(".play");
  await page.waitForFunction(()=>document.querySelector("video")!.currentTime>0.35);
  assert.match(await page.innerText("time"),/0:12/);
  assert(!requests.some(r=>r.endsWith(".jpg")));
  await page.check("#previews");
  await page.locator("#seek").evaluate(input=>{
    (input as HTMLInputElement).value="6130";
    input.dispatchEvent(new Event("input"));
  });
  await page.waitForFunction(()=>performance.getEntriesByType("resource").some(e=>e.name.endsWith("/preview/0.jpg")));
  await page.locator("#seek").dispatchEvent("change");
  await page.waitForFunction(()=>document.querySelector("video")!.currentTime>6);
  await page.click("#leave");
  await page.locator('[aria-label="Remove Motion"]').first().click();
  await page.locator('[aria-label="Remove Motion"]').first().click();
  await add("Motion");
  await page.waitForSelector("li.asset:has-text('Ready')");
  assert.equal((await stat(join(folder,init[0]))).mtimeMs,originalTime);
  assert((await stat(file)).isFile());
  await generate(7);
  await add("Motion");
  await page.waitForSelector("li.asset:has-text('0:07'):has-text('Ready')");
  assert.equal((await readdir(artifacts)).length,2);
  await add("Broken");
  await page.waitForSelector('[aria-label="Retry Broken"]');
  await page.click('[aria-label="Remove Broken"]');
  await page.waitForSelector('[aria-label="Remove Broken"]',{state:"detached"});
  proc.kill();
  await proc.exited;
  await unlink(join(folder,init[1]));
  proc=await launch();
  await page.waitForFunction(()=>document.querySelector(".join:not(:disabled)") && document.querySelectorAll("li.asset").length===2);
  await page.waitForSelector("li.asset:has-text('0:12'):has-text('Ready')");
  assert((await stat(join(folder,init[1]))).isFile());
  assert.equal((await stat(join(folder,init[0]))).mtimeMs,originalTime);
  console.log("Local ingest, duplicate reuse, previews, changed sources, failures and selective repair passed");
} catch(error) {
  console.error(await page.locator("body").innerText());
  console.error(requests.slice(-8));
  throw error;
} finally {
  await browser.close();
  proc?.kill();
  await proc?.exited;
  await cleanup();
}
