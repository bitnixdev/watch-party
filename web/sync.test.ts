import { expect, test } from "bun:test";
import { Clock, correction, shouldCatchUp } from "./sync";

test("small errors settle at normal speed; larger errors converge without starving", () => {
  expect(correction(99, 2000)).toBe(1);
  expect(correction(500, 2000)).toBeCloseTo(1.04);
  expect(correction(-500, 2000)).toBeCloseTo(0.96);
  expect(correction(-1500, 2000)).toBe(0.95);
  expect(correction(1500, 2000)).toBe(1.05);
  expect(correction(500, 100)).toBe(1);
});

test("a 340 ms audio restart cannot trigger a catch-up seek loop", () => {
  expect(shouldCatchUp(340, 2000, Infinity)).toBe(true);
  for (let elapsed = 340; elapsed < 12000; elapsed += 80)
    expect(shouldCatchUp(340, 2000, elapsed)).toBe(false);
  expect(shouldCatchUp(1600, 0, 500)).toBe(false);
  expect(shouldCatchUp(1600, 0, 3000)).toBe(true);
  expect(shouldCatchUp(700, 800, 3000)).toBe(false);
  expect(shouldCatchUp(700, 2000, 3000)).toBe(true);
});

test("audible playback holds a steady rate through noisy drift samples", () => {
  let rate = 1;
  const changes = [];
  for (const drift of [127,119,109,98,103,88,72,51,48,60,52]) {
    const next = correction(drift, 2000, rate);
    if (next !== rate) changes.push(next);
    rate = next;
  }
  expect(changes).toEqual([1.02,1]);
  expect(correction(1400,2000,1.02)).toBe(1.05);
  expect(correction(-85,2000,0.98)).toBe(0.98);
  expect(correction(85,2000,0.98)).toBe(1);
  expect(correction(125,300,1.02)).toBe(1);
});

test("estimate monotonic time from the lowest RTT midpoint", () => {
  const clock = new Clock();
  expect(clock.now(100)).toBeNull();
  clock.observe(100, 2000, 110);
  clock.observe(120, 2150, 300);
  expect(clock.now(305)).toBe(2200);
});
