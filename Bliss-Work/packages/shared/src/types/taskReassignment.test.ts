import { describe, expect, it } from "vitest";
import { StickyTaskDTO } from "./domain";

const id = (n: number) => `018f0000-0000-7000-8000-${String(n).padStart(12, "0")}`;

const sticky = {
  taskId: id(3), orgId: id(2), title: "t", description: "", senderId: id(5), senderUsername: "s",
  myStatus: "SENT", actions: ["ACKNOWLEDGE", "IGNORE"], statusVersion: 2, assignedAt: "2026-10-01T10:00:00Z", acknowledgedAt: null,
};

describe("reassignment marker on a task assigned to me", () => {
  it("carries the count and time task-svc sends for a reopened assignment", () => {
    const t = StickyTaskDTO.parse({ ...sticky, reassignCount: 2, reassignedAt: "2026-10-02T09:00:00Z" });
    expect(t.reassignCount).toBe(2);
    expect(t.reassignedAt).toBe("2026-10-02T09:00:00Z");
  });

  it("still parses an older server's DTO that has neither field", () => {
    const t = StickyTaskDTO.parse(sticky);
    expect(t.reassignCount).toBeUndefined();
    expect(t.reassignedAt).toBeUndefined();
  });

  it("refuses a negative count", () => {
    expect(StickyTaskDTO.safeParse({ ...sticky, reassignCount: -1 }).success).toBe(false);
  });
});
