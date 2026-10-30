import { describe, expect, it, vi } from "vitest";
import { act, render, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ControlFrame } from "@taskboard/shared";
import { CallProvider, useCall } from "./useCall";

// Multi-device sync: an "incoming" ring, left over on a sibling session after
// the SAME callId was accepted/declined elsewhere, must drop (ringtone +
// notification cleanup both key off state.status via useCall.tsx's own
// effects) without being recorded as missed. Exercises the real CallProvider
// reducer against a fake rtc transport — no real WebSocket/WebRTC.

let controlHandlers: Array<(f: ControlFrame) => void> = [];

vi.mock("./runtime", () => ({
  useRuntime: () => ({
    rtc: {
      sendFrame: vi.fn(),
      onControl: (cb: (f: ControlFrame) => void) => {
        controlHandlers.push(cb);
        return () => {
          controlHandlers = controlHandlers.filter((h) => h !== cb);
        };
      },
    },
    api: {
      turnCredentials: vi.fn().mockResolvedValue({ iceServers: [] }),
      sendMessage: vi.fn().mockResolvedValue({ conversationId: "c1" }),
    },
    config: {},
  }),
}));
vi.mock("../store/session", () => ({
  useSession: (sel: (s: { user: { id: string } }) => unknown) => sel({ user: { id: "me" } }),
}));
vi.mock("./ringtone", () => ({
  createRingtone: () => ({ start: vi.fn(), stop: vi.fn() }),
  primeRingtoneAudio: () => () => {},
}));
vi.mock("./callNotify", () => ({
  notifyIncomingCall: () => ({ close: vi.fn() }),
  notifyMissedCall: vi.fn(),
  onIncomingCallAction: () => () => {},
  primeCallNotifications: () => () => {},
}));

function emit(f: ControlFrame) {
  act(() => controlHandlers.forEach((h) => h(f)));
}

function Probe({ onApi }: { onApi: (api: ReturnType<typeof useCall>) => void }) {
  const api = useCall();
  onApi(api);
  return null;
}

describe("useCall — call.resolved (sibling-session sync)", () => {
  it("drops an incoming ring as answered-elsewhere, not missed, on call.resolved reason=call.accept", async () => {
    controlHandlers = [];
    let api!: ReturnType<typeof useCall>;
    const qc = new QueryClient();
    render(
      <QueryClientProvider client={qc}>
        <CallProvider>
          <Probe onApi={(a) => (api = a)} />
        </CallProvider>
      </QueryClientProvider>,
    );

    emit({ type: "call.invite", fromUserId: "caller", callId: "call-1", media: "audio" } as ControlFrame);
    await waitFor(() => expect(api.status).toBe("incoming"));

    emit({ type: "call.resolved", fromUserId: "me", callId: "call-1", reason: "call.accept" } as ControlFrame);

    await waitFor(() => expect(api.status).not.toBe("incoming"));
    expect(api.status).toBe("ended");
  });

  it("drops an incoming ring silently on call.resolved reason=call.decline", async () => {
    controlHandlers = [];
    let api!: ReturnType<typeof useCall>;
    const qc = new QueryClient();
    render(
      <QueryClientProvider client={qc}>
        <CallProvider>
          <Probe onApi={(a) => (api = a)} />
        </CallProvider>
      </QueryClientProvider>,
    );

    emit({ type: "call.invite", fromUserId: "caller", callId: "call-2", media: "audio" } as ControlFrame);
    await waitFor(() => expect(api.status).toBe("incoming"));

    emit({ type: "call.resolved", fromUserId: "me", callId: "call-2", reason: "call.decline" } as ControlFrame);

    await waitFor(() => expect(api.status).toBe("idle"));
  });

  it("ignores call.resolved for a callId that is not the one currently ringing", async () => {
    controlHandlers = [];
    let api!: ReturnType<typeof useCall>;
    const qc = new QueryClient();
    render(
      <QueryClientProvider client={qc}>
        <CallProvider>
          <Probe onApi={(a) => (api = a)} />
        </CallProvider>
      </QueryClientProvider>,
    );

    emit({ type: "call.invite", fromUserId: "caller", callId: "call-3", media: "audio" } as ControlFrame);
    await waitFor(() => expect(api.status).toBe("incoming"));

    emit({ type: "call.resolved", fromUserId: "me", callId: "some-other-call", reason: "call.accept" } as ControlFrame);

    // Unrelated callId: must not tear down a ring that is still genuinely ours.
    await new Promise((r) => setTimeout(r, 10));
    expect(api.status).toBe("incoming");
  });
});
