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
let viewer: number, duration: number, bytes: number;
let state: Snapshot | undefined;
let joined = false;
let active = false;
let aligning = true;
let starting = false;
let scrub: Room | undefined;
let queueKey = "";
const pending = new Map<string, string>();
video.muted = true;
video.preservesPitch = true;
try { if (localStorage.getItem("quality") === "240") quality.value = "240"; } catch {}

function send(data: object) {
  if (ws.readyState === WebSocket.OPEN) ws.send(JSON.stringify(data));
}

function command(action: string, args = {}, room = state?.room) {
  if (!room || ws.readyState !== WebSocket.OPEN) return;
  notice.textContent = "";
  const op = crypto.randomUUID();
  const data = JSON.stringify({ type: "command", op, entry: room.entry, generation: room.generation, action, ...args });
  pending.set(op, data);
  ws.send(data);
}

function ping() { send({ type: "ping", sent: performance.now() }); }

function connect() {
  ws = new WebSocket("ws://" + location.host + "/room");
  ws.onopen = ping;
  ws.onmessage = event => {
    const msg = JSON.parse(event.data);
    switch (msg.type) {
      case "hello":
        ({ viewer, duration, bytes } = msg);
        seek.max = String(duration);
        if (joined) send({ type: "join" });
        for (const data of pending.values()) ws.send(data);
        break;
      case "pong":
        clock.observe(msg.sent, msg.now, performance.now());
        break;
      case "ack":
        pending.delete(msg.op);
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
    video.pause();
    render();
    setTimeout(connect, 800);
  };
}

function receive(next: Snapshot) {
  if (state && next.room.revision < state.room.revision) return;
  const reset = next.room.generation !== state?.room.generation || next.barrier !== state?.barrier;
  state = next;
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
    stalled: !!entry && !video.ended && (video.readyState < 3 || video.seeking || aligning) });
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
  const remaining = bytes * (1 - position / duration) / 1e6;
  el("#estimate").textContent = "About " + Math.ceil(bytes * 3.6 / duration) + " MB/hour · " +
    remaining.toFixed(2) + " MB left in this clip";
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
  video.pause();
  video.removeAttribute("src");
  video.load();
  notice.textContent = reason;
  render();
}

join.onclick = () => {
  if (!state?.room.entry) return;
  try { localStorage.setItem("quality", quality.value); } catch {}
  notice.textContent = "";
  joined = aligning = true;
  video.preload = "auto";
  video.src = "/fixture.mp4";
  startVideo();
  send({ type: "join" });
  render();
};
leave.onclick = () => exitPlayback();
play.onclick = () => command(state?.room.playing ? "pause" : "play");
skip.onclick = () => command("skip");
add.onclick = () => command("add");
resume.onclick = () => command("continue");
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
  join.disabled = empty;
  join.hidden = quality.hidden = el("label").hidden = el("#estimate").hidden = !!room && empty;
  play.disabled = skip.disabled = seek.disabled = empty || !active || !joined;
  play.textContent = room?.playing ? "Pause" : room?.position === duration ? "Replay" : "Play";
  mute.hidden = leave.hidden = !joined;
  add.disabled = !state;
  resume.hidden = !active || !state?.room.playing || state.anchor !== null || state.waiting.includes(viewer);
  el("#presence").textContent = state ? (joined ? "Viewer " + viewer + " · " : "") + state.active.length + " watching" : "Connecting…";
  const status = el("#status");
  if (!state || !room) {
    status.textContent = "Connecting…";
    return;
  }
  const waiting = state.waiting.map(id => id === viewer ? "you" : "viewer " + id).join(", ");
  const mode = !room.playing ? "Paused" : state.anchor === null ? "Waiting for " + waiting : "Playing";
  status.textContent = empty ? "Queue empty" : "Test clip " + room.entry + " · " + mode;
  renderQueue(room);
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
