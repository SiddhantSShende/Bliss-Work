import type { ClientFrame, ControlFrame } from '@taskboard/shared';
import {
  CallController,
  type CallDeps,
  type CameraPreview,
  type CallMedia,
  type PeerMessage,
  type SessionLike,
  type SessionOpts,
} from '../callController';

const ME = '11111111-1111-4111-8111-111111111111';
const PEER = '22222222-2222-4222-8222-222222222222';
const CALL = '33333333-3333-4333-8333-333333333333';

class FakeSession implements SessionLike {
  localStream = { toURL: () => 'local', getVideoTracks: () => [] };
  remoteStream = { toURL: () => 'remote', getVideoTracks: () => [] };
  closed: string | undefined;
  mic = true;
  cam = false;
  switched = 0;
  sent: PeerMessage[] = [];
  offers: string[] = [];
  answers: string[] = [];
  ice: string[] = [];
  prepared = false;
  started = false;
  constructor(public o: SessionOpts) {}
  async prepareCallee() { this.prepared = true; }
  async startCaller() { this.started = true; }
  async onOffer(s: string) { this.offers.push(s); }
  async onAnswer(s: string) { this.answers.push(s); }
  async onIce(c: string) { this.ice.push(c); }
  toggleMic(on?: boolean) { this.mic = on ?? !this.mic; return this.mic; }
  async setCam(on?: boolean) { this.cam = on ?? !this.cam; return this.cam; }
  switchCamera() { this.switched++; }
  send(m: PeerMessage) { this.sent.push(m); }
  close(r?: string) { this.closed = r ?? 'ended'; }
}

function setup(over: Partial<CallDeps> = {}) {
  const frames: ClientFrame[] = [];
  let control: ((f: ControlFrame) => void) | undefined;
  const sessions: FakeSession[] = [];
  const events: string[] = [];
  const api = {
    turnCredentials: jest.fn(async () => ({ iceServers: [{ urls: ['turn:t'] }] })),
    startDirectCall: jest.fn(async () => ({ id: 'row-1' })),
    endCall: jest.fn(async () => undefined),
    leaveCall: jest.fn(async () => undefined),
    sendMessage: jest.fn(async () => undefined),
    checkCallReady: jest.fn(async () => undefined),
    addCallParticipant: jest.fn(async (_c: string, _u: string) => ({})),
  };
  let n = 0;
  const deps: CallDeps = {
    rtc: {
      sendFrame: (f) => frames.push(f),
      onControl: (cb) => {
        control = cb;
        return () => { control = undefined; };
      },
    },
    api,
    selfId: () => ME,
    createSession: (o) => {
      const s = new FakeSession(o);
      sessions.push(s);
      return s;
    },
    newId: () => (n++ === 0 ? CALL : `call-${n}`),
    ensurePermissions: jest.fn(async () => true),
    onIncoming: (c) => events.push(`incoming:${c.callId}:${c.media}`),
    onIncomingDone: (id, why) => events.push(`done:${id}:${why}`),
    onMissed: (name) => events.push(`missed:${name}`),
    handoverMs: 0,
    ringMs: 50,
    connectMs: 50,
    reconnectMs: 50,
    lingerMs: 20,
    ...over,
  };
  const c = new CallController(deps);
  c.start();
  const recv = (f: ControlFrame) => control?.(f);
  const flush = () => new Promise((r) => setImmediate(r));
  const sent = (type: string) => frames.filter((f) => f.type === type);
  return { c, api, frames, sessions, events, recv, flush, sent, deps };
}

const invite = (media: CallMedia = 'audio'): ControlFrame => ({ type: 'call.invite', fromUserId: PEER, callId: CALL, media, fromName: 'Priya' });
const phase = (c: CallController) => c.getSnapshot().phase;

describe('the caller\'s own camera while a video call rings', () => {
  const makePreview = () => {
    const release = jest.fn();
    const preview: CameraPreview = { stream: { toURL: () => 'early', getVideoTracks: () => [] } as never, release };
    return { preview, release };
  };

  it('opens the camera as the call rings, so the caller sees themselves before it is answered', async () => {
    const { preview } = makePreview();
    const openPreview = jest.fn(async () => preview);
    const { c, flush } = setup({ openPreview });
    await c.invite(PEER, 'Priya', 'video');
    await flush();
    expect(openPreview).toHaveBeenCalledTimes(1);
    expect(phase(c)).toBe('outgoing');
    expect(c.getSnapshot().localStream).toBe(preview.stream);
    expect(c.getSnapshot().camOn).toBe(true);
  });

  it('hands that same camera to the session when the call is answered — it is not opened or released again', async () => {
    const { preview, release } = makePreview();
    const { c, recv, flush, sessions } = setup({ openPreview: async () => preview });
    await c.invite(PEER, 'Priya', 'video');
    await flush();
    recv({ type: 'call.accept', fromUserId: PEER, callId: CALL });
    await flush();
    expect(sessions).toHaveLength(1);
    expect(sessions[0]!.o.preview).toBe(preview);
    expect(release).not.toHaveBeenCalled();
    // …and a later hang-up does not release it a second time: the session owns it now.
    c.hangup();
    expect(release).not.toHaveBeenCalled();
  });

  it('waits for a camera that is still opening when the answer arrives, instead of opening it twice', async () => {
    const { preview } = makePreview();
    let resolve!: (p: CameraPreview) => void;
    const openPreview = jest.fn(() => new Promise<CameraPreview>((r) => { resolve = r; }));
    const { c, recv, flush, sessions } = setup({ openPreview });
    await c.invite(PEER, 'Priya', 'video');
    recv({ type: 'call.accept', fromUserId: PEER, callId: CALL });
    await flush();
    expect(sessions).toHaveLength(0); // still waiting for the camera
    resolve(preview);
    await flush();
    await flush();
    expect(sessions).toHaveLength(1);
    expect(sessions[0]!.o.preview).toBe(preview);
  });

  it('releases the camera when the call is cancelled, declined or rings out', async () => {
    for (const end of ['cancel', 'decline', 'timeout'] as const) {
      const { preview, release } = makePreview();
      const { c, recv, flush } = setup({ openPreview: async () => preview });
      await c.invite(PEER, 'Priya', 'video');
      await flush();
      if (end === 'cancel') c.hangup();
      else if (end === 'decline') recv({ type: 'call.decline', fromUserId: PEER, callId: CALL });
      else await new Promise((r) => setTimeout(r, 60));
      expect(release).toHaveBeenCalledTimes(1);
      expect(c.getSnapshot().localStream).toBeUndefined();
    }
  });

  it('releases a camera that finishes opening after the call is already over', async () => {
    const { preview, release } = makePreview();
    let resolve!: (p: CameraPreview) => void;
    const { c, flush } = setup({ openPreview: () => new Promise<CameraPreview>((r) => { resolve = r; }) });
    await c.invite(PEER, 'Priya', 'video');
    c.hangup();
    resolve(preview);
    await flush();
    expect(release).toHaveBeenCalledTimes(1);
    expect(c.getSnapshot().localStream).toBeUndefined();
  });

  it('does not open a camera for a voice call, and a failing camera does not break the ring', async () => {
    const openPreview = jest.fn(async () => makePreview().preview);
    const voice = setup({ openPreview });
    await voice.c.invite(PEER, 'Priya', 'audio');
    await voice.flush();
    expect(openPreview).not.toHaveBeenCalled();

    const failing = setup({ openPreview: async () => { throw new Error('camera busy'); } });
    await failing.c.invite(PEER, 'Priya', 'video');
    await failing.flush();
    expect(phase(failing.c)).toBe('outgoing');
    expect(failing.c.getSnapshot().localStream).toBeUndefined();
  });
});

describe('whether the peer\'s video frames are really arriving', () => {
  it('starts as flowing, follows the session, and ignores a session that is gone', async () => {
    const { c, recv, flush, sessions } = setup();
    await c.invite(PEER, 'Priya', 'video');
    recv({ type: 'call.accept', fromUserId: PEER, callId: CALL });
    await flush();
    sessions[0]!.o.onConnected();
    expect(c.getSnapshot().peerVideoFlowing).toBe(true);
    sessions[0]!.o.onRemoteVideoFlow?.(false);
    expect(c.getSnapshot().peerVideoFlowing).toBe(false);
    sessions[0]!.o.onRemoteVideoFlow?.(true);
    expect(c.getSnapshot().peerVideoFlowing).toBe(true);
    const stale = sessions[0]!.o.onRemoteVideoFlow!;
    c.hangup();
    stale(false);
    expect(c.getSnapshot().peerVideoFlowing).toBe(true); // a closed call does not leak into the next one
  });

  it('turning the camera off and on again keeps the same session and peer connection', async () => {
    const { c, recv, flush, sessions } = setup();
    await c.invite(PEER, 'Priya', 'video');
    recv({ type: 'call.accept', fromUserId: PEER, callId: CALL });
    await flush();
    sessions[0]!.o.onConnected();
    await c.toggleCam();
    await c.toggleCam();
    expect(c.getSnapshot().camOn).toBe(true);
    expect(sessions).toHaveLength(1);
    expect(sessions[0]!.closed).toBeUndefined();
    expect(phase(c)).toBe('connected');
  });
});

describe('outgoing call', () => {
  it('rings, connects after accept, and hangs up with call.end', async () => {
    const { c, sent, recv, flush, sessions, api } = setup();
    await c.invite(PEER, 'Priya', 'video');
    expect(phase(c)).toBe('outgoing');
    expect(sent('call.invite')).toEqual([{ type: 'call.invite', toUserId: PEER, callId: CALL, media: 'video' }]);
    await flush();
    expect(api.startDirectCall).toHaveBeenCalledWith(PEER, 'video');

    recv({ type: 'call.accept', fromUserId: PEER, callId: CALL });
    await flush();
    expect(phase(c)).toBe('connecting');
    expect(sessions).toHaveLength(1);
    expect(sessions[0]!.started).toBe(true);

    sessions[0]!.o.onConnected();
    expect(phase(c)).toBe('connected');
    expect(c.getSnapshot().connectedAt).toBeGreaterThan(0);

    c.hangup();
    expect(sent('call.end')).toHaveLength(1);
    expect(phase(c)).toBe('idle');
    expect(sessions[0]!.closed).toBeDefined();
    expect(api.endCall).toHaveBeenCalledWith('row-1');
  });

  it('cancel while ringing sends call.cancel and records a missed call', async () => {
    const { c, sent, api, flush } = setup();
    await c.invite(PEER, 'Priya', 'audio');
    await flush();
    c.hangup();
    expect(sent('call.cancel')).toHaveLength(1);
    expect(sent('call.end')).toHaveLength(0);
    expect(api.sendMessage).toHaveBeenCalledWith(PEER, 'Missed voice call', undefined, 'call_missed');
    expect(phase(c)).toBe('idle');
  });

  it('rings out to "No answer"', async () => {
    const { c, sent } = setup();
    await c.invite(PEER, 'Priya', 'audio');
    await new Promise((r) => setTimeout(r, 60)); // ring is 50ms, linger 20ms
    expect(sent('call.cancel')).toHaveLength(1);
    expect(phase(c)).toBe('ended');
    expect(c.getSnapshot().reason).toBe('No answer');
  });

  it('peer decline -> rejected, then returns to idle by itself', async () => {
    const { c, recv } = setup();
    await c.invite(PEER, 'Priya', 'audio');
    recv({ type: 'call.decline', fromUserId: PEER, callId: CALL });
    expect(phase(c)).toBe('rejected');
    await new Promise((r) => setTimeout(r, 40));
    expect(phase(c)).toBe('idle');
  });

  it('does not ring anyone when permissions are refused', async () => {
    const { c, sent } = setup({ ensurePermissions: jest.fn(async () => false) });
    await c.invite(PEER, 'Priya', 'video');
    expect(sent('call.invite')).toHaveLength(0);
    expect(phase(c)).toBe('failed');
  });

  it('peer unreachable ends the call', async () => {
    const { c, recv } = setup();
    await c.invite(PEER, 'Priya', 'audio');
    recv({ type: 'rtc.peer.unreachable', offerId: CALL, reason: 'offline' });
    expect(phase(c)).toBe('ended');
    expect(c.getSnapshot().reason).toBe('User unavailable');
  });
});

describe('incoming call', () => {
  it('shows the ring with the caller name and notifies once', async () => {
    const { c, recv, events } = setup();
    recv(invite('video'));
    expect(phase(c)).toBe('incoming');
    expect(c.getSnapshot()).toMatchObject({ peerName: 'Priya', media: 'video', camOn: true });
    recv(invite('video')); // duplicate ring frame
    expect(events.filter((e) => e.startsWith('incoming'))).toHaveLength(1);
  });

  it('accept: prepares media, sends call.accept, connects from offer', async () => {
    const { c, recv, flush, sent, sessions, events } = setup();
    recv(invite('audio'));
    await c.accept();
    expect(sessions[0]!.prepared).toBe(true);
    expect(sent('call.accept')).toEqual([{ type: 'call.accept', toUserId: PEER, callId: CALL }]);
    expect(events).toContain(`done:${CALL}:answered`);
    recv({ type: 'rtc.offer', fromUserId: PEER, offerId: CALL, sdp: 'SDP' });
    recv({ type: 'rtc.ice', fromUserId: PEER, offerId: CALL, candidate: 'C1' });
    await flush();
    expect(sessions[0]!.offers).toEqual(['SDP']);
    expect(sessions[0]!.ice).toEqual(['C1']);
    sessions[0]!.o.onConnected();
    expect(phase(c)).toBe('connected');
  });

  it('decline sends call.decline and dismisses the notification', () => {
    const { c, recv, sent, events } = setup();
    recv(invite());
    c.decline();
    expect(sent('call.decline')).toEqual([{ type: 'call.decline', toUserId: PEER, callId: CALL }]);
    expect(phase(c)).toBe('idle');
    expect(events).toContain(`done:${CALL}:declined`);
    expect(events.filter((e) => e.startsWith('done'))).toHaveLength(1);
  });

  it('caller cancels before answer: missed call, ring dismissed', () => {
    const { c, recv, events } = setup();
    recv(invite());
    recv({ type: 'call.cancel', fromUserId: PEER, callId: CALL });
    expect(phase(c)).toBe('idle');
    expect(events).toEqual([`incoming:${CALL}:audio`, 'missed:Priya', `done:${CALL}:cancelled`]);
  });

  it('unanswered ring times out as a missed call', async () => {
    const { c, recv, events } = setup();
    recv(invite());
    await new Promise((r) => setTimeout(r, 80));
    expect(phase(c)).toBe('idle');
    expect(events).toContain('missed:Priya');
    expect(events).toContain(`done:${CALL}:timeout`);
  });

  it('auto-declines a second caller while busy', async () => {
    const { c, recv, sent } = setup();
    recv(invite());
    recv({ type: 'call.invite', fromUserId: 'other', callId: 'c2', media: 'audio' } as ControlFrame);
    expect(sent('call.decline')).toEqual([{ type: 'call.decline', toUserId: 'other', callId: 'c2' }]);
    expect(phase(c)).toBe('incoming');
    expect(c.getSnapshot().callId).toBe(CALL);
  });

  it('cancel arriving during accept does not create a session or call.accept', async () => {
    const { c, recv, sent, sessions } = setup({ ensurePermissions: () => new Promise((r) => setTimeout(() => r(true), 10)) });
    recv(invite());
    const p = c.accept();
    recv({ type: 'call.cancel', fromUserId: PEER, callId: CALL });
    await p;
    expect(sent('call.accept')).toHaveLength(0);
    expect(sessions).toHaveLength(0);
    expect(phase(c)).toBe('idle');
  });
});

describe('connection state', () => {
  async function connected() {
    const t = setup();
    await t.c.invite(PEER, 'Priya', 'audio');
    t.recv({ type: 'call.accept', fromUserId: PEER, callId: CALL });
    await t.flush();
    t.sessions[0]!.o.onConnected();
    return t;
  }

  it('shows reconnecting on a transient drop and recovers', async () => {
    const { c, sessions } = await connected();
    sessions[0]!.o.onConnectionState('disconnected');
    expect(phase(c)).toBe('reconnecting');
    sessions[0]!.o.onConnectionState('connected');
    expect(phase(c)).toBe('connected');
  });

  it('a drop that never recovers becomes FAILED, and Retry rings again', async () => {
    const { c, sessions, sent } = await connected();
    sessions[0]!.o.onConnectionState('disconnected');
    await new Promise((r) => setTimeout(r, 80));
    expect(phase(c)).toBe('failed');
    expect(c.getSnapshot().reason).toBe('Call connection failed');
    expect(c.getSnapshot().peerId).toBe(PEER);
    await c.retry();
    expect(phase(c)).toBe('outgoing');
    expect(sent('call.invite')).toHaveLength(2);
  });

  it('a failed peer connection surfaces as FAILED, not a silent end', async () => {
    const { c, sessions } = await connected();
    sessions[0]!.o.onClosed('connection failed');
    expect(phase(c)).toBe('failed');
  });

  it('never connecting within the timeout is FAILED', async () => {
    const { c, recv, flush } = setup();
    await c.invite(PEER, 'Priya', 'audio');
    recv({ type: 'call.accept', fromUserId: PEER, callId: CALL });
    await flush();
    await new Promise((r) => setTimeout(r, 80));
    expect(phase(c)).toBe('failed');
  });

  it('End from the failed screen returns to idle', async () => {
    const { c, sessions } = await connected();
    sessions[0]!.o.onClosed('connection failed');
    c.hangup();
    expect(phase(c)).toBe('idle');
  });

  it('remote hangup -> ended then idle', async () => {
    const { c, recv } = await connected();
    recv({ type: 'call.end', fromUserId: PEER, callId: CALL });
    expect(phase(c)).toBe('ended');
    await new Promise((r) => setTimeout(r, 40));
    expect(phase(c)).toBe('idle');
  });
});

describe('controls', () => {
  it('mic, camera, switch camera and speaker act on the session/audio route', async () => {
    const applySpeaker = jest.fn();
    const { c, recv, flush, sessions } = setup({ applySpeaker });
    await c.invite(PEER, 'Priya', 'video');
    recv({ type: 'call.accept', fromUserId: PEER, callId: CALL });
    await flush();
    const s = sessions[0]!;
    c.toggleMic();
    expect(s.mic).toBe(false);
    expect(c.getSnapshot().micOn).toBe(false);
    expect(c.getSnapshot().camOn).toBe(true); // a video call starts with the camera on
    await c.switchCamera();
    expect(s.switched).toBe(1);
    await c.toggleCam();
    expect(s.cam).toBe(false);
    expect(c.getSnapshot().camOn).toBe(false);
    await c.switchCamera();
    expect(s.switched).toBe(1); // camera off: nothing to flip
    c.toggleSpeaker();
    expect(applySpeaker).toHaveBeenCalledWith(true);
    expect(c.getSnapshot().speakerOn).toBe(true);
  });

  it('camera on mid voice call asks for camera permission and stays off if refused', async () => {
    const ensureCamera = jest.fn(async () => false);
    const { c, recv, flush, sessions } = setup({ ensureCamera });
    await c.invite(PEER, 'Priya', 'audio');
    recv({ type: 'call.accept', fromUserId: PEER, callId: CALL });
    await flush();
    await c.toggleCam();
    expect(ensureCamera).toHaveBeenCalledTimes(1);
    expect(sessions[0]!.cam).toBe(false);
    expect(c.getSnapshot().camOn).toBe(false);
  });

  it('peer camera state and record hand-off arrive over the data channel', async () => {
    const { c, recv, flush, sessions } = setup();
    await c.invite(PEER, 'Priya', 'audio');
    await flush();
    recv({ type: 'call.accept', fromUserId: PEER, callId: CALL });
    await flush();
    sessions[0]!.o.onPeerMessage({ t: 'state', mic: true, cam: true, sharing: false });
    expect(c.getSnapshot().peerCamOn).toBe(true);
    sessions[0]!.o.onMetaOpen();
    expect(sessions[0]!.sent).toContainEqual({ t: 'record', callId: 'row-1' });
  });

  it('being moved to the room hands over without ending the call row', async () => {
    const onEnterRoom = jest.fn();
    const { c, recv, flush, sessions, api } = setup({ onEnterRoom });
    await c.invite(PEER, 'Priya', 'audio');
    await flush();
    recv({ type: 'call.accept', fromUserId: PEER, callId: CALL });
    await flush();
    sessions[0]!.o.onPeerMessage({ t: 'room', callId: 'room-9' });
    expect(onEnterRoom).toHaveBeenCalledWith('room-9', 'audio');
    expect(phase(c)).toBe('idle');
    expect(api.endCall).not.toHaveBeenCalled();
  });
});

describe('state does not leak between calls', () => {
  it('a new call starts with no old streams, timer start, or reason', async () => {
    const { c, recv, flush, sessions } = setup();
    await c.invite(PEER, 'Priya', 'video');
    recv({ type: 'call.accept', fromUserId: PEER, callId: CALL });
    await flush();
    sessions[0]!.o.onConnected();
    sessions[0]!.o.onRemoteStream(sessions[0]!.remoteStream);
    sessions[0]!.o.onPeerMessage({ t: 'state', mic: true, cam: true, sharing: false });
    expect(c.getSnapshot().connectedAt).toBeDefined();
    expect(c.getSnapshot().remoteStream).toBeDefined();
    c.hangup();
    // Even a late event from the CLOSED session must not resurrect anything.
    sessions[0]!.o.onRemoteStream(sessions[0]!.remoteStream);
    expect(c.getSnapshot()).toMatchObject({ phase: 'idle', connectedAt: undefined, localStream: undefined, remoteStream: undefined, reason: undefined, peerCamOn: false, callId: undefined });

    await c.invite(PEER, 'Priya', 'audio');
    expect(c.getSnapshot()).toMatchObject({ phase: 'outgoing', connectedAt: undefined, localStream: undefined, remoteStream: undefined, camOn: false });
  });

  it('an ended call leaves no stream behind for the next ring', async () => {
    const { c, recv, flush, sessions } = setup();
    await c.invite(PEER, 'Priya', 'audio');
    recv({ type: 'call.accept', fromUserId: PEER, callId: CALL });
    await flush();
    sessions[0]!.o.onConnected();
    recv({ type: 'call.end', fromUserId: PEER, callId: CALL });
    expect(c.getSnapshot().remoteStream).toBeUndefined();
    await new Promise((r) => setTimeout(r, 40));
    recv({ type: 'call.invite', fromUserId: PEER, callId: 'c-2', media: 'audio', fromName: 'Priya' } as never);
    expect(c.getSnapshot()).toMatchObject({ phase: 'incoming', connectedAt: undefined, remoteStream: undefined, localStream: undefined });
  });
});

describe('wire contract (frames exactly as ws-gateway emits them)', () => {
  // services/ws-gateway signal.Frame marshals: type, fromUserId, callId, media,
  // fromName; toUserId is stripped. Parsed by the same schema WsClient uses, so
  // a frame the client would drop as "unrecognized" fails here.
  it('a gateway call.invite parses as a ControlFrame and rings', () => {
    const { ControlFrame } = require('@taskboard/shared') as typeof import('@taskboard/shared');
    const raw = JSON.parse(`{"type":"call.invite","fromUserId":"${PEER}","callId":"${CALL}","media":"video","fromName":"priya@acme.io"}`);
    const parsed = ControlFrame.safeParse(raw);
    expect(parsed.success).toBe(true);
    const { c, recv, events } = setup();
    recv(parsed.data!);
    expect(c.getSnapshot()).toMatchObject({ phase: 'incoming', callId: CALL, peerId: PEER, media: 'video', peerName: 'priya@acme.io' });
    expect(events).toContain(`incoming:${CALL}:video`);
  });

  it('a gateway rtc.peer.unreachable for a ring ends the outgoing call', async () => {
    const { ControlFrame } = require('@taskboard/shared') as typeof import('@taskboard/shared');
    const parsed = ControlFrame.safeParse({ type: 'rtc.peer.unreachable', offerId: CALL, reason: 'offline' });
    expect(parsed.success).toBe(true);
    const { c, recv } = setup();
    await c.invite(PEER, 'Priya', 'audio');
    recv(parsed.data!);
    expect(c.getSnapshot()).toMatchObject({ phase: 'ended', reason: 'User unavailable' });
  });
});

describe('ring handling edge cases', () => {
  it('the same ring delivered twice is one ring, not a second caller to decline', () => {
    const { c, recv, sent, events } = setup();
    recv(invite());
    recv(invite());
    expect(sent('call.decline')).toHaveLength(0);
    expect(phase(c)).toBe('incoming');
    expect(events.filter((e) => e.startsWith('incoming:'))).toHaveLength(1);
  });

  it('is declined as busy while a room call holds the microphone', () => {
    const { c, recv, sent } = setup({ isBusy: () => true });
    recv(invite());
    expect(sent('call.decline')).toHaveLength(1);
    expect(phase(c)).toBe('idle');
  });

  it('a ring arriving while the previous call\'s "ended" screen lingers is not turned away', async () => {
    const { c, recv, flush, sessions, sent } = setup({ lingerMs: 1000 });
    await c.invite(PEER, 'Priya', 'audio');
    recv({ type: 'call.accept', fromUserId: PEER, callId: CALL });
    await flush();
    sessions[0]!.o.onConnected();
    recv({ type: 'call.end', fromUserId: PEER, callId: CALL });
    expect(phase(c)).toBe('ended');
    recv({ type: 'call.invite', fromUserId: PEER, callId: 'c-2', media: 'audio', fromName: 'Priya' } as never);
    expect(sent('call.decline')).toHaveLength(0);
    expect(phase(c)).toBe('incoming');
    c.dispose();
  });

  it('disposing while an invite is still ringing silences the ring', () => {
    const { c, recv, events } = setup();
    recv({ type: 'call.invite', fromUserId: PEER, callId: 'c-9', media: 'audio', fromName: 'Priya' } as never);
    expect(phase(c)).toBe('incoming');
    c.dispose();
    expect(events).toContain('done:c-9:cancelled');
  });

  it('a new outgoing call can start while the ended screen lingers', async () => {
    const { c, recv, flush, sessions } = setup({ lingerMs: 1000 });
    await c.invite(PEER, 'Priya', 'audio');
    recv({ type: 'call.decline', fromUserId: PEER, callId: CALL });
    await flush();
    expect(phase(c)).toBe('rejected');
    await c.invite(PEER, 'Priya', 'audio');
    expect(phase(c)).toBe('outgoing');
    expect(sessions).toHaveLength(0);
    c.dispose();
  });

  it('forced speaker re-applies the route even when the snapshot already says so', () => {
    const applySpeaker = jest.fn();
    const { c } = setup({ applySpeaker });
    c.setSpeaker(true);
    c.setSpeaker(true);
    expect(applySpeaker).toHaveBeenCalledTimes(1);
    c.setSpeaker(true, true);
    expect(applySpeaker).toHaveBeenCalledTimes(2);
  });
});

describe('Add member to a live 1:1 call (web useCall.addPeople)', () => {
  const PEOPLE = [
    { id: 'u-3', name: 'Sam' },
    { id: 'u-4', name: 'Lee' },
  ];
  async function connectedCall(over: Partial<CallDeps> = {}) {
    const t = setup(over);
    await t.c.invite(PEER, 'Priya', 'audio');
    await t.flush();
    t.recv({ type: 'call.accept', fromUserId: PEER, callId: CALL });
    await t.flush();
    t.sessions[0]!.o.onConnected();
    return t;
  }

  it('exposes the call row id once the server row exists (caller) so the UI can enable the button', async () => {
    const { c } = await connectedCall();
    expect(c.getSnapshot().recordId).toBe('row-1');
  });

  it('the callee learns the row id over the data channel', async () => {
    const { c, recv, flush, sessions } = setup();
    recv(invite('audio'));
    await c.accept();
    await flush();
    sessions[0]!.o.onConnected();
    expect(c.getSnapshot().recordId).toBeUndefined();
    sessions[0]!.o.onPeerMessage({ t: 'record', callId: 'row-7' });
    expect(c.getSnapshot().recordId).toBe('row-7');
  });

  it('checks the room, adds each person, tells the peer, and moves this end to the room', async () => {
    const onEnterRoom = jest.fn();
    const { c, api, sessions } = await connectedCall({ onEnterRoom });
    const order: string[] = [];
    api.checkCallReady.mockImplementation(async () => { order.push('token'); });
    api.addCallParticipant.mockImplementation(async (_: string, id: string) => { order.push(`add:${id}`); return {}; });
    const s = sessions[0]!;
    const send = s.send.bind(s);
    s.send = (m) => { order.push(`send:${m.t}`); send(m); };
    const out = await c.addPeople(PEOPLE);
    expect(order).toEqual(['token', 'add:u-3', 'add:u-4', 'send:room']);
    expect(api.addCallParticipant).toHaveBeenCalledWith('row-1', 'u-3');
    expect(s.sent).toContainEqual({ t: 'room', callId: 'row-1' });
    expect(out).toEqual({ added: PEOPLE, failed: [], movedToRoom: true });
    expect(onEnterRoom).toHaveBeenCalledWith('row-1', 'audio');
    expect(s.closed).toBe('moved to the room');
    expect(phase(c)).toBe('idle');
    // The row now belongs to the room: it must not be ended by the hand-over.
    expect(api.endCall).not.toHaveBeenCalled();
  });

  it('adds nobody when the room is unreachable, and stays on the P2P call', async () => {
    const onEnterRoom = jest.fn();
    const { c, api } = await connectedCall({ onEnterRoom });
    api.checkCallReady.mockRejectedValue(Object.assign(new Error('no sfu'), { status: 503 }));
    const out = await c.addPeople(PEOPLE);
    expect(api.addCallParticipant).not.toHaveBeenCalled();
    expect(out.added).toEqual([]);
    expect(out.failed).toHaveLength(2);
    expect(out.failed[0]!.message).toMatch(/not available/);
    expect(out.movedToRoom).toBe(false);
    expect(onEnterRoom).not.toHaveBeenCalled();
    expect(phase(c)).toBe('connected');
  });

  // messaging-svc allows ONE active session per user per call: ClaimCallSession admits a JOIN token only while the
  // seat is free, and refuses the second with 409 (ErrCallSessionActive). The readiness check (mode CHECK) never claims.
  const sessionRule = () => {
    let claimed = false;
    return {
      checkCallReady: jest.fn(async (_c: string) => undefined),
      callToken: jest.fn(async (_c: string) => {
        if (claimed) throw Object.assign(new Error('already joined'), { status: 409 });
        claimed = true;
        return { state: 'JOINED' };
      }),
    };
  };

  it('does not take the room seat while checking, so the room join after the hand-over is accepted', async () => {
    const server = sessionRule();
    let joined: Promise<unknown> | undefined;
    const onEnterRoom = jest.fn((record: string) => {
      joined = server.callToken(record); // what roomController does when this device enters the room
    });
    const { c, api } = await connectedCall({ onEnterRoom });
    api.checkCallReady.mockImplementation(() => server.checkCallReady('row-1'));
    const out = await c.addPeople(PEOPLE);
    expect(out.movedToRoom).toBe(true);
    expect(server.checkCallReady).toHaveBeenCalledWith('row-1');
    await expect(joined).resolves.toEqual({ state: 'JOINED' });
    expect(server.callToken).toHaveBeenCalledTimes(1);
  });

  it('a server that does not know the readiness check yet (400) does not block adding people', async () => {
    const onEnterRoom = jest.fn();
    const { c, api } = await connectedCall({ onEnterRoom });
    api.checkCallReady.mockRejectedValue(Object.assign(new Error('invalid join mode'), { status: 400 }));
    const out = await c.addPeople(PEOPLE);
    expect(out.added).toEqual(PEOPLE);
    expect(out.movedToRoom).toBe(true);
  });

  it('says why when the adder may not use the call room, and adds nobody', async () => {
    for (const [status, text] of [[403, /can't add people/], [404, /no longer exists/], [410, /already ended/], [503, /not available/]] as const) {
      const { c, api } = await connectedCall({ onEnterRoom: jest.fn() });
      api.checkCallReady.mockRejectedValue(Object.assign(new Error('x'), { status }));
      const out = await c.addPeople(PEOPLE);
      expect(out.added).toEqual([]);
      expect(out.failed.map((f) => f.message)).toEqual([expect.stringMatching(text), expect.stringMatching(text)]);
      expect(api.addCallParticipant).not.toHaveBeenCalled();
      expect(phase(c)).toBe('connected');
    }
  });

  it('a failed person is reported, the rest are still added and the call widens', async () => {
    const onEnterRoom = jest.fn();
    const { c, api } = await connectedCall({ onEnterRoom });
    api.addCallParticipant.mockImplementation(async (_: string, id: string) => {
      if (id === 'u-3') throw Object.assign(new Error('forbidden'), { status: 403 });
      return {};
    });
    const out = await c.addPeople(PEOPLE);
    expect(out.added.map((p) => p.id)).toEqual(['u-4']);
    expect(out.failed).toHaveLength(1);
    expect(out.failed[0]!.name).toBe('Sam');
    expect(out.failed[0]!.message).toMatch(/can't be added/);
    expect(out.movedToRoom).toBe(true);
    expect(onEnterRoom).toHaveBeenCalledTimes(1);
  });

  it('when everyone fails the call stays peer-to-peer', async () => {
    const onEnterRoom = jest.fn();
    const { c, api, sessions } = await connectedCall({ onEnterRoom });
    api.addCallParticipant.mockRejectedValue(Object.assign(new Error('x'), { status: 403 }));
    const out = await c.addPeople(PEOPLE);
    expect(out.movedToRoom).toBe(false);
    expect(sessions[0]!.sent.some((m) => m.t === 'room')).toBe(false);
    expect(onEnterRoom).not.toHaveBeenCalled();
    expect(phase(c)).toBe('connected');
  });

  it('refuses (visibly) before the call is connected or has a row', async () => {
    const { c, api } = setup();
    await c.invite(PEER, 'Priya', 'audio');
    const out = await c.addPeople(PEOPLE);
    expect(out.failed).toHaveLength(2);
    expect(api.checkCallReady).not.toHaveBeenCalled();
  });

  it('does not enter the room if the peer hung up while people were being added', async () => {
    const onEnterRoom = jest.fn();
    const { c, api, recv } = await connectedCall({ onEnterRoom });
    api.addCallParticipant.mockImplementation(async () => {
      recv({ type: 'call.end', fromUserId: PEER, callId: CALL });
      return {};
    });
    const out = await c.addPeople(PEOPLE);
    expect(out.movedToRoom).toBe(false);
    expect(onEnterRoom).not.toHaveBeenCalled();
  });
});

describe('1:1 screen sharing (phone → peer)', () => {
  class ShareSession extends FakeSession {
    sharing = false;
    startCalls = 0;
    stopCalls = 0;
    startImpl: () => Promise<boolean> = async () => true;
    async startShare() {
      this.startCalls++;
      const on = await this.startImpl();
      this.sharing = on;
      return on;
    }
    async stopShare() {
      this.stopCalls++;
      this.sharing = false;
    }
  }

  async function sharingCall(over: Partial<CallDeps> = {}) {
    const made: ShareSession[] = [];
    const changes: boolean[] = [];
    const failures: string[] = [];
    const t = setup({
      createSession: (o) => {
        const s = new ShareSession(o);
        made.push(s);
        return s;
      },
      onScreenShareChanged: (v) => changes.push(v),
      screenShareFailed: (r) => failures.push(r),
      ...over,
    });
    await t.c.invite(PEER, 'Priya', 'video');
    await t.flush();
    t.recv({ type: 'call.accept', fromUserId: PEER, callId: CALL });
    await t.flush();
    made[0]!.o.onConnected();
    return { ...t, made, changes, failures };
  }

  it('offers Share only where the session can capture a screen', async () => {
    const capable = await sharingCall();
    expect(capable.c.canShareScreen).toBe(true);
    const plain = setup();
    await plain.c.invite(PEER, 'Priya', 'audio');
    await plain.flush();
    expect(plain.c.canShareScreen).toBe(false);
  });

  it('start then stop: the snapshot follows, and screenshot protection is lifted only while live', async () => {
    const { c, made, changes } = await sharingCall();
    await c.toggleScreenShare();
    expect(made[0]!.startCalls).toBe(1);
    expect(c.getSnapshot().sharing).toBe(true);
    await c.toggleScreenShare();
    expect(made[0]!.stopCalls).toBe(1);
    expect(c.getSnapshot().sharing).toBe(false);
    expect(changes).toEqual([true, false]);
  });

  it('works again after a stop (repeated start/stop)', async () => {
    const { c, made } = await sharingCall();
    for (let i = 0; i < 3; i++) {
      await c.toggleScreenShare();
      expect(c.getSnapshot().sharing).toBe(true);
      await c.toggleScreenShare();
      expect(c.getSnapshot().sharing).toBe(false);
    }
    expect(made[0]!.startCalls).toBe(3);
  });

  it('the user refusing the system capture prompt is silent and leaves nothing shared', async () => {
    const { c, made, failures, changes } = await sharingCall();
    made[0]!.startImpl = async () => {
      throw new Error('NotAllowedError: Permission denied');
    };
    await c.toggleScreenShare();
    expect(c.getSnapshot().sharing).toBe(false);
    expect(failures).toEqual([]);
    expect(changes).toEqual([]);
  });

  it('a genuine capture failure is reported', async () => {
    const { c, made, failures } = await sharingCall();
    made[0]!.startImpl = async () => {
      throw new Error('MediaProjection service did not start');
    };
    await c.toggleScreenShare();
    expect(c.getSnapshot().sharing).toBe(false);
    expect(failures).toEqual(['MediaProjection service did not start']);
  });

  it('a double tap while the system prompt is open starts only one capture', async () => {
    const { c, made } = await sharingCall();
    let release!: (v: boolean) => void;
    made[0]!.startImpl = () => new Promise<boolean>((r) => (release = r));
    const first = c.toggleScreenShare();
    const second = c.toggleScreenShare();
    release(true);
    await Promise.all([first, second]);
    expect(made[0]!.startCalls).toBe(1);
  });

  it('Android ending the capture itself ("Stop sharing") clears the state and restores protection', async () => {
    const { c, made, changes } = await sharingCall();
    await c.toggleScreenShare();
    made[0]!.o.onShareEnded?.();
    expect(c.getSnapshot().sharing).toBe(false);
    expect(changes).toEqual([true, false]);
  });

  it('hanging up mid-share restores screenshot protection (never left lifted)', async () => {
    const { c, changes } = await sharingCall();
    await c.toggleScreenShare();
    c.hangup();
    expect(c.getSnapshot().sharing).toBe(false);
    expect(changes[changes.length - 1]).toBe(false);
  });

  it('ignores the toggle before the call is connected', async () => {
    const made: ShareSession[] = [];
    const t = setup({ createSession: (o) => (made[made.length] = new ShareSession(o)) });
    await t.c.invite(PEER, 'Priya', 'video');
    await t.flush();
    // Accepted, so the media session exists — but the peer connection is not up yet.
    t.recv({ type: 'call.accept', fromUserId: PEER, callId: CALL });
    await t.flush();
    expect(t.c.getSnapshot().phase).not.toBe('connected');
    await t.c.toggleScreenShare();
    expect(made[0]!.startCalls).toBe(0);
    expect(t.c.getSnapshot().sharing).toBe(false);
  });
});

describe('1:1 screen sharing (peer → phone)', () => {
  it('the peer starting and stopping a screen share is reflected from their state message', async () => {
    const t = setup();
    await t.c.invite(PEER, 'Priya', 'video');
    await t.flush();
    t.recv({ type: 'call.accept', fromUserId: PEER, callId: CALL });
    await t.flush();
    t.sessions[0]!.o.onConnected();
    t.sessions[0]!.o.onPeerMessage({ t: 'state', mic: true, cam: false, sharing: true });
    expect(t.c.getSnapshot().peerSharing).toBe(true);
    // Screen-share only: the camera is off and the share still shows.
    expect(t.c.getSnapshot().peerCamOn).toBe(false);
    t.sessions[0]!.o.onPeerMessage({ t: 'state', mic: true, cam: false, sharing: false });
    expect(t.c.getSnapshot().peerSharing).toBe(false);
  });
});
