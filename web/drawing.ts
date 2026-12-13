type Point = [number, number];
type Line = [...Point, ...Point];
type Mark = {cursor: Point} | {keep: Line} | {fade: Line} | "clear" | "clear_mine";
type Stroke = {viewer: number; color?:number; mark: {keep: Line}};
type Message = {type: "board"; entry: number | null; capacity?: number; lines: Stroke[]} |
  {type: "ink"; entry: number; viewer: number; color?:number; removed?:number[]; mark: Mark};

const scale = 65535;
const color = (rgb: number) => "#" + rgb.toString(16).padStart(6,"0");

export function drawing(video: HTMLVideoElement, send: (data: object) => void, onEnable: () => void) {
  const canvas = document.querySelector<HTMLCanvasElement>("#ink")!;
  const ctx = canvas.getContext("2d")!;
  const draw = document.querySelector<HTMLButtonElement>("#draw")!;
  const keep = document.querySelector<HTMLInputElement>("#keep")!;
  const clear = document.querySelector<HTMLButtonElement>("#clear")!;
  const mine = document.querySelector<HTMLButtonElement>("#clear-mine")!;
  const picker = document.querySelector<HTMLInputElement>("#ink-color")!;
  let names: Record<number,string> = {};
  let chosen = false;
  try {
    const saved = localStorage.getItem("inkColor");
    if (saved && /^#[a-f0-9]{6}$/i.test(saved)) { picker.value = saved; chosen = true; }
  } catch {}
  picker.oninput = () => {
    chosen = true;
    try { localStorage.setItem("inkColor",picker.value); } catch {}
  };
  mine.onclick = () => send({type:"ink", entry, mark:"clear_mine"});
  let entry: number | null = null, board: number | null = null;
  let viewer: number, capacity: number;
  let lines: Stroke[] = [];
  let fading: {viewer: number; color:number; line: Line; until: number}[] = [];
  const cursors = new Map<number, {point: Point; color:number; until: number}>();
  let last: Point | undefined, frame = 0, next = 0;

  const palette = document.querySelector<HTMLElement>("#palette")!;
  const grip = document.querySelector<HTMLElement>("#grip")!;
  const stage = palette.parentElement!;
  function move(x: number, y: number) {
    palette.style.left = Math.max(0, Math.min(x, stage.clientWidth - palette.offsetWidth)) + "px";
    palette.style.top = Math.max(0, Math.min(y, stage.clientHeight - palette.offsetHeight)) + "px";
  }
  let drag: Point;
  grip.onpointerdown = e => {
    if (!e.isPrimary || e.button !== 0) return;
    grip.setPointerCapture(e.pointerId);
    drag = [e.clientX - palette.offsetLeft, e.clientY - palette.offsetTop];
  };
  grip.onpointermove = e => {
    if (grip.hasPointerCapture(e.pointerId)) move(e.clientX - drag[0], e.clientY - drag[1]);
  };
  grip.onkeydown = e => {
    const arrows: Record<string,Point> = {ArrowUp:[0,-16],ArrowDown:[0,16],ArrowLeft:[-16,0],ArrowRight:[16,0]};
    const delta = arrows[e.key];
    if (!delta) return;
    e.preventDefault();
    move(palette.offsetLeft + delta[0], palette.offsetTop + delta[1]);
  };
  const bounds = new ResizeObserver(() => {
    if (!palette.hidden && palette.style.left) move(palette.offsetLeft, palette.offsetTop);
  });
  bounds.observe(stage);
  bounds.observe(palette);

  function enable(on: boolean) {
    if (on) onEnable();
    draw.ariaPressed = String(on);
    palette.hidden = !on;
    canvas.classList.toggle("drawing", on);
    last = undefined;
  }
  draw.onclick = () => enable(draw.ariaPressed !== "true");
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
    for (const s of lines) segment(s.color ?? 0xffbc71, s.mark.keep);
    fading = fading.filter(s => s.until > now);
    for (const s of fading) {
      ctx.globalAlpha = Math.min(1, (s.until - now) / 600);
      segment(s.color, s.line);
    }
    ctx.globalAlpha = 1;
    ctx.font = "600 12px system-ui";
    for (const [id, {point:[u,v], color:rgb, until}] of cursors) {
      if (now >= until) { cursors.delete(id); continue; }
      const x = u*w/scale, y = v*h/scale;
      ctx.fillStyle = color(rgb);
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
      const label = names[id] || "Viewer " + id, width = ctx.measureText(label).width + 16;
      const left = Math.min(w-width, x+12), top = y+36 > h ? y-25 : y+13;
      ctx.fillRect(left, top, width, 22);
      ctx.fillStyle = ((rgb>>16)*299 + ((rgb>>8)&255)*587 + (rgb&255)*114) > 145000 ? "#101519" : "#fff";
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
    if (canvas.hidden && typeof msg.mark !== "string" && !("keep" in msg.mark)) return;
    const {viewer:id, mark, color:rgb = 0xffbc71} = msg;
    const now = performance.now();
    if (mark === "clear_mine") {
      const removed = new Set(msg.removed ?? [id]);
      lines = lines.filter(s=>!removed.has(s.viewer));
      fading = fading.filter(s=>!removed.has(s.viewer));
      for (const key of removed) cursors.delete(key);
    } else if (mark === "clear") {
      cursors.clear();
      lines = [];
      fading = [];
    } else {
      if ("keep" in mark) {
        lines.push({viewer:id, mark, color:rgb});
        if (lines.length > capacity) lines.shift();
      }
      if ("fade" in mark) fading.push({viewer:id, color:rgb, line:mark.fade, until:now+2400});
      if (id !== viewer && !canvas.hidden) {
        const point = "cursor" in mark ? mark.cursor : ("keep" in mark ? mark.keep : mark.fade).slice(2) as Point;
        cursors.set(id, {point, color:rgb, until:now+1800});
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
    const rgb = parseInt(picker.value.slice(1),16);
    let mark: Mark = {cursor:point};
    if (last) {
      const line: Line = [...last, ...point];
      mark = keep.checked ? {keep:line} : {fade:line};
      // Local preview while the authoritative echo crosses the network.
      fading.push({viewer, color:rgb, line, until:now+600});
      schedule();
      last = e.type === "pointerup" ? undefined : point;
    }
    send({type:"ink", entry, mark, color:rgb});
  }
  canvas.onpointerdown = canvas.onpointermove = canvas.onpointerup = pointer;
  canvas.onlostpointercapture = canvas.onpointercancel = () => { last = undefined; };

  return {receive, disable: () => enable(false), update(id: number | null, self: number, labels: Record<number,string>) {
    names = labels;
    if (!chosen && self) picker.value = ["#ffb65c","#74f1c5","#ff80ae","#96baff","#ffed77"][self%5];
    viewer = self;
    draw.disabled = !id;
    if (entry !== id) enable(false);
    entry = id;
    resize();
  }};
}
