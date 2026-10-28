import { describe, expect, it, vi } from "vitest";
import { createClickQueue } from "./notification-click-queue";

describe("createClickQueue", () => {
  it("delivers a click immediately when a listener is already subscribed", () => {
    const queue = createClickQueue<string>();
    const cb = vi.fn();
    queue.subscribe(cb);
    queue.push("click-1");
    expect(cb).toHaveBeenCalledWith("click-1");
  });

  it("parks a click pushed before anyone subscribes, then delivers it on subscribe", () => {
    const queue = createClickQueue<string>();
    queue.push("click-1");
    const cb = vi.fn();
    queue.subscribe(cb);
    expect(cb).toHaveBeenCalledWith("click-1");
  });

  it("keeps only the latest unhandled click", () => {
    const queue = createClickQueue<string>();
    queue.push("click-1");
    queue.push("click-2");
    const cb = vi.fn();
    queue.subscribe(cb);
    expect(cb).toHaveBeenCalledTimes(1);
    expect(cb).toHaveBeenCalledWith("click-2");
  });

  it("does not replay a pending click to a second subscriber once delivered", () => {
    const queue = createClickQueue<string>();
    queue.push("click-1");
    const first = vi.fn();
    queue.subscribe(first);

    const second = vi.fn();
    queue.subscribe(second);
    expect(second).not.toHaveBeenCalled();
  });

  it("unsubscribe stops delivery to that listener", () => {
    const queue = createClickQueue<string>();
    const cb = vi.fn();
    const unsubscribe = queue.subscribe(cb);
    unsubscribe();
    queue.push("click-1");
    expect(cb).not.toHaveBeenCalled();
  });

  it("unsubscribe is a no-op if another listener has since subscribed", () => {
    const queue = createClickQueue<string>();
    const first = vi.fn();
    const unsubscribeFirst = queue.subscribe(first);
    const second = vi.fn();
    queue.subscribe(second);

    unsubscribeFirst();
    queue.push("click-1");
    expect(second).toHaveBeenCalledWith("click-1");
  });
});
