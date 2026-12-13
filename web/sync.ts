export function shouldCatchUp(driftMs: number, aheadMs: number, sinceSeekMs: number) {
  if (sinceSeekMs < 3000) return false;
  // Give a 2–5% rate adjustment time to recover a typical audio restart.
  const threshold = sinceSeekMs < 12000 ? 600 : 250;
  return Math.abs(driftMs) > 1500 || (driftMs > threshold && aheadMs > driftMs + 250);
}

export function correction(driftMs: number, aheadMs: number, rate = 1): number {
  // Don't retune the audio clock every 80 ms. Hold one correction until
  // we're comfortably inside the start threshold, even with clock jitter.
  if (driftMs > 0 && aheadMs < 500) return 1;
  if (Math.abs(driftMs) >= 625) return 1 + Math.sign(driftMs) * 0.05;
  if (Math.abs(driftMs) >= 50 && (rate - 1) * driftMs > 0) return rate;
  if (Math.abs(driftMs) < 100) return 1;
  const adjustment = Math.max(0.02, 0.08 * Math.abs(driftMs) / 1000);
  return 1 + Math.sign(driftMs) * adjustment;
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
