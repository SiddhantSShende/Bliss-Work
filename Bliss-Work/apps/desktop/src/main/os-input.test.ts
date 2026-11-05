import { EventEmitter } from "node:events";
import { describe, expect, it } from "vitest";
import type { PowerSource } from "./activity-tracker";
import { createOsInputSampler, MAX_SIGNALS, SIGNAL_TTL_MS } from "./os-input";

function harness() {
  const world = { now: 1_000_000, idle: 4 };
  const power = new EventEmitter();
  const sampler = createOsInputSampler({
    power: power as unknown as PowerSource,
    readIdleSeconds: () => world.idle,
    now: () => world.now,
  });
  return { world, power, sampler };
}

describe("createOsInputSampler", () => {
  it("does not touch the power monitor until the first sample (Electron forbids it before ready)", () => {
    const { power, sampler } = harness();
    expect(power.listenerCount("lock-screen")).toBe(0);
    sampler.sample();
    expect(power.listenerCount("lock-screen")).toBe(1);
    sampler.sample();
    expect(power.listenerCount("lock-screen")).toBe(1);
  });

  it("reports the OS idle seconds and nothing else about the input", () => {
    const { sampler } = harness();
    const s = sampler.sample();
    expect(s).toEqual({ idleSeconds: 4, locked: false, signals: [] });
    expect(Object.keys(s).sort()).toEqual(["idleSeconds", "locked", "signals"]);
  });

  it("keeps lock/suspend transitions between polls, with their own times, and clears them once read", () => {
    const { world, power, sampler } = harness();
    sampler.sample();
    world.now += 1_000;
    power.emit("lock-screen");
    world.now += 5_000;
    power.emit("unlock-screen");
    const s = sampler.sample();
    expect(s.signals).toEqual([
      { signal: "lock-screen", at: 1_001_000 },
      { signal: "unlock-screen", at: 1_006_000 },
    ]);
    expect(s.locked).toBe(false);
    expect(sampler.sample().signals).toEqual([]);
  });

  it("tracks the locked state so a poll made while locked can say so", () => {
    const { power, sampler } = harness();
    sampler.sample();
    power.emit("lock-screen");
    expect(sampler.sample().locked).toBe(true);
    power.emit("unlock-screen");
    expect(sampler.sample().locked).toBe(false);
  });

  it("drops signals that are stale by the time anyone asks, so a lock from hours ago pauses no one", () => {
    const { world, power, sampler } = harness();
    sampler.sample();
    power.emit("suspend");
    world.now += SIGNAL_TTL_MS + 1;
    expect(sampler.sample().signals).toEqual([]);
  });

  it("is bounded when nobody is asking", () => {
    const { power, sampler } = harness();
    sampler.sample();
    for (let i = 0; i < MAX_SIGNALS * 3; i++) power.emit("resume");
    expect(sampler.sample().signals).toHaveLength(MAX_SIGNALS);
  });

  it("never reports a negative idle time", () => {
    const { world, sampler } = harness();
    world.idle = -3;
    expect(sampler.sample().idleSeconds).toBe(0);
  });

  it("releases its listeners on dispose", () => {
    const { power, sampler } = harness();
    sampler.sample();
    sampler.dispose();
    expect(power.listenerCount("lock-screen")).toBe(0);
    expect(power.listenerCount("resume")).toBe(0);
  });
});
