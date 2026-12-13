type Point = [number, number];
type Line = [...Point, ...Point];
type Mark = {cursor: Point} | {keep: Line} | {fade: Line} | "clear";
type Stroke = {viewer: number; mark: {keep: Line}};
type Message = {type: "board"; entry: number | null; capacity?: number; lines: Stroke[]} |
  {type: "ink"; entry: number; viewer: number; mark: Mark};

const scale = 65535;
const color = (id: number) => `hsl(${(id * 137.508 + 21) % 360} 88% 70%)`;

export function drawing(video: HTMLVideoElement, send: (data: object) => void) {
  const canvas = document.querySelector<HTMLCanvasElement>("#ink")!;
  const ctx = canvas.getContext("2d")!;
  const draw = document.querySelector<HTMLButtonElement>("#draw")!;
  const keep = document.querySelector<HTMLButtonElement>("#keep")!;
  const clear = document.querySelector<HTMLButtonElement>("#clear")!;
  let entry: number | null = null, board: number | null = null;
  let viewer: number, capacity: number;
  let lines: Stroke[] = [];
  let fading: {viewer: number; line: Line; until: number}[] = [];
  const cursors = new Map<number, {point: Point; until: number}>();
  let last: Point | undefined, frame = 0, next = 0;

  function enable(on: boolean) {
    draw.ariaPressed = String(on);
    keep.hidden = clear.hidden = !on;
    canvas.classList.toggle("drawing", on);
    last = undefined;
  }
  draw.onclick = () => enable(draw.ariaPressed !== "true");
  keep.onclick = () => { keep.ariaPressed = String(keep.ariaPressed !== "true"); };
  clear.onclick = () => send({type:"ink", entry, mark:"clear"});

  function schedule() {
    if (!frame) frame = requestAnimationFrame(paint);
  }
  function resize() {
    // Match object-fit: contain, not the letterbox or viewport.
    const ratio = Math.min(video.clientWidth / video.videoWidth, video.clientHeight / video.videoHeight);
    canvas.hidden = !entry || entry !== board || !Number.isFinite(ratio) || !ratio;
    if (canvas.hidden) {
      fading = [];
      cursors.clear();
      return;
    }
    const w = video.videoWidth * ratio, h = video.videoHeight * ratio;
    canvas.style.width = w + "px";
    canvas.style.height = h + "px";
    canvas.width = Math.round(w * devicePixelRatio);
    canvas.height = Math.round(h * devicePixelRatio);
    ctx.scale(devicePixelRatio, devicePixelRatio);
    schedule();
  }
  new ResizeObserver(resize).observe(video);
  video.addEventListener("resize", resize);

  function paint(now: number) {
    frame = 0;
    if (canvas.hidden) return;
    const w = canvas.clientWidth, h = canvas.clientHeight;
    ctx.clearRect(0, 0, w + 1, h + 1);
    ctx.lineCap = "round";
    ctx.lineWidth = 3;
    function segment(id: number, [x,y,u,v]: Line) {
      ctx.strokeStyle = color(id);
      ctx.beginPath();
      ctx.moveTo(x*w/scale, y*h/scale);
      ctx.lineTo(u*w/scale, v*h/scale);
      ctx.stroke();
    }
    for (const s of lines) segment(s.viewer, s.mark.keep);
    fading = fading.filter(s => s.until > now);
    for (const s of fading) {
      ctx.globalAlpha = Math.min(1, (s.until - now) / 600);
      segment(s.viewer, s.line);
    }
    ctx.globalAlpha = 1;
    ctx.font = "600 12px system-ui";
    for (const [id, {point:[u,v], until}] of cursors) {
      if (now >= until) { cursors.delete(id); continue; }
      const x = u*w/scale, y = v*h/scale;
      ctx.fillStyle = color(id);
      ctx.beginPath();
      ctx.moveTo(x,y);
      ctx.lineTo(x+6,y+18);
      ctx.lineTo(x+10,y+10);
      ctx.lineTo(x+18,y+6);
      ctx.closePath();
      ctx.lineWidth = 2;
      ctx.strokeStyle = "#101519";
      ctx.stroke();
      ctx.fill();
      const label = "Viewer " + id, width = ctx.measureText(label).width + 16;
      const left = Math.min(w-width, x+12), top = y+36 > h ? y-25 : y+13;
      ctx.fillRect(left, top, width, 22);
      ctx.fillStyle = "#101519";
      ctx.fillText(label, left+8, top+15);
    }
    if (cursors.size || fading.length) schedule();
  }

  function receive(msg: Message) {
    if (msg.type === "board") {
      board = msg.entry;
      capacity = msg.capacity ?? capacity;
      lines = msg.lines;
      fading = [];
      cursors.clear();
      resize();
      return;
    }
    if (msg.entry !== board) return;
    if (canvas.hidden && msg.mark !== "clear" && !("keep" in msg.mark)) return;
    const {viewer:id, mark} = msg;
    const now = performance.now();
    if (mark === "clear") {
      lines = [];
      fading = [];
    } else {
      if ("keep" in mark) {
        lines.push({viewer:id, mark});
        if (lines.length > capacity) lines.shift();
      }
      if ("fade" in mark) fading.push({viewer:id, line:mark.fade, until:now+2400});
      if (id !== viewer && !canvas.hidden) {
        const point = "cursor" in mark ? mark.cursor : ("keep" in mark ? mark.keep : mark.fade).slice(2) as Point;
        cursors.set(id, {point, until:now+1800});
      }
    }
    schedule();
  }

  function pointer(e: PointerEvent) {
    if (!e.isPrimary || !entry || canvas.hidden || draw.ariaPressed !== "true") return;
    const now = performance.now();
    if (e.type === "pointermove" && now < next) return;
    next = now + 24;
    const rect = canvas.getBoundingClientRect();
    const unit = (n: number) => Math.round(Math.max(0, Math.min(1, n)) * scale);
    const point: Point = [unit((e.clientX-rect.left)/rect.width), unit((e.clientY-rect.top)/rect.height)];
    if (e.type === "pointerdown") {
      if (e.button !== 0) return;
      canvas.setPointerCapture(e.pointerId);
      last = point;
    }
    let mark: Mark = {cursor:point};
    if (last) {
      const line: Line = [...last, ...point];
      mark = keep.ariaPressed === "true" ? {keep:line} : {fade:line};
      // Local preview while the authoritative echo crosses the network.
      fading.push({viewer, line, until:now+600});
      schedule();
      last = e.type === "pointerup" ? undefined : point;
    }
    send({type:"ink", entry, mark});
  }
  canvas.onpointerdown = canvas.onpointermove = canvas.onpointerup = pointer;
  canvas.onlostpointercapture = canvas.onpointercancel = () => { last = undefined; };

  return {receive, update(id: number | null, self: number) {
    viewer = self;
    draw.hidden = !id;
    if (entry !== id) enable(false);
    entry = id;
    resize();
  }};
}
