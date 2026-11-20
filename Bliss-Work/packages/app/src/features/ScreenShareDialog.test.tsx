import { describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, renderHook, screen } from "@testing-library/react";
import { ScreenShareDialog, useShareDialog } from "./ScreenShareDialog";
import { ScreenSharePopup } from "./ScreenSharePopup";

function setup() {
  const onCancel = vi.fn();
  const onContinue = vi.fn();
  render(<ScreenShareDialog open onCancel={onCancel} onContinue={onContinue} />);
  return { onCancel, onContinue };
}

describe("ScreenShareDialog", () => {
  it("shows the agreed copy, with the audio box UNCHECKED by default", () => {
    setup();
    expect(screen.getByRole("dialog", { name: "Share Your Screen" })).toBeTruthy();
    expect(screen.getByText("Would you also like to share your computer audio with meeting participants?")).toBeTruthy();
    expect(screen.getByText("Participants will be able to hear audio playing on your computer, where supported.")).toBeTruthy();
    expect((screen.getByLabelText("Share system audio") as HTMLInputElement).checked).toBe(false);
  });

  it("describes the checkbox with its supporting text (accessible name + description)", () => {
    setup();
    const box = screen.getByLabelText("Share system audio");
    const described = box.getAttribute("aria-describedby");
    expect(document.getElementById(described!)?.textContent).toMatch(/where supported/);
  });

  it("Continue Sharing without ticking requests NO audio", () => {
    const { onContinue } = setup();
    fireEvent.click(screen.getByRole("button", { name: "Continue Sharing" }));
    expect(onContinue).toHaveBeenCalledWith({ audio: false });
  });

  it("Continue Sharing after ticking requests audio", () => {
    const { onContinue } = setup();
    fireEvent.click(screen.getByLabelText("Share system audio"));
    fireEvent.click(screen.getByRole("button", { name: "Continue Sharing" }));
    expect(onContinue).toHaveBeenCalledWith({ audio: true });
  });

  it("Cancel starts nothing", () => {
    const { onCancel, onContinue } = setup();
    fireEvent.click(screen.getByLabelText("Share system audio"));
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(onCancel).toHaveBeenCalled();
    expect(onContinue).not.toHaveBeenCalled();
  });

  it("forgets the tick: reopening after Cancel is unchecked again", () => {
    const onCancel = vi.fn();
    const { rerender } = render(<ScreenShareDialog open onCancel={onCancel} onContinue={vi.fn()} />);
    fireEvent.click(screen.getByLabelText("Share system audio"));
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    rerender(<ScreenShareDialog open={false} onCancel={onCancel} onContinue={vi.fn()} />);
    rerender(<ScreenShareDialog open onCancel={onCancel} onContinue={vi.fn()} />);
    expect((screen.getByLabelText("Share system audio") as HTMLInputElement).checked).toBe(false);
  });

  it("Escape cancels", () => {
    const { onCancel, onContinue } = setup();
    fireEvent.keyDown(document, { key: "Escape" });
    expect(onCancel).toHaveBeenCalled();
    expect(onContinue).not.toHaveBeenCalled();
  });
});

describe("useShareDialog", () => {
  it("opens the dialog when idle, and starts only after Continue", () => {
    const start = vi.fn();
    const stop = vi.fn();
    const { result } = renderHook(() => useShareDialog(false, start, stop));
    act(() => result.current.request());
    expect(result.current.dialogProps.open).toBe(true);
    expect(start).not.toHaveBeenCalled();
    act(() => result.current.dialogProps.onContinue({ audio: true }));
    expect(start).toHaveBeenCalledWith({ audio: true });
    expect(result.current.dialogProps.open).toBe(false);
  });

  it("stopping a running share never asks", () => {
    const start = vi.fn();
    const stop = vi.fn();
    const { result } = renderHook(() => useShareDialog(true, start, stop));
    act(() => result.current.request());
    expect(stop).toHaveBeenCalled();
    expect(result.current.dialogProps.open).toBe(false);
  });

  it("Cancel closes without starting", () => {
    const start = vi.fn();
    const { result } = renderHook(() => useShareDialog(false, start, vi.fn()));
    act(() => result.current.request());
    act(() => result.current.dialogProps.onCancel());
    expect(result.current.dialogProps.open).toBe(false);
    expect(start).not.toHaveBeenCalled();
  });
});

describe("ScreenSharePopup audio indicator", () => {
  it("claims system audio only when told a live audio track is being sent", () => {
    const { rerender } = render(<ScreenSharePopup onStop={vi.fn()} />);
    expect(screen.queryByText("Sharing system audio")).toBeNull();
    expect(screen.queryByRole("button", { name: /Stop sharing system audio/ })).toBeNull();
    rerender(<ScreenSharePopup onStop={vi.fn()} audio={{ echoRisk: false }} onStopAudio={vi.fn()} />);
    expect(screen.getByText("Sharing system audio")).toBeTruthy();
    // Microphone is named as a separate thing.
    expect(screen.getByText("Your microphone is separate")).toBeTruthy();
  });

  it("offers Stop audio separately from Stop, and warns about meeting sound when it may loop back", () => {
    const onStop = vi.fn();
    const onStopAudio = vi.fn();
    render(<ScreenSharePopup onStop={onStop} audio={{ echoRisk: true }} onStopAudio={onStopAudio} />);
    expect(screen.getByText(/including sound from this meeting/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /Stop sharing system audio and keep sharing your screen/ }));
    expect(onStopAudio).toHaveBeenCalledTimes(1);
    expect(onStop).not.toHaveBeenCalled();
  });
});
