// Exercise the adapter and download lifecycle without contacting any service.
import { chromium } from "playwright-core";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import assert from "node:assert/strict";
import { identify, launch, cleanup, dir, url } from "./server";

const browser = await chromium.launch({channel:"chrome"});
let proc: Awaited<ReturnType<typeof launch>>|undefined;
try {
  const video = join(dir,"sample.mp4");
  const cmd=Bun.spawn(["ffmpeg","-v","error","-f","lavfi","-i","testsrc2=size=256x144:rate=25",
    "-f","lavfi","-i","sine=frequency=440","-t","6","-c:v","libx264","-c:a","aac",video]);
  assert.equal(await cmd.exited,0);
  const cover=join(dir,"cover.png");
  assert.equal(Bun.spawnSync(["ffmpeg","-v","error","-f","lavfi","-i","color=red:s=120x120","-frames:v","1","-update","1",cover]).exitCode,0);
  process.env.COVER=cover;
  const bin=join(dir,"bin");
  await mkdir(bin);
  const calls=join(dir,"calls");
  await writeFile(join(bin,"curl"),`#!/usr/bin/env bun
import {copyFileSync} from "node:fs";
const url = process.argv.at(-1);
if (url === "https://cdn.syndication.twimg.com/tweet-result?id=777&token=1") {
  console.log(JSON.stringify({text:"Test slide", mediaDetails:[1,2].map(n =>
    ({type:"photo",media_url_https:"https://pbs.twimg.com/media/slide"+n+".png"}))}));
} else if (url === "https://pbs.twimg.com/media/slide2.png?name=orig") {
  copyFileSync(process.env.COVER,process.argv[process.argv.indexOf("-o")+1]);
} else process.exit(1);
`,{mode:0o755});
  await writeFile(join(bin,"yt-dlp"),`#!/usr/bin/env bun
import {appendFileSync,copyFileSync} from "node:fs";
if (process.argv.includes("--simulate")) {
  if (!process.argv.includes("--skip-download") || process.argv.includes("--no-simulate")) process.exit(1);
  appendFileSync(process.env.CALLS+".metadata",process.argv.at(-1)+"\\n");
  console.log(JSON.stringify({title:"A <video> & title",uploader:"Demo channel",duration:65,extractor:"youtube"}));
  process.exit(0);
}
if (process.argv.includes("--write-thumbnail")) {
  if (!process.argv.includes("--skip-download") || !process.argv.includes("thumbnail:cover.%(ext)s")) process.exit(1);
  appendFileSync(process.env.CALLS+".covers",process.argv.at(-1)+"\\n");
  if (process.argv.at(-1).endsWith("resumeJob01")) appendFileSync("cover.png","broken");
  else copyFileSync(process.env.COVER,"cover.png");
  process.exit(0);
}
appendFileSync(process.env.CALLS,JSON.stringify(process.argv.slice(2))+"\\n");
if (process.argv.at(-1).endsWith("resumeJob01") && !require("node:fs").existsSync(process.env.CALLS+".started")) {
  appendFileSync(process.env.CALLS+".started","yes");
  await Bun.sleep(2000);
  process.exit(1);
}
copyFileSync(process.env.SAMPLE,"video.mp4");
console.log("A <video> & title");
`,{mode:0o755});
  process.env.PATH=bin+":"+process.env.PATH;
  process.env.CALLS=calls;
  process.env.SAMPLE=video;
  delete process.env.WATCH_LIBRARY;
  proc=await launch();
  const p=await browser.newPage();
  p.setDefaultTimeout(14000);
  await p.goto(url);
  await identify(p);
  await p.click("#toggle-queue");
  async function enqueue(source:string) {
    await p.fill("#url",source);
    await p.click("#fetch");
    await p.click("#enqueue");
    await p.waitForSelector("#fetch:visible");
  }
  await p.waitForSelector("#url");
  assert.equal(await p.getAttribute("#url","data-1p-ignore"),"true");
  assert.equal(await p.getByRole("textbox",{name:"Playlist video link"}).count(),1);
  for (const attr of ["autocomplete","autocorrect"]) assert.equal(await p.getAttribute("#url",attr),"off");
  await p.fill("#url","https://example.com/watch?v=abcdefgh-_0");
  await p.click("#fetch");
  await p.waitForSelector("#metadata:has-text('single public video')");
  assert.equal(await p.locator("#queue li").count(),1);
  assert(await p.isHidden("#enqueue"));
  assert.equal(await p.inputValue("#url"),"https://example.com/watch?v=abcdefgh-_0");
  await p.fill("#url","https://youtu.be/abcdefgh-_0");
  await p.press("#url","Enter");
  await p.waitForSelector("#enqueue");
  assert.match(await p.innerText("#metadata"), /Demo channel · 1:05/);
  assert.equal(await p.locator("#metadata video").count(),0);
  assert.equal(await p.locator("#queue li").count(),1);
  assert(!await Bun.file(calls).exists());
  await p.fill("#url","https://youtu.be/abcdefgh-_0?t=10");
  assert(await p.isHidden("#enqueue"));
  assert.equal(await p.innerText("#metadata"),"");
  await enqueue("https://youtu.be/abcdefgh-_0?t=10");
  assert.equal(await p.inputValue("#url"),"");
  await enqueue("https://www.youtube.com/watch?v=abcdefgh-_0&list=ignored");
  await p.waitForFunction(()=>document.querySelectorAll('li.asset small[title*="Ready"]').length===2);
  assert((await p.innerText("#queue")).includes("A <video> & title"));
  assert.equal(await p.locator("#queue video").count(),0);
  await p.waitForFunction(()=>Array.from(document.querySelectorAll<HTMLImageElement>("li.asset img")).filter(i=>i.naturalWidth===108 && i.naturalHeight===108).length===2);
  const artwork = await p.locator("li.asset img").first().getAttribute("src");
  assert.match(artwork!,/^\/thumbnail\/\d+$/);
  const response=await fetch(url+artwork);
  assert.equal(response.headers.get("content-type"),"image/jpeg");
  assert.equal(await readFile(calls+".covers","utf8"),"https://www.youtube.com/watch?v=abcdefgh-_0\n");
  const remove = p.locator('li.asset [data-action="remove"]').first();
  await remove.click();
  await remove.click();
  await p.waitForSelector("li.asset",{state:"detached"});
  assert.equal((await fetch(url+artwork)).status,404);
  proc.kill();
  await proc.exited;
  proc=await launch();
  await p.waitForSelector("#quality:enabled");
  const lookups = await readFile(calls+".metadata","utf8");
  await enqueue("https://youtube.com/shorts/abcdefgh-_0");
  assert.equal(await readFile(calls+".metadata","utf8"),lookups);
  await p.waitForSelector('li.asset small[title*="Ready"]');
  await p.waitForFunction(()=>document.querySelector<HTMLImageElement>("li.asset img")?.naturalWidth===108);
  assert.equal(await readFile(calls+".covers","utf8"),"https://www.youtube.com/watch?v=abcdefgh-_0\n");
  const args=JSON.parse((await readFile(calls,"utf8")).trim());
  assert.equal(args.at(-1),"https://www.youtube.com/watch?v=abcdefgh-_0");
  assert(args.includes("--proxy"));
  assert.equal(args[args.indexOf("--proxy")+1],"");
  assert(args.includes("--no-playlist") && args.includes("--ignore-config"));
  assert(args[args.indexOf("-f")+1].includes("height<=1080"));
  await enqueue("https://youtu.be/resumeJob01");
  const started = Bun.file(calls+".started");
  for(let i=0; i<100 && !(await started.exists()); i++) await Bun.sleep(30);
  assert(await started.exists());
  proc.kill();
  await proc.exited;
  proc=await launch();
  await p.waitForFunction(()=>document.querySelectorAll('li.asset small[title*="Ready"]').length===2);
  // Identical media under another post with unreadable artwork uses a video frame.
  await p.waitForFunction(()=>document.querySelector<HTMLImageElement>("li.asset:last-child img")?.naturalWidth===192);
  assert.equal((await readFile(calls,"utf8")).trim().split("\n").length,3);
  await enqueue("https://twitter.com/demo/status/123456789?s=20");
  await enqueue("https://x.com/demo/status/123456789");
  await enqueue("https://www.tiktok.com/@creator/video/7232398765123456789?tracking=drop");
  await enqueue("https://vm.tiktok.com/ZTest123/");
  await enqueue("https://www.facebook.com/reel/123456789/");
  await p.waitForFunction(()=>document.querySelectorAll('li.asset small[title*="Ready"]').length===7);
  await enqueue("https://twitter.com/demo/status/777/photo/2");
  await p.waitForFunction(()=>document.querySelectorAll('li.asset small[title*="Ready"]').length===8);
  assert.match(await p.innerText("#queue"),/Photo 2: Test slide/);
  const downloads:string[][]=(await readFile(calls,"utf8")).trim().split("\n").slice(3).map(line=>JSON.parse(line));
  assert.deepEqual(downloads.map(argv=>argv.at(-1)).sort(), [
    "https://x.com/i/status/123456789",
    "https://www.tiktok.com/share/video/7232398765123456789",
    "https://vm.tiktok.com/ZTest123/",
    "https://www.facebook.com/reel/123456789",
  ].sort());
  for (const argv of downloads) {
    assert(argv.includes("--no-cookies") && argv.includes("--no-cookies-from-browser"));
    assert.equal(argv[argv.indexOf("--playlist-items")+1],"1");
    assert.equal(argv[argv.indexOf("--use-extractors")+1],"default,-generic");
    assert.equal(argv.at(-2),"--");
  }
  console.log("Offline adapter: public posts, canonical URLs, coalescing, cached restart and interrupted acquisition passed");
} finally {
  await browser.close();
  proc?.kill();
  await proc?.exited;
  await cleanup();
}
