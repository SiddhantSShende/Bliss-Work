import { describe, expect, it } from "vitest";
import { ApiError } from "@taskboard/shared";
import i18n from "../i18n";
import { meetingLimitErrorMessage, meetingLimitMessage } from "./meetingLimits";

const t = i18n.t.bind(i18n);

describe("meeting limit messages", () => {
  it("names the free and paid caps", () => {
    expect(meetingLimitMessage(t, 60)).toBe("Your current plan supports meetings up to 60 minutes.");
    expect(meetingLimitMessage(t, 180)).toBe("Meetings can be scheduled for up to 180 minutes.");
  });

  it("turns the server's refusal into the plan message, using the server's number", () => {
    const err = new ApiError(400, "x", {
      domainCode: "meeting_duration_exceeds_plan",
      details: { maxMinutes: 60, requestedMinutes: 90 },
    });
    expect(meetingLimitErrorMessage(t, err)).toBe("Your current plan supports meetings up to 60 minutes.");
  });

  it("leaves every other error to the caller", () => {
    expect(meetingLimitErrorMessage(t, new ApiError(403, "no", {}))).toBeUndefined();
    expect(meetingLimitErrorMessage(t, new Error("boom"))).toBeUndefined();
    expect(
      meetingLimitErrorMessage(t, new ApiError(400, "x", { domainCode: "meeting_duration_exceeds_plan" })),
    ).toBeUndefined();
  });
});
