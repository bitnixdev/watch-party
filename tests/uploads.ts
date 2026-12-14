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
  const dismiss = page.getByRole("button",{name:"Dismiss",exact:true});
  await dismiss.waitFor();
  assert.match(await page.innerText("#uploads"),/Document.txt/);
  assert.match(await page.innerText("#uploads"),/Broken.mp4/);
  await dismiss.click();
  await page.click("#toggle-queue");
  const chooser = page.waitForEvent("filechooser");
  await page.setViewportSize({width:375,height:680});
  await page.click("#upload");
  const photo = join(dir,"Slide.png");
  assert.equal(Bun.spawnSync(["ffmpeg","-loglevel","error","-f","lavfi","-i","color=red:size=96x128","-frames:v","1",photo]).exitCode,0);
  await (await chooser).setFiles([
    {name:"Slide.png",mimeType:"image/png",buffer:Buffer.from(await Bun.file(photo).bytes())},
    {name:"Duplicate.mp3",mimeType:"audio/mpeg",buffer:Buffer.from(await Bun.file(audio).bytes())},
  ]);
  await page.waitForFunction(()=>document.querySelectorAll("li.asset small[title*='Ready']").length === 4);
  assert.deepEqual(statuses,[201,415,201,201,201]);
  assert.equal((await readdir(join(dir,".watch-party/sources"))).length,3);
  // Interrupt the second chunk, then verify the first is not retransmitted.
  const large = join(dir,"Long.wav");
  assert.equal(Bun.spawnSync(["ffmpeg","-loglevel","error","-f","lavfi","-i","sine=duration=110",large]).exitCode,0);
  const offsets:number[] = [];
  const lostReplies:number[] = [];
  await page.route("**/upload", async route => {
    offsets.push(Number(route.request().headers()["x-upload-offset"]));
    if (offsets.length === 1 || offsets.length === 3) return;
    if (offsets.length === 5) {
      lostReplies.push((await route.fetch()).status());
      await route.abort();
    } else await route.continue();
  });
  const pick = page.waitForEvent("filechooser");
  await page.click("#upload");
  const second = page.waitForRequest(req => req.headers()["x-upload-offset"] === String(4<<20));
  const first = page.waitForRequest(req => req.headers()["x-upload-offset"] === "0");
  await (await pick).setFiles(large);
  await first;
  await page.getByRole("button",{name:"Cancel",exact:true}).click();
  await page.getByRole("button",{name:"Retry",exact:true}).click();
  await second;
  await page.getByRole("button",{name:"Cancel",exact:true}).click();
  await page.getByRole("button",{name:"Resume",exact:true}).click();
  await page.waitForFunction(()=>document.querySelectorAll("li.asset").length === 5);
  // The final reply was lost after commit: retry must not enqueue twice.
  await page.getByRole("button",{name:"Resume",exact:true}).click();
  await page.waitForSelector("#uploads",{state:"hidden"});
  assert.deepEqual(lostReplies,[201]);
  assert.deepEqual(offsets,[0,0,4<<20,4<<20,8<<20,8<<20]);
  assert.equal(await page.locator("li.asset").count(),5);
  const digest = new Bun.CryptoHasher("sha256").update(await Bun.file(large).bytes()).digest("hex");
  assert.deepEqual(await Bun.file(join(dir,".watch-party/sources",digest)).bytes(),await Bun.file(large).bytes());
  await page.click("#toggle-queue");
  await page.setViewportSize({width:1280,height:720});
  await page.click("#skip");
  await page.waitForSelector("#audio");
  await page.click("#start-playback");
  await page.waitForFunction(()=>document.querySelector("video")!.currentTime > 0.3);
  await page.click("#skip");
  await page.waitForFunction(()=>document.querySelector("video")!.videoHeight > 0);
  await page.click("#skip");
  await page.waitForFunction(()=>{
    const video = document.querySelector("video")!;
    return video.videoHeight === 128 && video.currentTime > 0.3 && Math.abs(video.duration - 10) < 0.1;
  });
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
