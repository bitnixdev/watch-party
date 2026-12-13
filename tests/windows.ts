// Real HLS, no provider network. The long fixture must not trigger a full encode.
import { chromium, webkit } from "playwright-core";
import assert from "node:assert/strict";
import { mkdir, readdir, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { identify, launch, cleanup, dir, url } from "./server";

const library = join(dir, "library");
const browser = process.env.WEBKIT ? await webkit.launch() : await chromium.launch({channel:"chrome"});
let proc: Awaited<ReturnType<typeof launch>> | undefined;
try {
  await mkdir(library);
  const video = join(library, "Long.mp4");
  const generate = Bun.spawn(["ffmpeg","-v","error","-f","lavfi","-i","testsrc2=s=426x240:r=30000/1001",
    "-f","lavfi","-i","sine=frequency=440:sample_rate=48000","-t","180","-c:v","libx264","-threads","4",
    "-preset","ultrafast","-g","60","-c:a","aac",video],{stderr:"inherit"});
  assert.equal(await generate.exited,0);
  // Keep the cold video window at 1:35 pending past the two-second overlay delay.
  // Exercise real FFmpeg progress, not a mocked WebSocket response.
  const ffmpeg = Bun.which("ffmpeg")!;
  await writeFile(join(dir,"ffmpeg"),`#!/usr/bin/env bun
const args = process.argv.slice(2);
if (args.includes("-ss") && args[args.indexOf("-ss")+1]==="92" && args.includes("-c:v"))
  args.splice(args.indexOf("-i"),0,"-readrate","0.8");
process.exit(Bun.spawnSync([${JSON.stringify(ffmpeg)},...args],{stdout:"inherit",stderr:"inherit"}).exitCode);
`,{mode:0o755});
  process.env.PATH = dir+":"+process.env.PATH;
  process.env.WATCH_LIBRARY = library;
  proc = await launch();
  const p = await browser.newPage();
  p.setDefaultTimeout(15000);
  const paths:string[] = [];
  p.on("response",r=>{
    if (r.url().includes("/hls/")) {
      paths.push(new URL(r.url()).pathname);
      if (!r.ok()) console.error("media",r.status(),r.url());
    }
  });
  await p.goto(url);
  await identify(p);
  await p.waitForSelector(".play:enabled");
  await p.click("#toggle-queue");
  await p.click("#library");
  const start=performance.now();
  await p.click('[aria-label="Add Long"]');
  await p.waitForSelector("li.asset");
  await p.click("#skip");
  await p.waitForSelector("#quality:enabled");
  await p.waitForFunction(()=>document.querySelector("#status")!.textContent!.startsWith("Long"));
  await p.click("#toggle-queue");
  await p.click(".play");
  await p.waitForFunction(()=>document.querySelector("video")!.currentTime>0.1);
  console.log("Add to playing (ms):", Math.round(performance.now()-start));
  async function seek(ms:number) {
    await p.locator("#seek").evaluate((el, ms)=>{
      (el as HTMLInputElement).valueAsNumber=ms;
      el.dispatchEvent(new Event("input"));
      el.dispatchEvent(new Event("change"));
    },ms);
    if (ms === 95000) {
      await p.waitForSelector("#loading:visible progress[value]");
      const status = await p.innerText("#loading");
      assert.match(status,/Seeking to 1:35/);
      assert.match(status,/Encoding \d+p · \d+%/);
      await p.waitForSelector("#loading",{state:"hidden"});
      assert(await p.evaluate(()=>{
        const v = document.querySelector("video")!;
        return v.paused && !v.seeking && v.readyState>=2 && Math.abs(v.currentTime-95)<0.1;
      }));
      return;
    }
    await p.waitForFunction(ms=>{
      const v=document.querySelector("video")!;
      return !v.paused && v.currentTime*1000 > ms+200 && v.currentTime*1000 < ms+4000;
    },ms);
  }
  await p.click(".play");
  await p.waitForSelector("#seek:enabled:not([inert])");
  await seek(95000);
  await p.click(".play");
  await p.waitForSelector("#seek:enabled:not([inert])");
  await seek(127000);
  await p.waitForFunction(()=>document.querySelector("video")!.currentTime>129);
  await seek(7000);
  await p.waitForFunction(()=>document.querySelector("video")!.currentTime>9);
  if (await p.getAttribute("#mute","aria-pressed")==="true") await p.click("#mute");
  await p.click("#mute");
  const audible = await p.locator("video").evaluate(async (el) => {
    const v = el as HTMLVideoElement;
    let seeks = 0;
    const count = () => seeks++;
    v.addEventListener("seeking",count);
    const start = v.currentTime;
    await new Promise(resolve=>setTimeout(resolve,4000));
    v.removeEventListener("seeking",count);
    return {seeks,muted:v.muted,advance:v.currentTime-start};
  });
  assert(!audible.muted && audible.seeks <= 2 && audible.advance > 3, JSON.stringify(audible));
  const files=await readdir(join(dir,".watch-party/artifacts"),{recursive:true});
  assert(!files.some(f=>f.endsWith("index.m3u8")));
  assert(files.some(f=>f.endsWith("/128000/0.m4s")));
  if (!process.env.WEBKIT) assert(!files.some(f=>f.includes("/64000/")));
  const master = paths.findLast(p=>p.endsWith("master.m3u8"))!;
  const root = url+master.slice(0,master.lastIndexOf("/")+1);
  assert.equal((await fetch(root+"720/0.m4s")).status,404);
  assert.equal((await fetch(root+"144/999999.m4s")).status,404);
  const parts:Uint8Array[]=[];
  for (const file of ["init.mp4","0.m4s","1.m4s","2.m4s","3.m4s","4.m4s","5.m4s","6.m4s","7.m4s","8.m4s"]) {
    const r = await fetch(root+"144/"+file);
    assert(r.ok,file);
    parts.push(new Uint8Array(await r.arrayBuffer()));
  }
  const probe = Bun.spawnSync(["ffprobe","-v","error","-select_streams","v","-show_entries",
    "packet=pts_time","-of","json","pipe:0"],{stdin:Buffer.concat(parts)});
  assert.equal(probe.exitCode,0);
  const packets:{pts_time:string}[]=JSON.parse(probe.stdout.toString()).packets;
  assert.equal(packets.length,Math.ceil(36*30000/1001));
  for(const [i,packet] of packets.entries()) assert(Math.abs(Number(packet.pts_time)-i*1001/30000)<0.001,"source timestamp "+i);
  for (const track of ["audio","144"]) {
    const playlist=await (await fetch(root+track+"/index.m3u8")).text();
    const last=playlist.trim().split("\n").at(-2);
    assert((await fetch(root+track+"/"+last)).ok,track+" tail unavailable");
  }
  console.log("On-demand HLS seeks, window boundaries, source timestamps and tail passed");
} catch(error) {
  for (const page of browser.contexts().flatMap(c=>c.pages())) {
    console.error(await page.innerText("body"));
    console.error(await page.evaluate(()=>{const v=document.querySelector("video")!; return [v.currentTime,v.readyState,v.duration,v.error?.message]}));
  }
  throw error;
} finally {
  await browser.close();
  proc?.kill();
  if(proc) await proc.exited;
  await cleanup();
}
