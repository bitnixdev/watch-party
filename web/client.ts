import { Delivery, type Policy } from "./media";
import "./uploads";
import { drawing } from "./drawing";
import { Clock, correction, shouldCatchUp } from "./sync";

type Room = {
  current: { title:string; stage:string; error?:string; playable:boolean; partial:boolean; audioOnly:boolean; preview:boolean } | null;
  entry: number | null; generation: number; revision: number;
  position: number; playing: boolean;
};
type Snapshot = {
  duration:number; policies:Policy[]; queue:string; downloads:boolean;
  room: Room; anchor: number | null;
  playbackBy: number | null;
  active: number[]; names: Record<number,string>;
};

const el = <T extends HTMLElement = HTMLElement>(selector: string) => document.querySelector<T>(selector)!;
const button = (selector: string) => el<HTMLButtonElement>(selector);
const video = el<HTMLVideoElement & {webkitEnterFullscreen?: () => void}>("video");
const seek = el<HTMLInputElement>("#seek");
const quality = button("#quality");
const notice = el("#notice");
const sources = el<HTMLFormElement>("#sources");
const picker = el<HTMLDialogElement>("#picker");
const filter = el<HTMLInputElement>("#filter");
const choices = el("#choices");
const pickerStatus = el("#picker-status");
const url = el<HTMLInputElement>("#url");
const preview = el("#preview");
const displayName = el<HTMLInputElement>("#display-name");
const identity = el<HTMLDialogElement>("#identity");
let name = "";
try { name = localStorage.getItem("displayName")?.slice(0,24).trim() ?? ""; } catch {}
const saveName = button("#identity button");
displayName.oninput = () => { saveName.disabled = !displayName.value.trim(); };
function askName() {
  displayName.value = name;
  saveName.textContent = name ? "Save" : "Continue";
  saveName.disabled = !name;
  identity.showModal();
  displayName.select();
}
button("#edit-name").onclick = () => {
  settings.hidePopover();
  askName();
};
identity.oncancel = e => { if (!name) e.preventDefault(); };
identity.onclose = () => { if (!name) askName(); };
el<HTMLFormElement>("#identity form").onsubmit = e => {
  e.preventDefault();
  const next = displayName.value.trim();
  if (!next) return displayName.focus();
  const first = !name;
  name = next;
  try { localStorage.setItem("displayName",name); } catch {}
  identity.close();
  if (first) connect();
  else if (joined) send({type:"rename",name});
};
function joinRoom() { send({type:"join",name}); }
function current(s = state) { return s?.room.current; }
function playable(s = state) { return !!s?.room.entry && (current(s)?.playable ?? true); }
const play = button(".play");
const startPlayback = button("#start-playback");
const add = button(".add");
const skip = button("#skip");
const mute = button("#mute");
let ws: WebSocket | undefined;
type ViewerStats = {rtt:number; lag:number|null; generation:number; anchor:number|null};
let stats: Record<number,ViewerStats> = {};
let rtt: number | undefined;
let clock = new Clock();
let viewer: number, duration: number;
let lastMessage = 0;
const delivery = new Delivery(video, quality, exitPlayback);
let state: Snapshot | undefined;
let joined = false;
let stopped = false;
let active = false;
let aligning = true;
let lastCatchUp = -Infinity;
let starting = false;
let scrub: Room | undefined;
const ink = drawing(video, send, () => showQueue(false));
const fullscreen = button("#fullscreen");
const pageFullscreen = document.fullscreenEnabled;
const fullscreenError = "Fullscreen unavailable. Try again during playback.";
function updateFullscreen() {
  const expanded = !!document.fullscreenElement;
  fullscreen.hidden = !pageFullscreen && !video.webkitEnterFullscreen;
  fullscreen.disabled = !pageFullscreen && (!!video.hidden || !playbackEnabled || !video.readyState || quality.value === "audio");
  fullscreen.ariaPressed = String(expanded);
  fullscreen.title = expanded ? "Exit fullscreen" : "Enter fullscreen";
}
document.addEventListener("fullscreenchange", updateFullscreen);
video.addEventListener("loadedmetadata", updateFullscreen);
video.addEventListener("emptied", updateFullscreen);
fullscreen.onclick = async () => {
  try {
    if (document.fullscreenElement) await document.exitFullscreen();
    else if (pageFullscreen) await document.documentElement.requestFullscreen({navigationUI:"hide"});
    // iPhone only exposes native video fullscreen. Its own close control exits.
    else video.webkitEnterFullscreen?.();
    if (notice.textContent === fullscreenError) notice.textContent = "";
  } catch {
    notice.textContent = fullscreenError;
  }
};

const queueToggle = button("#toggle-queue");
function showQueue(open: boolean) {
  if (open) ink.disable();
  document.body.classList.toggle("queue-open", open);
  queueToggle.setAttribute("aria-expanded", String(open));
  el("#playlist").hidden = !open;
}
showQueue(false);
const controls = button("#toggle-controls");
controls.onclick = () => {
  const open = controls.ariaExpanded !== "true";
  controls.ariaExpanded = String(open);
  if (!open) showQueue(false);
};
queueToggle.onclick = () => showQueue(!!el("#playlist").hidden);
document.addEventListener("keydown", e => {
  if (e.key === "Escape" && !el("#playlist").hidden && !picker.open && !identity.open && !document.querySelector(":popover-open")) {
    showQueue(false);
    queueToggle.focus();
  }
});
type Intent = { seekTo?: number; op: string; data: string; playback?: {entry: Room["entry"]; sent:boolean; desired:boolean}; link?: string; lastSent: number };
const pending = new Map<string, Intent>();
// A room snapshot is not a local gesture. Unlock playback once per page.
let playbackEnabled = false;
video.preservesPitch = true;
let policyRequest = 0;

function requestPolicy() {
  if (quality.value && playable() && state?.policies.some(p=>p.id===quality.value)) send({ type:"policy", id:quality.value, entry:state?.room.entry, request:++policyRequest });
}

function send(data: object) {
  if (ws?.readyState === WebSocket.OPEN) ws.send(JSON.stringify(data));
}

// One outstanding intent per control group. Keep the exact operation and
// entry/generation stable across slow acknowledgments and reconnects.
function transmit(intent: Intent) {
  if (ws?.readyState !== WebSocket.OPEN) return;
  intent.lastSent = performance.now();
  ws.send(intent.data);
}

function command(action: string, args: { source?:string; forward?:boolean; id?:number; before?:number|null; position?:number } = {}, room = state?.room) {
  const key = ["add","enqueue","restore"].includes(action) ? "add" : args.id ? "entry:" + args.id : "transport";
  if (!room || pending.has(key) || ws?.readyState !== WebSocket.OPEN) return;
  notice.textContent = "";
  const op = crypto.randomUUID();
  const data = JSON.stringify({ type:"command", op, entry:room.entry, generation:room.generation, action, ...args });
  const intent: Intent = { op, data, lastSent:0 };
  if (action === "play" || action === "pause") {
    showPlayback();
    const sent = action === "play";
    intent.playback = {entry:room.entry,sent,desired:sent};
  }
  if (action === "seek") intent.seekTo = args.position;
  pending.set(key, intent);
  transmit(intent);
  render();
  return intent;
}

setInterval(() => {
  if (ws?.readyState !== WebSocket.OPEN) return;
  const now = performance.now();
  if (now - lastMessage > 10000) { ws.close(); return; }
  if (!state) return;
  for (const intent of pending.values()) if (now - intent.lastSent > 3000) transmit(intent);
}, 500);

const settings = el("#settings");
function ping() {
  send({ type:"ping", sent:performance.now(), timing:settings.matches(":popover-open") });
}
settings.addEventListener("toggle", () => {
  stats = {};
  if (settings.matches(":popover-open")) {
    renderStats();
    ping();
  }
});

function connect() {
  ws = new WebSocket((location.protocol === "https:" ? "wss://" : "ws://") + location.host + "/room");
  ws.onopen = () => { lastMessage = performance.now(); ping(); };
  ws.onmessage = event => {
    lastMessage = performance.now();
    const msg = JSON.parse(event.data);
    switch (msg.type) {
      case "board": case "ink": ink.receive(msg); break;
      case "hello":
        viewer = msg.viewer;
        for (const intent of pending.values()) transmit(intent);
        break;
      case "policy":
        if (msg.request !== policyRequest) break;
        if (!msg.url && state?.room.entry) break;
        if (delivery.accept(msg.id,msg.url)) startWatching();
        render();
        break;
      case "seek_status":
        if (waiting && waiting.request === msg.request) waiting.job = msg.job;
        break;
      case "pong": {
        const received = performance.now();
        clock.observe(msg.sent, msg.now, received);
        rtt = Math.round(received - msg.sent);
        if (msg.stats) stats = msg.stats;
        renderStats();
        break;
      }
      case "ack": {
        let link: string | undefined;
        for (const [key,intent] of pending) {
          if (intent.op === msg.op) {
            link = intent.link;
            pending.delete(key);
            if (!msg.ok && intent.seekTo !== undefined) clearWaiting();
            // The server sends the authoritative snapshot before its ack.
            // Coalesce any intervening toggles into at most one follow-up.
            const toggle = intent.playback;
            if (msg.ok && joined && toggle && toggle.entry === state?.room.entry &&
                toggle.sent !== toggle.desired && toggle.desired !== state.room.playing)
              command(toggle.desired ? "play" : "pause");
            break;
          }
        }
        render();
        if (msg.ok && link && url.value.trim() === link) {
          url.value = "";
          resetFetch();
        }
        if (!msg.ok) notice.textContent = link
          ? "Could not add this link. Use the full HTTPS address of a single public video or post."
          : "Could not apply this change. Check the source or playlist and try again.";
        break;
      }
      case "state":
        receive(msg);
    }
  };
  ws.onclose = async () => {
    showPlayback();
    state = undefined;
    joined = active = false;
    aligning = true;
    clock = new Clock();
    stats = {};
    rtt = undefined;
    delivery.reset();
    render();
    if (location.protocol === "https:") {
      try {
        if ((await fetch("/session",{signal:AbortSignal.timeout(4000)})).status === 401) {
          location.replace("/");
          return;
        }
      } catch { /* transient outage: reconnect with pending operation IDs */ }
    }
    setTimeout(connect, 800);
  };
}

const playbackToast = el("#playback-toast");
let toastTimer: number | undefined;
function showPlayback(actor?: string, playing = false) {
  clearTimeout(toastTimer);
  playbackToast.replaceChildren();
  if (!actor) return;
  const name = document.createElement("span");
  name.textContent = actor;
  const message = document.createElement("strong");
  message.append(name, playing ? " pressed play" : " paused");
  playbackToast.append(message);
  toastTimer = window.setTimeout(() => showPlayback(), 3000);
}

function receive(next: Snapshot) {
  if (state && next.room.revision < state.room.revision) return;
  const changed = !state || state.room.entry !== next.room.entry || playable(state) !== playable(next) ||
    current(state)?.partial !== current(next)?.partial;
  const previous = state?.policies.find(p=>p.id===quality.value)?.bytes;
  const refresh = !state || changed || state.duration !== next.duration || JSON.stringify(state.policies)!==JSON.stringify(next.policies);
  const reset = next.room.generation !== state?.room.generation ||
    (next.anchor === null && state?.anchor !== null);
  if (!state || state.room.entry !== next.room.entry) showPlayback();
  else if (state.room.playing !== next.room.playing) {
    const by = next.playbackBy;
    if (!joined || !active || by == null || by === viewer) showPlayback();
    else showPlayback(next.names[by] || "Someone", next.room.playing);
  }
  const endChanged = state && finished(state) !== finished(next);
  // Playlist Restart must also escape an unresolved seek on the same clip.
  const stalledRestart = state && next.room.generation !== state.room.generation &&
    next.room.playing && next.room.position === 0 && (video.seeking || waiting);
  renderQueue(next);
  state = next;
  duration = next.duration;
  seek.max = String(duration);
  if (refresh) delivery.init(next.policies, duration, !!current(next)?.audioOnly);
  const eligible = next.policies.find(p=>p.id===quality.value);
  // Keep the existing stream during preparation unless the selected ceiling
  // just gained a rendition or the current playlist is no longer eligible.
  if (changed || (refresh && previous !== eligible?.bytes)) {
    ++policyRequest;
    scrub = undefined;
    preview.hidden = true;
    delivery.reset();
    requestPolicy();
  } else if (joined && (endChanged || stalledRestart)) {
    if (finished(next) || stalledRestart) delivery.stop();
    if (!finished(next)) startWatching();
  }
  if (reset) {
    aligning = true;
    if (changed || pending.get("transport")?.seekTo === undefined) clearWaiting();
  }
  const wasActive = active;
  active = next.active.includes(viewer);
  if (wasActive && !active && joined) {
    exitPlayback("Press Play to catch up with the room.");
  }
  render();
  sync();
}

function finished(s: Snapshot) {
  return !s.room.playing && s.duration > 0 && s.room.position === s.duration && !current(s)?.partial;
}

function target(s: Snapshot) {
  const now = clock.now(performance.now());
  const elapsed = now === null || s.anchor === null ? 0 : Math.max(0, now - s.anchor);
  return Math.min(duration, s.room.position + elapsed);
}

function sample(): ViewerStats | undefined {
  if (!state || rtt === undefined || !active || !joined) return;
  const lag = (playbackEnabled || !state.room.playing) && delivery.available && video.readyState >= 2 && !video.seeking && !aligning
    ? Math.round(target(state) - video.currentTime * 1000) : null;
  return {rtt,lag,generation:state.room.generation,anchor:state.anchor};
}

function renderStats() {
  if (!settings.matches(":popover-open")) return;
  const table = el<HTMLTableElement>("#viewer-stats");
  table.hidden = !state?.active.length;
  const body = table.tBodies[0];
  body.replaceChildren();
  if (!state) return;
  for (const id of state.active) {
    const row = body.insertRow();
    const self = id === viewer;
    const name = state.names[id];
    row.insertCell().textContent = self ? (name ? name + " (you)" : "You") : name || "Viewer " + id;
    const reading = self ? sample() : stats[id];
    row.insertCell().textContent = reading ? reading.rtt + " ms" : "—";
    const lag = reading?.generation === state.room.generation && reading.anchor === state.anchor
      ? reading.lag : null;
    row.insertCell().textContent = lag === null ? "—" : Math.abs(lag) + " ms" + (lag < 0 ? " ahead" : "");
  }
}

function ahead() {
  const ranges = video.buffered;
  for (let i = 0; i < ranges.length; i++) {
    if (ranges.start(i) <= video.currentTime + 0.02 && ranges.end(i) >= video.currentTime)
      return Math.round((ranges.end(i) - video.currentTime) * 1000);
  }
  return 0;
}

function startVideo() {
  if (starting) return;
  starting = true;
  video.play().catch(error => {
    if (!joined || error.name === "AbortError") return;
    if (error.name !== "NotAllowedError") return exitPlayback("Playback was blocked. Press Play to retry.");
    playbackEnabled = false;
    notice.textContent = "Playback was blocked. Press Play to retry.";
    render();
  }).finally(() => { starting = false; });
}

const loading = el("#loading");
const meter = el<HTMLProgressElement>("#loading progress");
let request = 0;
let waiting: {
  position:number; since:number; request:number; poll:number;
  mediaTime:number; advancedAt:number;
  job?: [string,number|null] | null;
} | undefined;

function clearWaiting() {
  waiting = undefined;
  loading.hidden = true;
}

// Measure the local decoder, never gate the shared clock on this feedback.
function feedback(position:number, seeking:boolean, running:boolean) {
  // A paused native player may defer initial loading until a gesture.
  // Only report a paused wait once a seek has actually started.
  const jumping = seeking || video.seeking;
  const loadingMedia = running && !video.ended && (aligning || video.readyState < 3);
  if (!jumping && !loadingMedia && (!waiting || video.readyState >= 2 || video.ended)) {
    clearWaiting();
    return;
  }
  const now = performance.now();
  const mediaTime = video.currentTime;
  if (!waiting) {
    waiting = {position:Math.round(position), since:now, request:++request, poll:0,
      mediaTime, advancedAt:-Infinity};
  }
  // Native HLS can keep reporting a seek or low readiness during playback.
  // One clock jump may just be the seek itself; require two nearby advances.
  if (!running || seeking || video.paused || mediaTime < waiting.mediaTime) {
    waiting.advancedAt = -Infinity;
  } else if (mediaTime > waiting.mediaTime) {
    if (now - waiting.advancedAt < 500) return clearWaiting();
    waiting.advancedAt = now;
  }
  waiting.mediaTime = mediaTime;
  const elapsed = now - waiting.since;
  if (elapsed < 2000) return; // Keep short waits and pause corrections invisible.
  if (loading.hidden) {
    const label = jumping || (aligning && waiting.position > 0) ? "Seeking to " : "Loading at ";
    el("#loading strong").textContent = label + stamp(waiting.position);
  }
  loading.hidden = false;
  if (!seeking && now >= waiting.poll) {
    send({type:"seek_status",request:waiting.request,position:waiting.position});
    waiting.poll = now + 350;
  }
  const [track, percent] = waiting.job ?? [];
  let phase = seeking ? "Sending seek…" : "Buffering…";
  if (track) {
    const media = track === "audio" ? "audio" : track + "p";
    phase = percent === null ? "Waiting for encoder…" : percent === 100 ? "Finishing " + media + "…"
      : "Encoding " + media + (percent ? " · " + percent + "%" : "…");
  }
  if (percent) meter.value = percent;
  else meter.removeAttribute("value");
  el("#loading span").textContent = phase;
  el("#loading small").textContent = (elapsed / 1000).toFixed(1) + "s";
}

function sync() {
  if (!state) return;
  const { room, anchor } = state;
  const now = clock.now(performance.now());
  const position = target(state);
  const seekTo = pending.get("transport")?.seekTo;
  if (!scrub) seek.value = String(seekTo ?? position);
  el("time").textContent = stamp(scrub ? seek.valueAsNumber : seekTo ?? position) + " / " + stamp(duration);
  if (!joined || !active || !playable() || !delivery.available || now === null) {
    if (!room.entry) video.pause();
    return;
  }
  // Duration is beyond the last decodable frame.
  if (finished(state)) return;
  // Apply a local toggle in the click gesture, including on Safari. Don't
  // undo it with the previous snapshot while the command is in flight.
  const intent = pending.get("transport")?.playback;
  const optimistic = intent?.entry === room.entry && intent.desired !== room.playing;
  const running = optimistic ? intent.desired : anchor !== null && now >= anchor;
  if (!playbackEnabled && (room.playing || running)) {
    clearWaiting();
    return;
  }
  feedback(seekTo ?? position, seekTo !== undefined, running);
  if (optimistic) {
    if (running && video.paused && !video.ended) startVideo();
    if (!running && !video.paused) video.pause();
    return;
  }
  if (!running && !video.paused) video.pause();
  // Native HLS may ignore preload until play() is called.
  if (running && video.paused && video.readyState === 0 && video.src) startVideo();
  if (video.readyState < 1 || video.seeking) return;
  const drift = position - video.currentTime * 1000;
  // Only chase the moving clock once the decoder has data. Seeking again
  // during a stall can continually cancel the very segment being fetched.
  // Native HLS can take longer to resume audio than our seek threshold.
  // Give it time to settle instead of chasing every seek.
  if (aligning || !running) lastCatchUp = -Infinity;
  const sinceCatchUp = performance.now() - lastCatchUp;
  const nativeAudio = !video.muted && delivery.native;
  const catchUp = !aligning && running && video.readyState >= 3 &&
    (shouldCatchUp(drift, ahead(), sinceCatchUp) || (nativeAudio && drift < -250 && sinceCatchUp >= 12000));
  if (aligning || catchUp || (!running && Math.abs(drift) > 80)) {
    aligning = false;
    if (video.playbackRate !== 1) video.playbackRate = 1;
    if (Math.abs(drift) > (running ? 20 : 1)) {
      if (catchUp) lastCatchUp = performance.now();
      // Audible native HLS needs time to restart audio on a buffered seek.
      const lead = catchUp && nativeAudio && drift > 0 && ahead() > drift + 500
        ? 350 : 0;
      video.currentTime = Math.min(duration, position + lead) / 1000;
      return;
    }
  }
  // On native HLS each rate change can itself stall audible playback.
  const rate = running && !nativeAudio ? correction(drift, ahead(), video.playbackRate) : 1;
  if (video.playbackRate !== rate) video.playbackRate = rate;
  if (running && video.paused && !video.ended && video.readyState >= 3) startVideo();
}

function exitPlayback(reason = "") {
  showPlayback();
  stopped = true;
  joined = false;
  scrub = undefined;
  preview.hidden = true;
  send({ type: "leave" });
  delivery.stop();
  notice.textContent = reason;
  render();
}

quality.onchange = () => {
  if (!quality.value) return;
  clearWaiting();
  if (!joined) showQueue(false);
  stopped = false;
  notice.textContent = "";
  preview.hidden = true;
  delivery.remember();
  delivery.reset();
  aligning = true;
  requestPolicy();
  render();
};

function startWatching() {
  if (stopped || !state || !playable() || !delivery.available) return;
  // Defer new background viewers, but don't strand an already active
  // desktop viewer when the room changes clips in another tab.
  if (!joined && document.hidden && !document.pictureInPictureElement) return;
  const switching = joined;
  joined = aligning = true;
  render();
  if (!switching) {
    notice.textContent = "";
    joinRoom();
  }
  if (!finished(state)) void delivery.attach(target(state));
}

function suspend() {
  if (!joined || document.pictureInPictureElement) return;
  exitPlayback();
  stopped = false;
}
function restore() {
  if (!joined && !document.hidden) startWatching();
}
window.addEventListener("pagehide",suspend);
window.addEventListener("pageshow",restore);
document.addEventListener("visibilitychange", () => {
  if (document.hidden && matchMedia("(pointer: coarse)").matches) suspend();
  else restore();
});
startPlayback.onclick = play.onclick = () => {
  const catchUp = !playbackEnabled && state?.room.playing;
  playbackEnabled = true;
  if (joined && catchUp) {
    // Join the moving clock without sending a shared pause or play.
    notice.textContent = "";
    aligning = true;
    render();
    sync();
    if (state?.anchor != null && video.src && video.paused) startVideo();
    return;
  }
  if (joined) {
    const toggle = pending.get("transport")?.playback;
    if (toggle) {
      toggle.desired = !toggle.desired;
      render();
    } else command(state?.room.playing ? "pause" : "play");
    sync();
    return;
  }
  stopped = false;
  notice.textContent = "";
  startWatching();
};
document.addEventListener("keydown", e => {
  if (e.defaultPrevented || e.isComposing || e.altKey || e.ctrlKey || e.metaKey || e.shiftKey ||
      picker.open || identity.open || !joined || (e.target as HTMLElement).closest("input,textarea,select,[contenteditable]")) return;
  if (e.key === " ") {
    if ((e.target as HTMLElement).closest("button:focus-visible")) return;
    e.preventDefault();
    if (!e.repeat) play.click();
  } else if ((e.key === "," || e.key === ".") && !seek.disabled && !seek.inert) {
    e.preventDefault();
    command("step", {forward:e.key === "."});
  }
});
skip.onclick = () => command("skip");
add.onclick = () => command("add");
const volume = el<HTMLInputElement>("#volume");
let lastVolume = 1;
mute.onclick = () => {
  if (!video.volume) {
    video.volume = lastVolume;
    video.muted = false;
  } else video.muted = !video.muted;
  updateMute();
};
volume.oninput = () => {
  video.volume = volume.valueAsNumber;
  video.muted = !video.volume;
  updateMute();
};
function updateMute() {
  const audible = !video.muted && video.volume > 0;
  if (video.volume) lastVolume = video.volume;
  mute.ariaPressed = String(audible);
  mute.title = audible ? "Sound on" : "Sound off";
  volume.valueAsNumber = audible ? video.volume : 0;
}
video.onvolumechange = updateMute;
updateMute();
seek.oninput = () => {
  scrub ??= state?.room;
  if (!joined || !current()?.preview || quality.value === "audio") return;
  const value = seek.valueAsNumber;
  void delivery.preview(Math.min(duration-1,value)).then(cue=>{
    if (!cue || !scrub || seek.valueAsNumber!==value || quality.value === "audio" || !joined) return;
    preview.hidden = false;
    preview.style.backgroundImage = "url(" + cue.url + ")";
    preview.style.backgroundPosition = "-" + cue.x + "px -" + cue.y + "px";
  });
};
seek.onchange = () => {
  preview.hidden = true;
  if (command("seek", { position: seek.valueAsNumber }, scrub)) clearWaiting();
  scrub = undefined;
};
seek.onpointercancel = () => { scrub = undefined; preview.hidden = true; };

const fetchButton = button("#fetch");
const enqueue = button("#enqueue");
const metadata = el("#metadata");
let lookup: AbortController | undefined;
let fetched: string | undefined;

function resetFetch() {
  lookup?.abort();
  lookup = undefined;
  fetched = undefined;
  metadata.replaceChildren();
  enqueue.hidden = true;
  fetchButton.hidden = false;
  fetchButton.disabled = false;
  fetchButton.textContent = "Fetch";
}
url.oninput = resetFetch;
sources.onsubmit = async event => {
  event.preventDefault();
  const link = url.value.trim();
  if (lookup || fetched === link) return;
  resetFetch();
  const request = new AbortController();
  lookup = request;
  fetchButton.disabled = true;
  fetchButton.textContent = "Fetching…";
  try {
    const response = await fetch("/metadata", {
      method:"POST", body:link, signal:request.signal, redirect:"error",
    });
    if (request.signal.aborted) return;
    if (!response.ok) {
      metadata.textContent = response.status === 400
        ? "Use the HTTPS link to a single public video or post."
        : response.status === 429 ? "Other links are being checked. Try again shortly."
        : "Could not fetch details. Check that the post opens without signing in and try again.";
      return;
    }
    const html = await response.text();
    if (request.signal.aborted || link !== url.value.trim()) return;
    metadata.innerHTML = html;
    fetched = link;
    fetchButton.hidden = true;
    enqueue.hidden = false;
  } catch {
    if (!request.signal.aborted) metadata.textContent = "Could not reach the room. Try again.";
  } finally {
    if (lookup === request) {
      lookup = undefined;
      fetchButton.disabled = false;
      fetchButton.textContent = "Fetch";
    }
  }
};
enqueue.onclick = () => {
  if (!fetched || fetched !== url.value.trim()) return resetFetch();
  const intent = command("enqueue", {source:fetched});
  if (intent) intent.link = fetched;
};

function filterChoices() {
  const query = filter.value.trim().toLowerCase();
  let matches = 0;
  for (const item of choices.querySelectorAll("li")) {
    item.hidden = !item.querySelector("span")!.textContent.toLowerCase().includes(query);
    if (!item.hidden) matches++;
  }
  pickerStatus.textContent = matches ? "" : "No matching videos.";
}
filter.oninput = filterChoices;

let pickerRequest: AbortController | undefined;
picker.onclose = () => {
  if (!picker.open) pickerRequest?.abort();
};

async function browse(kind: "library" | "recent") {
  pickerRequest?.abort();
  const request = pickerRequest = new AbortController();
  el("#picker-title").textContent = button("#" + kind).textContent;
  pickerStatus.textContent = "Loading…";
  choices.replaceChildren();
  filter.value = "";
  filter.disabled = true;
  picker.showModal();
  try {
    const response = await fetch("/browse/" + kind, {signal:request.signal, redirect:"error"});
    if (!response.ok) throw new Error();
    const html = await response.text();
    if (request.signal.aborted || !picker.open) return;
    choices.innerHTML = html;
    if (!choices.childElementCount) {
      pickerStatus.textContent = kind === "library" ? "No videos in the library." : "No videos removed yet.";
      return;
    }
    pickerStatus.textContent = "";
    filter.disabled = false;
    if (matchMedia("(pointer: fine)").matches) filter.focus();
  } catch {
    if (!request.signal.aborted) pickerStatus.textContent = "Could not load videos. Close and try again.";
    return;
  }
  choices.onclick = event => {
    const item = (event.target as HTMLElement).closest("button");
    if (!item || !state || pending.has("add")) return;
    if (kind === "library") command("enqueue", {source:item.value});
    else command("restore", {id:Number(item.value)});
    picker.close();
  };
}
button("#library").onclick = () => browse("library");
button("#recent").onclick = () => browse("recent");
button("#picker-close").onclick = () => picker.close();

el("#queue").onclick = event => {
  const control = (event.target as HTMLElement).closest("button");
  if (!control) return;
  const id = Number(control.closest("li")!.dataset.id);
  const { action, before } = control.dataset;
  if (action === "play_entry") {
    if (command(active ? "play_entry" : "select_entry",{id})) {
      if (active) playbackEnabled = true;
      showQueue(false);
    }
    return;
  }
  command(action!, action === "move" ? { id, before: Number(before) || null } : { id });
};

function renderQueue(next: Snapshot) {
  sources.hidden = !next.downloads;
  if (state?.queue !== next.queue) {
    const list = el("#queue");
    list.innerHTML = next.queue;
    el("#heading").textContent = "Playlist (" + list.childElementCount + ")";
  }
}

function stamp(ms: number) {
  return Math.floor(ms / 60000) + ":" + String(Math.floor(ms / 1000) % 60).padStart(2,"0");
}

function render() {
  const room = state?.room;
  const empty = !room?.entry;
  const unavailable = !!quality.value && playable() && !state?.policies.some(p=>p.id===quality.value);
  const preparing = !empty && (!playable() || unavailable);
  const ended = joined && !!state && finished(state);
  video.hidden = !joined || empty || preparing || ended;
  updateFullscreen();
  el("#prompt").hidden = !video.hidden;
  if (video.hidden || !active || !delivery.available) clearWaiting();
  el("#prompt").textContent = !room ? "Connecting…" : empty ? "Open the playlist to add a video" :
    ended ? "Video ended. Press Play to replay." : current()?.title ?? "Test clip " + room.entry;
  if (preparing) el("#prompt").textContent = unavailable ? "No stream available at this data limit" : current()?.error || current()?.stage || "Preparing…";
  el("#audio").hidden = video.hidden || quality.value !== "audio";
  quality.disabled = !state || !!current()?.audioOnly;
  const transport = pending.get("transport");
  const toggle = transport?.playback;
  const playing = playbackEnabled && joined && (toggle && toggle.entry === room?.entry ? toggle.desired : !!room?.playing);
  // A blocked Play must settle before retrying, or the retry toggles it to Pause.
  play.disabled = empty || (joined ? !active : !stopped || !delivery.available) || (!!transport && (!toggle || !playbackEnabled));
  startPlayback.hidden = video.hidden || playbackEnabled || play.disabled;
  seek.disabled = !joined || play.disabled || preparing || !delivery.available;
  // Block seeks during a toggle without flashing the native disabled track.
  seek.inert = !!toggle;
  skip.disabled = empty || !!transport;
  skip.classList.toggle("busy", !empty && !!transport);
  play.ariaPressed = String(playing);
  play.title = playing ? "Pause (Space)" : "Play (Space)";
  volume.disabled = mute.disabled = !joined;
  add.disabled = button("#enqueue").disabled = button("#library").disabled = button("#recent").disabled = !state || pending.has("add");
  if (!state && picker.open) picker.close();
  const presence = el("#presence");
  presence.textContent = state ? state.active.length + " watching" : "Connecting…";
  presence.title = state?.active.map(id=>state!.names[id] || "Viewer "+id).join(", ") ?? "";
  const viewers = el("#viewer-count");
  viewers.hidden = !state;
  if (state) {
    viewers.ariaLabel = presence.textContent;
    viewers.title = "Viewer stats and display name";
    viewers.querySelector("span")!.textContent = String(state.active.length);
  }
  renderStats();
  const status = el("#status");
  document.body.classList.toggle("watching", joined);

  ink.update(video.hidden || quality.value === "audio" || !active ? null : room?.entry ?? null, viewer, state?.names ?? {});
  for (const b of document.querySelectorAll<HTMLButtonElement>("#queue button")) {
    if (b.dataset.action === "play_entry") {
      const label = !active ? "Select" : b.closest("li")!.ariaCurrent ? "Restart" : "Play";
      if (b.title !== label) {
        b.title = label;
        b.setAttribute("aria-label",label+" "+b.closest("li")!.querySelector("span")!.firstChild!.textContent);
      }
    }
    b.disabled = !room || b.dataset.unavailable === "true" || pending.has("entry:" + b.closest("li")!.dataset.id);
  }
  if (!state || !room) {
    status.textContent = "Connecting…";
    return;
  }
  status.textContent = !room.entry ? "Playlist empty" : (room.current?.title ?? "Test clip " + room.entry) + (preparing || current()?.partial ? " · " + current()?.stage : "");
}

for (const event of ["waiting","canplay","seeked","playing","pause","ended","loadedmetadata"]) {
  video.addEventListener(event, sync);
}
video.onerror = () => { if (joined) exitPlayback("Could not load the clip. Press Play to retry."); };
// Compare against the whole player, not the stage that grows when the bar hides.
const player = el("main");
function measureVideo() {
  document.body.classList.toggle("fills-height", video.videoWidth > 0 &&
    video.videoHeight * player.clientWidth >= video.videoWidth * player.clientHeight);
}
new ResizeObserver(measureVideo).observe(player);
for (const event of ["loadedmetadata","resize","emptied"]) video.addEventListener(event, measureVideo);

// Capture activity even when a canvas, native control or dialog consumes it.
// Only moving video can dim. A paused or stalled player must remain usable.
let idle: ReturnType<typeof setTimeout>;
function reveal() {
  document.body.classList.remove("idle");
  clearTimeout(idle);
  idle = setTimeout(() => {
    if (joined && !video.hidden && !video.paused && video.readyState >= 3 && !scrub)
      document.body.classList.add("idle");
  }, 3200);
}
for (const event of ["pointermove","pointerdown","pointerup","touchstart","keydown","focusin","wheel","visibilitychange"])
  document.addEventListener(event, reveal, {capture:true,passive:true});
window.addEventListener("focus",reveal);
window.addEventListener("pageshow",reveal);
for (const event of ["playing","pause","ended","waiting","error","emptied"])
  video.addEventListener(event,reveal);
setInterval(sync, 80);
setInterval(() => { if (joined && active) send({type:"report", stats:sample()}); }, 2000);
setInterval(ping, 2000);
render();
if (name) connect();
else askName();
