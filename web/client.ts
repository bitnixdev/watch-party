import { Delivery } from "./media";
import { Clock, correction } from "./sync";

type Room = {
  queue: number[]; entry: number | null; generation: number; revision: number;
  position: number; playing: boolean;
};
type Snapshot = {
  room: Room; anchor: number | null; barrier: number;
  active: number[]; waiting: number[];
};

const el = <T extends HTMLElement = HTMLElement>(selector: string) => document.querySelector<T>(selector)!;
const button = (selector: string) => el<HTMLButtonElement>(selector);
const video = el<HTMLVideoElement>("video");
const seek = el<HTMLInputElement>("#seek");
const quality = el<HTMLSelectElement>("#quality");
const notice = el("#notice");
const join = button(".join");
const play = button(".play");
const add = button(".add");
const skip = button("#skip");
const resume = button("#continue");
const mute = button("#mute");
const leave = button("#leave");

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
  send({ type:"policy", id:quality.value, request:++policyRequest });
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

function command(action: string, args: { id?:number; before?:number|null; position?:number; barrier?:number } = {}, room = state?.room) {
  const key = args.id ? "entry:" + args.id : action === "add" ? "add" : "transport";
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
  ws = new WebSocket("ws://" + location.host + "/room");
  ws.onopen = () => { lastMessage = performance.now(); ping(); };
  ws.onmessage = event => {
    lastMessage = performance.now();
    const msg = JSON.parse(event.data);
    switch (msg.type) {
      case "hello":
        ({ viewer, duration } = msg);
        sentBytes = 0;
        delivery.init(msg.policies);
        requestPolicy();
        seek.max = String(duration);
        if (joined) send({ type: "join" });
        for (const intent of pending.values()) transmit(intent);
        break;
      case "policy":
        if (msg.request !== policyRequest) break;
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
        if (!msg.ok) notice.textContent = "The room changed. Check the queue and try again.";
        break;
      case "state":
        receive(msg);
    }
  };
  ws.onclose = () => {
    state = undefined;
    active = false;
    aligning = true;
    clock = new Clock();
    delivery.reset();
    render();
    setTimeout(connect, 800);
  };
}

function receive(next: Snapshot) {
  if (state && next.room.revision < state.room.revision) return;
  const first = !state;
  const reset = next.room.generation !== state?.room.generation || next.barrier !== state?.barrier;
  state = next;
  if (first && joined && delivery.available) delivery.attach(target(next),true);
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
  const ready = video.readyState >= 3 && !video.seeking && !aligning;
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
  if (!joined || !active || !room.entry || now === null) {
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
  send({ type: "leave" });
  delivery.stop();
  notice.textContent = reason;
  render();
}

quality.onchange = () => {
  delivery.remember();
  delivery.reset();
  aligning = true;
  requestPolicy();
  render();
};

join.onclick = () => {
  if (!state?.room.entry || !delivery.available || joined) return;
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
seek.oninput = () => { scrub ??= state?.room; };
seek.onchange = () => {
  command("seek", { position: seek.valueAsNumber }, scrub);
  scrub = undefined;
};
seek.onpointercancel = () => { scrub = undefined; };

function stamp(ms: number) {
  return Math.floor(ms / 60000) + ":" + String(Math.floor(ms / 1000) % 60).padStart(2,"0");
}

function renderQueue(room: Room) {
  const key = JSON.stringify([room.queue, room.entry]);
  if (key === queueKey) return;
  queueKey = key;
  el("#heading").textContent = "Queue (" + room.queue.length + ")";
  const items = room.queue.map((id, i, queue) => {
    const li = document.createElement("li");
    li.dataset.id = String(id);
    const name = document.createElement("span");
    name.textContent = "Test clip " + id;
    const hint = document.createElement("small");
    if (id === room.entry) li.setAttribute("aria-current", "true");
    hint.textContent = (id === room.entry ? "Current · " : "") + "1:00";
    name.append(hint);
    li.append(name);
    function control(label: string, disabled: boolean, click: () => void) {
      const b = document.createElement("button");
      b.textContent = label;
      b.setAttribute("aria-label", label + " test clip " + id);
      b.disabled = disabled;
      b.dataset.unavailable = String(disabled);
      b.onclick = click;
      li.append(b);
    }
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
  el("#gate").hidden = joined && !empty;
  video.hidden = !joined || empty;
  el("#prompt").textContent = room && empty ? "Add a clip to get started" : "Ready to watch?";
  if (joined && limit.parentElement !== el("#settings")) el("#settings").append(limit);
  if (!joined && limit.parentElement !== el("#gate")) join.before(limit);
  el("#audio").hidden = !joined || empty || quality.value !== "audio";
  quality.disabled = !state;
  join.disabled = empty || !delivery.available || active;
  join.hidden = limit.hidden = !!room && empty;
  el("#pending").textContent = pending.size
    ? (state ? "Confirming " : "Reconnecting to confirm ") + [...pending.values()].map(x=>x.label).join(", ") + "…"
    : "";
  play.disabled = skip.disabled = seek.disabled = empty || !active || !joined || pending.has("transport");
  resume.disabled = pending.has("transport");
  play.textContent = room?.playing ? "Pause" : room?.position === duration ? "Replay" : "Play";
  mute.hidden = leave.hidden = !joined;
  add.disabled = !state || pending.has("add");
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
  status.textContent = empty ? "Queue empty" : "Test clip " + room.entry + " · " + mode;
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
