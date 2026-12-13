import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { resolve } from "node:path";

import type { Page } from "playwright-core";

export async function identify(page: Page, name = "Alex") {
  await page.waitForSelector("#identity[open], #quality:enabled");
  if (await page.isVisible("#identity")) {
    await page.fill("#display-name",name);
    await page.press("#display-name","Enter");
  }
}

export async function chooseQuality(page: Page, value: string) {
  await page.click("#quality");
  await page.click(`#qualities button[value="${value}"]`);
}

export let url = "";
export const dir = await mkdtemp(resolve(tmpdir(), "watch-party-"));
const binary = resolve("target/debug/watch-party");
export async function launch() {
  const proc = Bun.spawn([binary,"demo"], {cwd: dir, env:{...process.env,WATCH_ORIGIN:undefined,WATCH_CONFIG:undefined,WATCH_PORT:url ? new URL(url).port : "0"}, stdout: "pipe", stderr: "inherit"});
  for await (const chunk of proc.stdout) {
    const address = new TextDecoder().decode(chunk).match(/http:\/\/127\.0\.0\.1:\d+/);
    if (address) { url = address[0]; return proc; }
  }
  throw new Error("Service did not start.");
}

export async function cleanup() {
  await rm(dir,{recursive:true,force:true});
}
