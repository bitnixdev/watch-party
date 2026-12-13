// A split-format provider stalls mid-download until Chrome plays the prefix.
import {chromium,webkit} from "playwright-core";
import {join} from "node:path";
import {writeFile,readdir} from "node:fs/promises";
import assert from "node:assert/strict";
import { identify,dir,url,launch,cleanup} from "./server";

const browser=await (process.env.WEBKIT ? webkit.launch() : chromium.launch({channel:"chrome"}));
let proc:Awaited<ReturnType<typeof launch>>|undefined;
try {
  const run=(...args:string[])=>{
    const r=Bun.spawnSync(["ffmpeg","-v","error",...args],{cwd:dir});
    assert.equal(r.exitCode,0,r.stderr.toString());
  };
  run("-f","lavfi","-i","testsrc2=size=480x270:rate=25","-f","lavfi","-i","sine=frequency=440",
    "-t","90","-c:v","libx264","-preset","ultrafast","-c:a","aac","full.mp4");
  run("-i","full.mp4","-an","-c","copy","-movflags","+frag_keyframe+empty_moov+default_base_moof","video.mp4");
  run("-i","full.mp4","-vn","-c","copy","audio.m4a");
  await writeFile(join(dir,"yt-dlp"),`#!/usr/bin/env bun
import {copyFileSync,existsSync,readFileSync,writeFileSync,unlinkSync} from "node:fs";
const base=process.env.FIXTURE+"/";
if (process.argv.includes("--simulate")) {console.log(JSON.stringify({title:"Slow",duration:90}));process.exit(0);}
if (process.argv.includes("--write-thumbnail")) process.exit(1);
if (!process.argv[process.argv.indexOf("-f")+1].includes("ba[protocol=https]+bv")) process.exit(1);
copyFileSync(base+"audio.m4a","video.f140.m4a");
writeFileSync("video.f137.mp4.part",readFileSync(base+"video.mp4").subarray(0,8<<20));
for(let n=0;n<400 && !existsSync(base+"finish");n++) Bun.sleepSync(100);
unlinkSync("video.f140.m4a");unlinkSync("video.f137.mp4.part");
copyFileSync(base+"full.mp4","video.mp4");
console.log("Complete");`,{mode:0o755});
  process.env.PATH=dir+":"+process.env.PATH;
  process.env.FIXTURE=dir;
  proc=await launch();
  const p=await browser.newPage();
  p.setDefaultTimeout(16000);
  await p.goto(url);
  await identify(p);
  await p.click("#toggle-queue");
  await p.fill("#url","https://youtu.be/abcdefgh-_0");
  await p.click("#fetch");
  await p.click("#enqueue");
  await p.click('li.asset [data-action="play_entry"]');
  await p.waitForFunction(()=>document.querySelector("video")!.currentTime>1);
  assert.match(await p.innerText("#status"),/Downloading/);
  assert.equal((await readdir(join(dir,".watch-party/sources"))).length,0);
  const end=Number(await p.locator("#seek").getAttribute("max"));
  assert(end>=16000 && end<90000);
  await p.locator("#seek").evaluate((el:HTMLInputElement,end)=>{
    el.value=String(end-800);
    el.dispatchEvent(new Event("change"));
  },end);
  await p.waitForFunction(end=>document.querySelector("video")!.currentTime>=end/1000-0.25,end);
  await p.waitForTimeout(1000);
  assert.match(await p.innerText("#status"),/Downloading/);
  await Bun.write(join(dir,"finish"),"");
  await p.waitForFunction(()=>document.querySelector("#status")!.textContent!.startsWith("Complete"));
  await p.waitForFunction(end=>{const v=document.querySelector("video")!;return !v.paused && v.duration>=89 && v.currentTime>end/1000+1;},end);
  console.log("Playback before source completion and handoff passed");
} finally {
  await Bun.write(join(dir,"finish"),"");
  proc?.kill(); await proc?.exited;
  await browser.close(); await cleanup();
}
