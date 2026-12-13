import { chromium } from "playwright-core";
import assert from "node:assert/strict";
import { readdir } from "node:fs/promises";
import { join } from "node:path";
import { identify, launch, cleanup, dir, url } from "./server";

const browser = await chromium.launch({channel:"chrome"});
const page = await browser.newPage();
page.setDefaultTimeout(15000);
const proc = await launch();
try {
  const audio = join(dir,"Song.mp3"), video = join(dir,"Movie.mp4");
  assert.equal(Bun.spawnSync(["ffmpeg","-loglevel","error","-f","lavfi","-i","sine=duration=20",audio,
    "-f","lavfi","-i","testsrc2=size=160x90:duration=5",video],{stderr:"inherit"}).exitCode,0);
  await page.goto(url);
  await identify(page);
  const dataTransfer = await page.evaluateHandle(([sound, movie]) => {
    const dt = new DataTransfer();
    dt.items.add(new File([new Uint8Array(sound)], "Song.mp3"));
    dt.items.add(new File(["private"], "Document.txt"));
    dt.items.add(new File(["not media"], "Broken.mp4"));
    dt.items.add(new File([new Uint8Array(movie)], "Movie.mp4"));
    return dt;
  }, [Array.from(await Bun.file(audio).bytes()),Array.from(await Bun.file(video).bytes())]);
  const statuses: number[] = [];
  page.on("response", r => { if (r.url() === url+"/upload") statuses.push(r.status()); });
  await page.dispatchEvent("main","dragenter",{dataTransfer});
  await page.waitForSelector("#drop-media");
  await page.evaluate(dt => {
    document.body.dispatchEvent(new DragEvent("drop",{dataTransfer:dt,bubbles:true}));
    if (!document.querySelector("#uploads:popover-open progress") ||
        !document.querySelector("#uploads")!.textContent?.includes("2 waiting")) throw Error("Missing upload queue");
  },dataTransfer);
  await page.waitForSelector("#uploads progress",{state:"hidden"});
  await page.waitForSelector("#uploads button");
  assert.match(await page.innerText("#uploads"),/Document.txt/);
  assert.match(await page.innerText("#uploads"),/Broken.mp4/);
  await page.click("#uploads button");
  await page.click("#toggle-queue");
  const chooser = page.waitForEvent("filechooser");
  await page.setViewportSize({width:375,height:680});
  await page.click("#upload");
  await (await chooser).setFiles({name:"Duplicate.mp3",mimeType:"audio/mpeg",buffer:Buffer.from(await Bun.file(audio).bytes())});
  await page.waitForFunction(()=>document.querySelectorAll("li.asset small[title*='Ready']").length === 3);
  assert.deepEqual(statuses,[201,415,201,201]);
  assert.equal((await readdir(join(dir,".watch-party/sources"))).length,2);
  await page.click("#toggle-queue");
  await page.setViewportSize({width:1280,height:720});
  await page.click("#skip");
  await page.waitForSelector("#audio");
  await page.click("#start-playback");
  await page.waitForFunction(()=>document.querySelector("video")!.currentTime > 0.3);
  await page.click("#skip");
  await page.waitForFunction(()=>document.querySelector("video")!.videoHeight > 0);
  assert.equal(await page.locator("#quality").getAttribute("value"),"auto");
} catch (error) {
  console.error(await page.innerText("body"));
  throw error;
} finally {
  await browser.close();
  proc.kill();
  await proc.exited;
  await cleanup();
}
