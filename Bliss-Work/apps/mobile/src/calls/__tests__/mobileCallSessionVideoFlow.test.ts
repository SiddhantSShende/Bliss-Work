/**
 * Two things MobileCallSession does for the video call UI, against a mocked native WebRTC layer:
 *  - it reports whether the peer's video FRAMES are really arriving (the native track 'mute' / 'unmute' events), once
 *    per track and never after the session closed, so a stalled or switched-off camera cannot stay on screen as a
 *    frozen frame;
 *  - it adopts a camera that was opened while the call rang, instead of opening the camera a second time.
 */
type Listener = (e?: unknown) => void;
type Track = {
  id: string;
  kind: 'video' | 'audio';
  enabled: boolean;
  readyState: string;
  stopped: boolean;
  listeners: Record<string, Listener[]>;
  stop(): void;
  addEventListener(e: string, f: Listener): void;
};
const mockTrack = (id: string, kind: 'video' | 'audio' = 'video'): Track => {
  const t: Track = {
    id, kind, enabled: true, readyState: 'live', stopped: false, listeners: {},
    stop() { t.stopped = true; t.readyState = 'ended'; },
    addEventListener(e, f) { (t.listeners[e] ??= []).push(f); },
  };
  return t;
};
const fire = (t: Track, name: 'mute' | 'unmute') => (t.listeners[name] ?? []).forEach((f) => f());

class MockStream {
  constructor(private tracks: Track[] = []) {}
  getTracks() { return this.tracks; }
  getVideoTracks() { return this.tracks.filter((t) => t.kind === 'video'); }
  getAudioTracks() { return this.tracks.filter((t) => t.kind === 'audio'); }
  addTrack(t: Track) { if (!this.tracks.includes(t)) this.tracks.push(t); }
  removeTrack(t: Track) { this.tracks = this.tracks.filter((x) => x !== t); }
  toURL() { return 'url'; }
}

const mockPcListeners: Record<string, Listener[]> = {};
const mockTransceivers: Array<{ source: unknown }> = [];
const mockGetUserMedia = jest.fn();

jest.mock('@livekit/react-native-webrtc', () => {
  class MockPC {
    connectionState = 'new';
    signalingState = 'stable';
    addEventListener(name: string, f: Listener) { (mockPcListeners[name] ??= []).push(f); }
    addTrack() {}
    addTransceiver(source: unknown) {
      mockTransceivers.push({ source });
      return { sender: { replaceTrack: async () => {} } };
    }
    createDataChannel() { return { readyState: 'open', addEventListener() {}, send() {} }; }
    async createOffer() { return { sdp: 'x' }; }
    async setLocalDescription() {}
    close() {}
  }
  return {
    MediaStream: class { constructor(tracks?: Track[]) { return new MockStream(tracks); } },
    RTCPeerConnection: MockPC,
    mediaDevices: { getUserMedia: (c: unknown) => mockGetUserMedia(c) },
  };
});
jest.mock('react-native', () => ({ AppState: { addEventListener: () => ({ remove() {} }) }, Platform: { OS: 'android' } }));

import { MobileCallSession } from '../MobileCallSession';

function open(over: Record<string, unknown> = {}, media: 'audio' | 'video' = 'video') {
  const onRemoteVideoFlow = jest.fn();
  const s = new MobileCallSession({
    callId: 'c', peerId: 'p', media, iceConfig: {}, sendFrame: () => {}, onRemoteStream: () => {},
    onConnected: () => {}, onConnectionState: () => {}, onPeerMessage: () => {}, onMetaOpen: () => {},
    onRemoteVideoFlow, onClosed: () => {}, ...over,
  } as never);
  return { s, onRemoteVideoFlow };
}
const emitTrack = (track: Track) => (mockPcListeners.track ?? []).forEach((f) => f({ streams: [], track }));

beforeEach(() => {
  for (const k of Object.keys(mockPcListeners)) delete mockPcListeners[k];
  mockTransceivers.length = 0;
  mockGetUserMedia.mockReset();
  mockGetUserMedia.mockImplementation(async (c: { video?: unknown; audio?: unknown }) =>
    new MockStream([...(c.audio ? [mockTrack('mic', 'audio')] : []), ...(c.video ? [mockTrack('cam')] : [])]),
  );
});

describe('remote video frame flow', () => {
  it('reports stopped and resumed frames from the native mute / unmute events', () => {
    const { onRemoteVideoFlow } = open();
    const video = mockTrack('remote-video');
    emitTrack(video);
    fire(video, 'mute');
    expect(onRemoteVideoFlow).toHaveBeenLastCalledWith(false);
    fire(video, 'unmute');
    expect(onRemoteVideoFlow).toHaveBeenLastCalledWith(true);
    expect(onRemoteVideoFlow).toHaveBeenCalledTimes(2);
  });

  it('listens once per track even if the track event repeats (no duplicate listeners)', () => {
    const { onRemoteVideoFlow } = open();
    const video = mockTrack('remote-video');
    emitTrack(video);
    emitTrack(video);
    emitTrack(video);
    expect(video.listeners.mute).toHaveLength(1);
    expect(video.listeners.unmute).toHaveLength(1);
    fire(video, 'mute');
    expect(onRemoteVideoFlow).toHaveBeenCalledTimes(1);
  });

  it('ignores audio tracks — only video frames matter here', () => {
    const { onRemoteVideoFlow } = open();
    const audio = mockTrack('remote-audio', 'audio');
    emitTrack(audio);
    expect(audio.listeners.mute).toBeUndefined();
    expect(onRemoteVideoFlow).not.toHaveBeenCalled();
  });

  it('says nothing once the session is closed', () => {
    const { s, onRemoteVideoFlow } = open();
    const video = mockTrack('remote-video');
    emitTrack(video);
    s.close('done');
    fire(video, 'mute');
    expect(onRemoteVideoFlow).not.toHaveBeenCalled();
  });
});

describe('adopting a camera opened while the call rang', () => {
  it('opens only the microphone and sends the existing camera track — the camera is not opened twice', async () => {
    const cam = mockTrack('early-cam');
    const early = new MockStream([cam]);
    const release = jest.fn();
    const { s } = open({ preview: { stream: early, release } });
    await s.startCaller();
    expect(mockGetUserMedia).toHaveBeenCalledTimes(1);
    expect(mockGetUserMedia).toHaveBeenCalledWith({ audio: true, video: false });
    expect(mockTransceivers[0]!.source).toBe(cam);
    expect(s.localStream).toBe(early);
    expect(early.getAudioTracks()).toHaveLength(1);
    expect(early.getVideoTracks()).toEqual([cam]);
    expect(cam.stopped).toBe(false);
  });

  it('closing the session stops the adopted camera too', async () => {
    const cam = mockTrack('early-cam');
    const { s } = open({ preview: { stream: new MockStream([cam]), release: jest.fn() } });
    await s.startCaller();
    s.close('hangup');
    expect(cam.stopped).toBe(true);
  });

  it('frees the early camera if the microphone cannot be opened', async () => {
    const cam = mockTrack('early-cam');
    mockGetUserMedia.mockRejectedValue(new Error('mic denied'));
    const { s } = open({ preview: { stream: new MockStream([cam]), release: jest.fn() } });
    await expect(s.startCaller()).rejects.toThrow('mic denied');
    expect(cam.stopped).toBe(true);
  });

  it('a voice call ignores any preview and opens its own microphone-only stream', async () => {
    const { s } = open({ preview: { stream: new MockStream([mockTrack('early-cam')]), release: jest.fn() } }, 'audio');
    await s.startCaller();
    expect(mockGetUserMedia).toHaveBeenCalledWith(expect.objectContaining({ audio: true, video: false }));
  });

  it('without a preview the session opens microphone and camera together, as before', async () => {
    const { s } = open();
    await s.startCaller();
    expect(mockGetUserMedia).toHaveBeenCalledTimes(1);
    expect(mockGetUserMedia).toHaveBeenCalledWith(expect.objectContaining({ audio: true, video: { facingMode: 'user' } }));
  });
});
