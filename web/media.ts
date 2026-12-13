import type Hls from "hls.js";

export type Policy = { id: string; bytes: number };
export const labels: Record<string,string> = {
  audio: "Audio only", 144: "Extreme saver · 144p", 240: "Data saver · 240p",
  360: "Low · 360p", 480: "Standard · 480p", 720: "HD · 720p",
  1080: "Full HD · 1080p", auto: "Auto · no limit",
};

export class Delivery {
  private hls?: Hls;
  private source?: string;
  private policies: Policy[] = [];
  private version = 0;
  private switchingUntil = 0;

  constructor(readonly video: HTMLVideoElement, readonly select: HTMLSelectElement,
              private error: (message: string) => void) {}

  init(policies: Policy[]) {
    this.policies = policies;
    // A different tab may have saved a higher ceiling while we were offline.
    let saved = this.select.value;
    if (!saved) {
      try { saved = localStorage.getItem("quality") || "240"; } catch { saved = "240"; }
    }
    this.select.replaceChildren(...policies.map(p => new Option(labels[p.id],p.id)));
    this.select.value = policies.some(p => p.id === saved) ? saved : "240";
  }

  remember() {
    try { localStorage.setItem("quality", this.select.value); } catch {}
  }

  estimate(position: number, duration: number) {
    const bytes = this.policies.find(p => p.id === this.select.value)?.bytes;
    if (!bytes) return "Waiting for a data estimate…";
    const remaining = bytes * (1 - position / duration) / 1e6;
    return "Est. " + Math.ceil(bytes * 3.6 / duration) + " MB/hour · " +
      remaining.toFixed(2) + " MB remaining at this limit";
  }

  get available() { return !!this.source; }
  get switching() { return performance.now() < this.switchingUntil && this.video.readyState < 3; }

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
    this.hls?.destroy();
    this.hls = undefined;
    this.video.pause();
    this.video.removeAttribute("src");
    this.video.load();
  }

  async attach(position: number, switchCap: boolean) {
    const url = this.source;
    if (!url) return;
    const video = this.video;
    const version = ++this.version;
    this.switchingUntil = switchCap ? performance.now() + 2000 : 0;
    video.preload = "auto";
    // Chrome may also report "maybe" for HLS. Prefer its MSE path so
    // we can bound buffering; keep Safari's native gesture and AirPlay path.
    const native = video.canPlayType("application/vnd.apple.mpegurl");
    const useNative = native && ("WebKitPlaybackTargetAvailabilityEvent" in window || !window.MediaSource);
    const Hls = useNative ? null : await import("hls.js").then(m => m.default).catch(() => null);
    if (version !== this.version) return;
    if (Hls?.isSupported()) {
      const hls = this.hls = new Hls({
        startPosition: position / 1000, maxBufferLength: 8, maxMaxBufferLength: 12,
        backBufferLength: 4, enableWorker: false, lowLatencyMode: false,
      });
      hls.on(Hls.Events.ERROR, (_, data) => {
        if (data.fatal && version === this.version)
          this.error("Stream unavailable. Try a lower data limit or join again.");
      });
      hls.attachMedia(video);
      hls.loadSource(url);
    } else if (native) {
      video.src = url;
    } else {
      this.error("This browser cannot play HLS. Try a current browser.");
      return;
    }
    // Keep the initial play inside the user gesture for native Safari.
    video.play().catch(error => {
      if (error.name !== "AbortError" && version === this.version)
        this.error("Playback was blocked. Join again to retry.");
    });
  }
}
