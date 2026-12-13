import type Hls from "hls.js";

export type Policy = { id: string; bytes: number };
export class Delivery {
  private hls?: Hls;
  private source?: string;
  private cues?: Promise<{ start:number; end:number; url:string; x:number; y:number }[]>;
  private previewAbort?: AbortController;
  private policies: Policy[] = [];
  private version = 0;

  constructor(readonly video: HTMLVideoElement, readonly select: HTMLSelectElement,
              private error: (message: string) => void) {
    const auto = select.querySelector<HTMLOptionElement>('option[value="auto"]')!;
    const updateQuality = () => {
      const height = select.value === "auto" && video.videoHeight;
      auto.text = height ? `Auto (${height}p)` : "Auto";
    };
    for (const event of ["loadedmetadata", "resize", "emptied"])
      video.addEventListener(event, updateQuality);

    let saved = "";
    try { saved = localStorage.getItem("quality") || saved; } catch {}
    select.value = saved;
    if (!select.value) {
      const { connection } = navigator as Navigator & {connection?: {saveData?: boolean}};
      select.value = connection?.saveData ? "240" : "auto";
    }
  }

  init(policies: Policy[]) {
    this.policies = policies;
  }

  remember() {
    try { localStorage.setItem("quality", this.select.value); } catch {}
  }

  estimate(position: number, duration: number) {
    const bytes = this.policies.find(p => p.id === this.select.value)?.bytes;
    if (!this.select.value) return "";
    if (!bytes || !duration) return "Waiting for a data estimate…";
    const remaining = bytes * (1 - position / duration) / 1e6;
    return "Est. " + Math.ceil(bytes * 3.6 / duration) + " MB/hour · " +
      remaining.toFixed(2) + " MB remaining at this limit";
  }

  async preview(position: number) {
    if (!this.source || this.select.value === "audio") return;
    if (!this.cues) {
      const root = this.source.replace("master.m3u8","preview/");
      this.previewAbort = new AbortController();
      this.cues = fetch(root+"index.vtt",{signal:this.previewAbort.signal})
        .then(async response => {
          if (!response.ok) return [];
          const text = await response.text();
          const millis = (stamp:string) => Math.round(stamp.split(":").reduce((s,v)=>60*s+Number(v),0)*1000);
          // Consume only the worker's generated VTT subset. Never follow arbitrary cue URLs.
          const pattern = /^([\d:.]+) --> ([\d:.]+)\n(\d+\.jpg)#xywh=(\d+),(\d+),160,90$/gm;
          return Array.from(text.matchAll(pattern), m => ({
            start:millis(m[1]), end:millis(m[2]), url:root+m[3], x:Number(m[4]), y:Number(m[5])
          }));
        }).catch(()=>[]);
    }
    return (await this.cues).find(cue=>cue.start<=position && position<cue.end);
  }

  get available() { return !!this.source; }

  reset() {
    this.stop();
    this.source = undefined;
  }

  accept(id: string, url: string | null) {
    if (id !== this.select.value) return false;
    if (!url) {
      this.error("This data limit is unavailable. Choose another limit.");
      return false;
    }
    this.source = url;
    return true;
  }

  stop() {
    ++this.version;
    this.previewAbort?.abort();
    this.cues = undefined;
    this.hls?.destroy();
    this.hls = undefined;
    this.video.pause();
    this.video.removeAttribute("src");
    this.video.load();
  }

  get native() { return !this.hls; }

  async attach(position: number) {
    const url = this.source;
    if (!url) return;
    const video = this.video;
    const version = ++this.version;
    video.preload = "auto";
    // Chrome may also report "maybe" for HLS. Prefer its MSE path so
    // we can bound buffering; keep Safari's native gesture and AirPlay path.
    const native = video.canPlayType("application/vnd.apple.mpegurl");
    const useNative = native && ("WebKitPlaybackTargetAvailabilityEvent" in window || !window.MediaSource);
    const Hls = useNative ? null : await import("hls.js").then(m => m.default).catch(() => null);
    if (version !== this.version) return;
    if (Hls?.isSupported()) {
      const hls = this.hls = new Hls({
        // Start at the cheapest advertised video level, then let ABR adapt.
        startLevel: 0,
        startPosition: position / 1000, maxBufferLength: 8, maxMaxBufferLength: 12,
        backBufferLength: 4, enableWorker: false, lowLatencyMode: false,
      });
      hls.on(Hls.Events.ERROR, (_, data) => {
        if (data.fatal && version === this.version)
          this.error("Stream unavailable. Try a lower data limit or press Play to retry.");
      });
      hls.attachMedia(video);
      hls.loadSource(url);
    } else if (native) {
      video.src = url;
    } else {
      this.error("This browser cannot play HLS. Try a current browser.");
      return;
    }
  }
}
