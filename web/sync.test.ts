import { expect, test } from "bun:test";
import { Clock, correction } from "./sync";

test("small errors settle at normal speed; larger errors converge without starving", () => {
  expect(correction(99, 2000)).toBe(1);
  expect(correction(500, 2000)).toBeCloseTo(1.04);
  expect(correction(-500, 2000)).toBeCloseTo(0.96);
  expect(correction(-1500, 2000)).toBe(0.95);
  expect(correction(1500, 2000)).toBe(1.05);
  expect(correction(500, 100)).toBe(1);
});

test("estimate monotonic time from the lowest RTT midpoint", () => {
  const clock = new Clock();
  expect(clock.now(100)).toBeNull();
  clock.observe(100, 2000, 110);
  clock.observe(120, 2150, 300);
  expect(clock.now(305)).toBe(2200);
});
