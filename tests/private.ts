// An ephemeral TLS terminator forwards HTTP and upgrades to a private Unix
// socket. Never bind the test proxy to the LAN or use production credentials.
import { Database } from "bun:sqlite";
import { chromium } from "playwright-core";
import { createServer } from "node:tls";
import { connect } from "node:net";
import { readFile } from "node:fs/promises";
import { join,resolve } from "node:path";
import { once } from "node:events";
import assert from "node:assert/strict";
import { identify, chooseQuality, dir,cleanup } from "./server";

const binary=resolve("target/debug/watch-party");
const socket=join(dir,"app.sock");
const cert=Bun.spawn(["openssl","req","-x509","-newkey","rsa:2048","-nodes","-days","1",
  "-subj","/CN=localhost","-keyout","key.pem","-out","cert.pem"],{cwd:dir,stderr:"pipe"});
assert.equal(await cert.exited,0);
const proxy=createServer({
  key:await readFile(join(dir,"key.pem")),cert:await readFile(join(dir,"cert.pem")),
},client=>{
  const backend=connect(socket);
  client.on("error",()=>backend.destroy());
  backend.on("error",()=>client.destroy());
  client.on("close",()=>backend.destroy());
  backend.on("close",()=>client.destroy());
  client.pipe(backend).pipe(client);
});
proxy.listen(0,"127.0.0.1");
await once(proxy,"listening");
const address=proxy.address();
assert(address && typeof address!=="string");
const origin="https://127.0.0.1:"+address.port;
const config=join(dir,"watch-party.json");
await Bun.write(config,JSON.stringify({youtube:false,maxClients:4,future:{tiers:[1,2]}}));
const env={...process.env,WATCH_CONFIG:config,WATCH_ORIGIN:origin,WATCH_SOCKET:socket,WATCH_LIBRARY:undefined};
function admin(...args:string[]) {
  const result=Bun.spawnSync([binary,...args],{cwd:dir,env});
  assert.equal(result.exitCode,0,result.stderr.toString());
  return result.stdout.toString().trim();
}
async function launch(){
  const server=Bun.spawn([binary],{cwd:dir,env,stdout:"pipe",stderr:"inherit"});
  for await (const data of server.stdout) {
    if (new TextDecoder().decode(data).includes(origin)) return server;
  }
  throw new Error("No private listener");
}
const browser=await chromium.launch({channel:"chrome"});
const newPage=async()=>{
  const page=await browser.newPage({ignoreHTTPSErrors:true});
  page.setDefaultTimeout(8000);
  page.on("pageerror",e=>console.error(e.message));
  return page;
};
let proc:Awaited<ReturnType<typeof launch>>|undefined;
try {
  const first=admin("invite");
  assert(first.startsWith(origin+"/invite#"));
  assert.match(admin("access"), /Invite 1 never expires/);
  const db = new Database(join(dir,".watch-party/access.sqlite"));
  db.run("UPDATE invites SET issued=unixepoch()-864000, expires=unixepoch()-1");
  assert.notEqual(Bun.spawnSync([binary,"keep-invite","1"],{cwd:dir,env}).exitCode,0);
  assert.match(admin("access"), /Invite 1 expires .* UTC/);
  assert.notEqual(Bun.spawnSync([binary,"demo"],{cwd:dir,env:{...env,WATCH_ORIGIN:undefined},timeout:2000}).exitCode,0);
  assert.notEqual(Bun.spawnSync([binary,"access"],{cwd:dir,env:{...env,WATCH_ORIGIN:"https://other.test"}}).exitCode,0);
  proc=await launch();
  const a=await newPage(),b=await newPage(),guest=await newPage();
  const anon=guest.request;
  for (const path of ["/","/room","/session","/browse/library","/browse/recent","/scripts/client.js","/style.css","/thumbnail/1","/fixture.jpg","/hls/1/1/master.m3u8",
    "/hls/1/1/240/index.m3u8","/hls/1/1/240/init.mp4","/hls/1/1/240/0.m4s",
    "/hls/1/1/audio/0.m4s","/hls/1/1/preview/index.vtt","/hls/1/1/preview/0.jpg"]){
    const result=await anon.get(origin+path,{headers:{Origin:origin,Range:"bytes=0-19"}});
    assert.equal(result.status(),401,path);
  }
  const data={invite:first.split("#")[1]};
  assert.equal((await anon.post(origin+"/session",{data,headers:{Origin:origin}})).status(),403);
  db.run("UPDATE invites SET expires=unixepoch()+3600");
  admin("keep-invite","1");
  assert.match(admin("access"), /Invite 1 never expires/);
  db.close();
  for (const bad of ["https://wrong.test","null",""]) {
    const r=await anon.post(origin+"/session",{data,headers:{Origin:bad}});
    assert.equal(r.status(),403);
  }
  assert.equal((await anon.post(origin+"/session",{data:{invite:"0".repeat(64)},headers:{Origin:origin}})).status(),403);
  async function enter(page: typeof a,link:string,saved = "auto"){
    const urls:string[]=[];
    page.on("request",r=>urls.push(r.url()));
    const result=await page.goto(link);
    assert.equal(result?.headers()["referrer-policy"],"no-referrer");
    await identify(page);
    await page.waitForSelector("#quality:enabled");
    assert.equal(await page.locator(".enter,.join").count(),0);
    assert.equal(page.url(),link);
    assert(await page.locator("#sources").isHidden());
    assert(await page.locator("#playlist").isHidden());
    assert.equal(await page.locator("header").count(),0);
    assert.equal(await page.locator("footer :is(#viewer-count,#quality,#toggle-queue)").count(),3);
    await page.click("#toggle-queue");
    assert(await page.locator("#library").isVisible());
    await page.click("#toggle-queue");
    assert(!urls.some(x=>x.includes(link.split("#")[1])));
    assert.equal(await page.getAttribute("#quality","value"),saved);
    await page.waitForSelector(".play:enabled");
    const [cookie]=await page.context().cookies();
    assert(cookie.secure && cookie.httpOnly && cookie.sameSite==="Strict" && cookie.name.startsWith("__Host-"));
    assert.equal(await page.evaluate(()=>document.cookie),"");
  }
  await enter(a,first);
  await enter(b,a.url());
  assert.equal((await anon.post(origin+"/upload",{headers:{Origin:origin}})).status(),401);
  assert.equal((await a.request.post(origin+"/upload",{headers:{Origin:"https://wrong.test"}})).status(),403);
  assert.equal((await a.request.post(origin+"/metadata",{data:"https://youtu.be/abcdefgh-_0",headers:{Origin:origin}})).status(),400);
  assert.equal((await anon.post(origin+"/metadata",{data:"https://youtu.be/abcdefgh-_0",headers:{Origin:origin}})).status(),401);
  const wsHeaders={Origin:"https://wrong.test",Connection:"Upgrade",Upgrade:"websocket",
    "Sec-WebSocket-Version":"13","Sec-WebSocket-Key":"dGhlIHNhbXBsZSBub25jZQ=="};
  assert.equal((await a.request.get(origin+"/room",{headers:wsHeaders})).status(),403);
  assert.equal((await a.request.post(origin+"/logout",{headers:{Origin:"https://wrong.test"}})).status(),403);
  const stream=a.waitForRequest(r=>r.url().endsWith("master.m3u8"));
  await chooseQuality(a,"240");
  const master=(await stream).url();
  const segment=master.replace("master.m3u8","audio/0.m4s");
  assert.equal((await b.request.get(master)).status(),404);
  assert.equal((await b.request.get(segment)).status(),404);
  assert.equal((await a.request.get(segment,{headers:{Range:"bytes=0-19"}})).status(),206);
  await a.click(".play");
  await a.waitForFunction(()=>document.querySelector("video")!.currentTime>0.1);
  await chooseQuality(b,"144");
  await b.click(".play");
  await b.waitForFunction(()=>document.querySelector("video")!.currentTime>0.1);
  await b.reload();
  await b.click(".play");
  await b.waitForFunction(()=>document.querySelector("video")!.currentTime>0.1);
  assert.equal(await b.getAttribute("#quality","value"),"144");
  assert(await b.locator("#playlist").isHidden());
  // Two active viewers plus two idle connections fill the room. Reject the
  // next upgrade without stalling the existing viewers or media requests.
  const admitted=await b.evaluate(async()=>{
    const sockets:WebSocket[]=[];
    const outcomes=[];
    for(let i=0;i<3;i++){
      outcomes.push(await new Promise<boolean>(resolve=>{
        const socket=new WebSocket("wss://"+location.host+"/room");
        sockets.push(socket);
        socket.onopen=()=>resolve(true);
        socket.onerror=()=>resolve(false);
      }));
    }
    for(const socket of sockets) socket.close();
    return outcomes.filter(Boolean).length;
  });
  assert.equal(admitted,2);
  assert.equal((await a.request.get(master)).status(),200);
  assert(admin("access").includes("session 2"));
  admin("revoke-session","1");
  assert.equal((await a.request.get(segment)).status(),401);
  await a.waitForSelector("text=Open a valid invitation");
  assert.equal((await b.request.get(origin+"/session")).status(),204);
  proc.kill(); await proc.exited;
  proc=await launch();
  await b.reload();
  await b.waitForSelector(".play:enabled");
  assert.equal(b.url(),first);
  const replacement=admin("rotate");
  assert.match(admin("access"), /Invite 2 never expires/);
  await b.waitForSelector("text=Open a valid invitation");
  assert.equal((await anon.post(origin+"/session",{data,headers:{Origin:origin}})).status(),403);
  await enter(guest,replacement);
  assert.equal(await guest.locator("#leave,#logout,#more").count(),0);
  assert.equal((await guest.request.post(origin+"/logout",{headers:{Origin:origin}})).status(),204);
  await guest.waitForSelector("text=Open a valid invitation");
  assert.equal((await anon.get(origin+"/session")).status(),401);
  await enter(b,replacement,"144");
  admin("revoke-invite","2");
  await b.waitForSelector("text=Open a valid invitation");
  console.log("HTTPS invitation, cookie, origin, media ownership, revocation, rotation, restart and logout passed");
} finally {
  await browser.close();
  proxy.close();
  proc?.kill();await proc?.exited;
  await cleanup();
}
