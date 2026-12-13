export function correction(driftMs: number, aheadMs: number): number {
  if (Math.abs(driftMs) < 100 || (driftMs > 0 && aheadMs < 500)) return 1;
  return Math.max(0.95, Math.min(1.05, 1 + 0.08 * driftMs / 1000));
}

export class Clock {
  private samples: { rtt: number; offset: number }[] = [];

  observe(sent: number, server: number, received: number) {
    this.samples.push({ rtt: received - sent, offset: server - (sent + received) / 2 });
    if (this.samples.length > 10) this.samples.shift();
  }

  now(local: number) {
    if (!this.samples.length) return null;
    return local + this.samples.reduce((a, b) => a.rtt < b.rtt ? a : b).offset;
  }
}
