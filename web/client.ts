import { Delivery, type Policy } from "./media";
import { Clock, correction } from "./sync";

type Entry = {
  title:string; stage:string; error?:string; duration:number; playable:boolean;
  preview:boolean; qualities:number[]; steps?:number[];
};
type Room = {
  entries:Record<number,Entry>; recent:number[];
  queue: number[]; entry: number | null; generation: number; revision: number;
  position: number; playing: boolean;
};
type Snapshot = {
  duration:number; policies:Policy[]; library:{id:string;title:string}[]; youtube:boolean;
  room: Room; anchor: number | null; barrier: number;
  active: number[]; waiting: number[];
};

const el = <T extends HTMLElement = HTMLElement>(selector: string) => document.querySelector<T>(selector)!;
const button = (selector: string) => el<HTMLButtonElement>(selector);
const video = el<HTMLVideoElement>("video");
const seek = el<HTMLInputElement>("#seek");
const quality = el<HTMLSelectElement>("#quality");
const notice = el("#notice");
const sources = el<HTMLFormElement>("#sources");
const source = el<HTMLSelectElement>("#source");
const url = el<HTMLInputElement>("#url");
const preview = el("#preview");
const previews = el<HTMLInputElement>("#previews");
try { previews.checked = localStorage.getItem("previews") === "on"; } catch {}
previews.onchange = () => {
  try { localStorage.setItem("previews", previews.checked ? "on" : "off"); } catch {}
};
function current(s = state) { return s?.room.entries[s.room.entry ?? 0]; }
function playable(s = state) { return !!s?.room.entry && (current(s)?.playable ?? true); }
function title(room: Room, id: number) { return room.entries[id]?.title ?? "Test clip " + id; }
const join = button(".join");
const play = button(".play");
const add = button(".add");
const skip = button("#skip");
const resume = button("#continue");
const mute = button("#mute");
const leave = button("#leave");
const logout = button("#logout");
let signingOut = false;
logout.onclick = async () => {
  signingOut = logout.disabled = true;
  try {
    const result = await fetch("/logout",{method:"POST"});
    if (result.ok || result.status === 401) { location.replace("/"); return; }
  } catch { /* keep the session visible until the server confirms logout */ }
  signingOut = logout.disabled = false;
  notice.textContent = "Could not sign out. Try again.";
  if (ws.readyState === WebSocket.CLOSED) connect();
};

let ws: WebSocket;
let clock = new Clock();
let viewer: number, duration: number;
let sentBytes = 0;
let lastMessage = 0;
const delivery = new Delivery(video, quality, exitPlayback);
const limit = el("#limit");
let state: Snapshot | undefined;
let joined = false;
let active = false;
let aligning = true;
let starting = false;
let scrub: Room | undefined;
let queueKey = "";
type Intent = { op: string; data: string; label: string; lastSent: number };
const pending = new Map<string, Intent>();
video.muted = true;
video.preservesPitch = true;
let policyRequest = 0;

function requestPolicy() {
  if (playable() && state?.policies.some(p=>p.id===quality.value)) send({ type:"policy", id:quality.value, entry:state?.room.entry, request:++policyRequest });
}

function send(data: object) {
  if (ws.readyState === WebSocket.OPEN) ws.send(JSON.stringify(data));
}

// One outstanding intent per control group. Keep the exact operation and
// entry/generation stable across slow acknowledgments and reconnects.
function transmit(intent: Intent) {
  if (ws.readyState !== WebSocket.OPEN) return;
  intent.lastSent = performance.now();
  ws.send(intent.data);
}

function command(action: string, args: { source?:string; id?:number; before?:number|null; position?:number; barrier?:number } = {}, room = state?.room) {
  const key = ["add","enqueue","restore"].includes(action) ? "add" : args.id ? "entry:" + args.id : "transport";
  if (!room || pending.has(key) || ws.readyState !== WebSocket.OPEN) return;
  notice.textContent = "";
  const op = crypto.randomUUID();
  const data = JSON.stringify({ type:"command", op, entry:room.entry, generation:room.generation, action, ...args });
  const label = action === "seek" ? "seek to " + stamp(args.position!) : action;
  const intent = { op, data, label, lastSent:0 };
  pending.set(key, intent);
  transmit(intent);
  render();
}

setInterval(() => {
  if (ws.readyState !== WebSocket.OPEN) return;
  const now = performance.now();
  if (now - lastMessage > 10000) { ws.close(); return; }
  if (!state) return;
  for (const intent of pending.values()) if (now - intent.lastSent > 3000) transmit(intent);
}, 500);

function ping() { send({ type: "ping", sent: performance.now() }); }

function connect() {
  ws = new WebSocket((location.protocol === "https:" ? "wss://" : "ws://") + location.host + "/room");
  ws.onopen = () => { lastMessage = performance.now(); ping(); };
  ws.onmessage = event => {
    lastMessage = performance.now();
    const msg = JSON.parse(event.data);
    switch (msg.type) {
      case "hello":
        viewer = msg.viewer;
        logout.hidden = !msg.private;
        sentBytes = 0;
        if (joined) send({ type: "join" });
        for (const intent of pending.values()) transmit(intent);
        break;
      case "policy":
        if (msg.request !== policyRequest) break;
        if (!msg.url && state?.room.entry) break;
        if (delivery.accept(msg.id,msg.url) && joined && state) {
          aligning = true;
          delivery.attach(target(state),true);
        }
        render();
        break;
      case "pong":
        sentBytes = msg.bytes;
        clock.observe(msg.sent, msg.now, performance.now());
        break;
      case "ack":
        for (const [key,intent] of pending) {
          if (intent.op === msg.op) pending.delete(key);
        }
        render();
        if (!msg.ok) notice.textContent = "Could not apply this change. Check the source or queue and try again.";
        break;
      case "state":
        receive(msg);
    }
  };
  ws.onclose = async () => {
    state = undefined;
    active = false;
    aligning = true;
    clock = new Clock();
    delivery.reset();
    render();
    if (signingOut) return;
    if (location.protocol === "https:") {
      try {
        if ((await fetch("/session",{signal:AbortSignal.timeout(4000)})).status === 401) {
          location.replace("/");
          return;
        }
      } catch { /* transient outage: reconnect with pending operation IDs */ }
    }
    if (!signingOut) setTimeout(connect, 800);
  };
}

function receive(next: Snapshot) {
  if (state && next.room.revision < state.room.revision) return;
  const changed = !state || state.room.entry !== next.room.entry || playable(state) !== playable(next);
  const previous = state?.policies.find(p=>p.id===quality.value)?.bytes;
  const refresh = !state || changed || JSON.stringify(state.policies)!==JSON.stringify(next.policies);
  const reset = next.room.generation !== state?.room.generation || next.barrier !== state?.barrier;
  state = next;
  duration = next.duration;
  seek.max = String(duration);
  if (refresh) delivery.init(next.policies);
  const eligible = next.policies.find(p=>p.id===quality.value);
  // Keep the existing stream during preparation unless the selected ceiling
  // just gained a rendition or the current playlist is no longer eligible.
  if (changed || (refresh && previous !== eligible?.bytes)) {
    ++policyRequest;
    scrub = undefined;
    preview.hidden = true;
    delivery.reset();
    requestPolicy();
  }
  if (reset) aligning = true;
  const wasActive = active;
  active = next.active.includes(viewer);
  if (wasActive && !active && joined) {
    exitPlayback("You left the active group. Join again to catch up.");
  }
  render();
  sync();
  if (reset || active !== wasActive) report();
}

function target(s: Snapshot) {
  const now = clock.now(performance.now());
  const elapsed = now === null || s.anchor === null ? 0 : Math.max(0, now - s.anchor);
  return Math.min(duration, s.room.position + elapsed);
}

function ahead() {
  const ranges = video.buffered;
  for (let i = 0; i < ranges.length; i++) {
    if (ranges.start(i) <= video.currentTime + 0.02 && ranges.end(i) >= video.currentTime)
      return Math.round((ranges.end(i) - video.currentTime) * 1000);
  }
  return 0;
}

function report() {
  if (!state || !joined || !active) return;
  const { entry, generation } = state.room;
  const ready = delivery.available && playable() && video.readyState >= 3 && !video.seeking && !aligning;
  send({ type: "report", entry, generation, barrier: state.barrier,
    position: Math.round(video.currentTime * 1000), ahead: ahead(), ready,
    stalled: !!entry && delivery.available && !delivery.switching && !video.ended && (video.readyState < 3 || video.seeking || aligning) });
}

function startVideo() {
  if (starting) return;
  starting = true;
  video.play().catch(error => {
    if (error.name !== "AbortError" && joined)
      exitPlayback("Playback was blocked. Join again to retry.");
  }).finally(() => { starting = false; });
}

function sync() {
  if (!state) return;
  const { room, anchor } = state;
  const now = clock.now(performance.now());
  const position = target(state);
  if (!scrub) seek.value = String(position);
  el("time").textContent = stamp(scrub ? seek.valueAsNumber : position) + " / " + stamp(duration);
  el("#estimate").textContent = delivery.estimate(position, duration);
  el("#usage").textContent = joined ? (sentBytes / 1e6).toFixed(2) + " MB served this connection · excludes network overhead" : "";
  if (!joined || !active || !playable() || !delivery.available || now === null) {
    if (!room.entry) video.pause();
    return;
  }
  const running = anchor !== null && now >= anchor;
  if (!running && !video.paused) video.pause();
  if (video.readyState < 1 || video.seeking) return;
  const drift = position - video.currentTime * 1000;
  if (aligning || Math.abs(drift) > 1500 || (!running && Math.abs(drift) > 80)) {
    aligning = false;
    video.playbackRate = 1;
    if (Math.abs(drift) > 20) {
      video.currentTime = position / 1000;
      return;
    }
  }
  const rate = running ? correction(drift, ahead()) : 1;
  if (video.playbackRate !== rate) video.playbackRate = rate;
  if (running && video.paused && !video.ended && video.readyState >= 3) startVideo();
}

function exitPlayback(reason = "") {
  joined = false;
  scrub = undefined;
  preview.hidden = true;
  send({ type: "leave" });
  delivery.stop();
  notice.textContent = reason;
  render();
}

quality.onchange = () => {
  preview.hidden = true;
  delivery.remember();
  delivery.reset();
  aligning = true;
  requestPolicy();
  render();
};

join.onclick = () => {
  if (!playable() || !state || !delivery.available || joined) return;
  delivery.remember();
  notice.textContent = "";
  joined = aligning = true;
  render();
  delivery.attach(target(state),false);
  if (joined) send({ type:"join" });
};

function suspend() {
  if (joined && !document.pictureInPictureElement)
    exitPlayback("Playback left in the background. Join again to catch up.");
}
window.addEventListener("pagehide",suspend);
document.addEventListener("visibilitychange", () => {
  if (document.hidden && matchMedia("(pointer: coarse)").matches) suspend();
});
leave.onclick = () => exitPlayback();
play.onclick = () => command(state?.room.playing ? "pause" : "play");
skip.onclick = () => command("skip");
add.onclick = () => command("add");
resume.onclick = () => command("continue", { barrier:state?.barrier });
mute.onclick = () => {
  video.muted = !video.muted;
  mute.textContent = video.muted ? "Unmute" : "Mute";
};
seek.oninput = () => {
  scrub ??= state?.room;
  if (!joined || !current()?.preview || !previews.checked || quality.value === "audio") return;
  const value = seek.valueAsNumber;
  void delivery.preview(Math.min(duration-1,value)).then(cue=>{
    if (!cue || !scrub || seek.valueAsNumber!==value || !previews.checked || !joined) return;
    preview.hidden = false;
    preview.style.backgroundImage = "url(" + cue.url + ")";
    preview.style.backgroundPosition = "-" + cue.x + "px -" + cue.y + "px";
  });
};
seek.onchange = () => {
  preview.hidden = true;
  command("seek", { position: seek.valueAsNumber }, scrub);
  scrub = undefined;
};
seek.onpointercancel = () => { scrub = undefined; preview.hidden = true; };

source.onchange = () => {
  url.disabled = url.hidden = source.value !== "youtube";
  url.required = !url.hidden;
};
sources.onsubmit = event => {
  event.preventDefault();
  if (source.value.startsWith("recent:")) command("restore",{id:Number(source.value.slice(7))});
  else command("enqueue",{source:source.value==="youtube" ? url.value.trim() : source.value});
};

function renderSources(s:Snapshot) {
  const saved = source.value;
  const options = s.library.map(item=>new Option(item.title,item.id));
  if (s.youtube) options.push(new Option("YouTube video","youtube"));
  for (const id of s.room.recent) options.push(new Option("Recently removed · " + title(s.room,id),"recent:"+id));
  sources.hidden = options.length===0;
  source.replaceChildren(...options);
  if (options.some(o=>o.value===saved)) source.value=saved;
  url.disabled = url.hidden = source.value !== "youtube";
  url.required = !url.hidden;
}

function stamp(ms: number) {
  return Math.floor(ms / 60000) + ":" + String(Math.floor(ms / 1000) % 60).padStart(2,"0");
}

function renderQueue(room: Room) {
  const key = JSON.stringify([room.queue, room.entry, room.entries, room.recent, state?.library, state?.youtube]);
  if (key === queueKey) return;
  queueKey = key;
  if (state) renderSources(state);
  el("#heading").textContent = "Queue (" + room.queue.length + ")";
  const items = room.queue.map((id, i, queue) => {
    const li = document.createElement("li");
    li.dataset.id = String(id);
    const name = document.createElement("span");
    const entry=room.entries[id];
    name.textContent = title(room,id);
    if (entry) li.className = "asset";
    const hint = document.createElement("small");
    if (id === room.entry) li.setAttribute("aria-current", "true");
    const progress = entry?.steps && entry.stage!=="Ready" ? " ("+entry.steps.join("/")+")" : "";
    const info = entry ? [entry.duration ? stamp(entry.duration) : "", entry.error || (entry.stage+progress),
      entry.playable ? (entry.stage === "Ready" ? "" : "Playable · ") + entry.qualities.map(h=>h+"p").join(", ") : ""].filter(Boolean).join(" · ") : "1:00";
    hint.textContent = (id === room.entry ? "Current · " : "") + info;
    name.append(hint);
    li.append(name);
    function control(label: string, disabled: boolean, click: () => void) {
      const b = document.createElement("button");
      b.textContent = label;
      b.setAttribute("aria-label", label + " " + (entry ? entry.title : "test clip " + id));
      b.disabled = disabled;
      b.dataset.unavailable = String(disabled);
      b.onclick = click;
      li.append(b);
    }
    if (entry?.error) control("Retry",false,()=>command("retry",{id}));
    control("Up", i === 0, () => command("move", { id, before: queue[i-1] }));
    control("Down", i === queue.length-1, () => command("move", { id, before: queue[i+2] ?? null }));
    control("Remove", false, () => command("remove", { id }));
    return li;
  });
  el("#queue").replaceChildren(...items);
}

function render() {
  const room = state?.room;
  const empty = !room?.entry;
  const unavailable = playable() && !state?.policies.some(p=>p.id===quality.value);
  const preparing = !empty && (!playable() || unavailable);
  el("#gate").hidden = joined && !empty && !preparing;
  video.hidden = !joined || empty || preparing;
  el("#preview-option").hidden = !joined || !current()?.preview || quality.value === "audio";
  el("#prompt").textContent = room && empty ? "Add a clip to get started" : "Ready to watch?";
  if (preparing) el("#prompt").textContent = unavailable ? "Waiting for your data limit" : current()?.error || current()?.stage || "Preparing…";
  if (joined && limit.parentElement !== el("#settings")) el("#settings").append(limit);
  if (!joined && limit.parentElement !== el("#gate")) join.before(limit);
  el("#audio").hidden = !joined || empty || preparing || quality.value !== "audio";
  quality.disabled = !state;
  join.disabled = empty || !delivery.available || active;
  join.hidden = !!room && (empty || preparing);
  limit.hidden = !!room && (empty || (preparing && !unavailable));
  el("#pending").textContent = pending.size
    ? (state ? "Confirming " : "Reconnecting to confirm ") + [...pending.values()].map(x=>x.label).join(", ") + "…"
    : "";
  play.disabled = empty || !active || !joined || pending.has("transport");
  seek.disabled = play.disabled || preparing || !delivery.available;
  skip.disabled = empty || pending.has("transport");
  resume.disabled = pending.has("transport");
  play.textContent = room?.playing ? "Pause" : room?.position === duration ? "Replay" : "Play";
  mute.hidden = leave.hidden = !joined;
  add.disabled = button("#enqueue").disabled = !state || pending.has("add");
  resume.hidden = !active || !state?.room.playing || state.anchor !== null || state.waiting.includes(viewer);
  el("#presence").textContent = state ? (joined ? "Viewer " + viewer + " · " : "") + state.active.length + " watching" : "Connecting…";
  const status = el("#status");
  if (room) renderQueue(room);
  for (const b of document.querySelectorAll<HTMLButtonElement>("#queue button")) {
    b.disabled = !room || b.dataset.unavailable === "true" || pending.has("entry:" + b.closest("li")!.dataset.id);
  }
  if (!state || !room) {
    status.textContent = "Connecting…";
    return;
  }
  const waiting = state.waiting.map(id => id === viewer ? "you" : "viewer " + id).join(", ");
  const mode = !room.playing ? "Paused" : state.anchor === null ? "Waiting for " + waiting : "Playing";
  status.textContent = !room.entry ? "Queue empty" : title(room,room.entry) + " · " + (preparing ? current()?.stage : mode);
}

for (const event of ["waiting","canplay","seeked","playing","pause","ended","loadedmetadata"]) {
  video.addEventListener(event, () => { sync(); report(); });
}
video.onerror = () => { if (joined) exitPlayback("Could not load the clip. Join again to retry."); };
setInterval(sync, 80);
setInterval(report, 750);
setInterval(ping, 2000);
render();
connect();
