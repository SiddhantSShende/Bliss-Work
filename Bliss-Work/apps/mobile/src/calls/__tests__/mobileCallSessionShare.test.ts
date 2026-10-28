/**
 * The 1:1 screen-share track swap in MobileCallSession, against a mocked native WebRTC layer.
 * What is pinned: a share takes over the (single) video sender, the camera comes back when it
 * stops, nothing the camera does mid-share can steal the sender back, and the peer is told.
 */
type Track = { id: string; kind: 'video' | 'audio'; enabled: boolean; readyState: string; stopped: boolean; listeners: Record<string, Array<() => void>>; stop(): void; addEventListener(e: string, f: () => void): void };
const mockTrack = (id: string, kind: 'video' | 'audio' = 'video'): Track => {
  const t: Track = {
    id, kind, enabled: true, readyState: 'live', stopped: false, listeners: {},
    stop() { t.stopped = true; t.readyState = 'ended'; },
    addEventListener(e, f) { (t.listeners[e] ??= []).push(f); },
  };
  return t;
};
class MockStream {
  constructor(private tracks: Track[] = []) {}
  getTracks() { return this.tracks; }
  getVideoTracks() { return this.tracks.filter((t) => t.kind === 'video'); }
  getAudioTracks() { return this.tracks.filter((t) => t.kind === 'audio'); }
  addTrack(t: Track) { this.tracks.push(t); }
  removeTrack(t: Track) { this.tracks = this.tracks.filter((x) => x !== t); }
  toURL() { return 'url'; }
}

const mockReplaced: Array<Track | null> = [];
const mockSent: string[] = [];
let mockDisplay: () => Promise<MockStream>;
let mockCameraSeq = 0;

jest.mock('@livekit/react-native-webrtc', () => {
  class MockPC {
    connectionState = 'new';
    signalingState = 'stable';
    addEventListener() {}
    addTrack() {}
    addTransceiver() {
      return { sender: { replaceTrack: async (t: Track | null) => void mockReplaced.push(t) } };
    }
    createDataChannel() {
      return { readyState: 'open', addEventListener() {}, send: (m: string) => void mockSent.push(m) };
    }
    async createOffer() { return { sdp: 'x' }; }
    async setLocalDescription() {}
    close() {}
  }
  return {
    // Lazy: this factory runs at import time, before the helper class below is initialised.
    MediaStream: class { constructor(tracks?: Track[]) { return new MockStream(tracks); } },
    RTCPeerConnection: MockPC,
    mediaDevices: {
      getUserMedia: async (c: { video?: unknown }) =>
        new MockStream([mockTrack('mic', 'audio'), ...(c.video ? [mockTrack(`cam-${++mockCameraSeq}`)] : [])]),
      getDisplayMedia: () => mockDisplay(),
    },
  };
});
jest.mock('react-native', () => ({ AppState: { addEventListener: () => ({ remove() {} }) }, Platform: { OS: 'android' } }));

import { MobileCallSession } from '../MobileCallSession';

function open(media: 'audio' | 'video' = 'video') {
  const onShareEnded = jest.fn();
  const onClosed = jest.fn();
  const s = new MobileCallSession({
    callId: 'c', peerId: 'p', media, iceConfig: {}, sendFrame: () => {}, onRemoteStream: () => {},
    onConnected: () => {}, onConnectionState: () => {}, onPeerMessage: () => {}, onMetaOpen: () => {},
    onShareEnded, onClosed,
  } as never);
  return { s, onShareEnded, onClosed };
}
const lastState = () => JSON.parse(mockSent[mockSent.length - 1]!) as { t: string; cam: boolean; sharing: boolean };

beforeEach(() => {
  mockReplaced.length = 0;
  mockSent.length = 0;
  mockCameraSeq = 0;
  mockDisplay = async () => new MockStream([mockTrack('screen')]);
});

describe('MobileCallSession screen share', () => {
  it('puts the SCREEN track in the video slot and tells the peer it is sharing', async () => {
    const { s } = open();
    await s.startCaller();
    expect(await s.startShare()).toBe(true);
    expect(mockReplaced[mockReplaced.length - 1]?.id).toBe('screen');
    expect(lastState().sharing).toBe(true);
  });

  it('stopping gives the slot back to the CAMERA and clears the flag', async () => {
    const { s } = open('video');
    await s.startCaller();
    await s.startShare();
    await s.stopShare();
    expect(mockReplaced[mockReplaced.length - 1]?.id).toBe('cam-1');
    expect(lastState().sharing).toBe(false);
  });

  it('stopping with the camera off empties the slot (peer shows an avatar, not a frozen screen)', async () => {
    const { s } = open('audio');
    await s.startCaller();
    await s.startShare();
    await s.stopShare();
    expect(mockReplaced[mockReplaced.length - 1]).toBeNull();
  });

  it('turning the camera on/off mid-share does not steal the video slot from the screen', async () => {
    const { s } = open('video');
    await s.startCaller();
    await s.startShare();
    const before = mockReplaced.length;
    await s.setCam(false);
    await s.setCam(true);
    expect(mockReplaced.length).toBe(before); // no replaceTrack: the share still owns the sender
    expect(lastState().sharing).toBe(true);
    expect(lastState().cam).toBe(true); // the peer still learns the camera preference
    await s.stopShare();
    expect(mockReplaced[mockReplaced.length - 1]?.id).toBe('cam-1'); // camera comes back when the share ends
  });

  it('flipping the camera mid-share does not replace the screen either', async () => {
    const { s } = open('video');
    await s.startCaller();
    await s.startShare();
    const before = mockReplaced.length;
    await s.switchCamera();
    expect(mockReplaced.length).toBe(before);
  });

  it('Android ending the capture ("Stop sharing") restores the camera and notifies the controller', async () => {
    const { s, onShareEnded } = open('video');
    await s.startCaller();
    let screen!: Track;
    mockDisplay = async () => {
      screen = mockTrack('screen');
      return new MockStream([screen]);
    };
    await s.startShare();
    screen.listeners['ended']!.forEach((f) => f());
    await new Promise((r) => setImmediate(r));
    await new Promise((r) => setImmediate(r));
    expect(onShareEnded).toHaveBeenCalledTimes(1);
    expect(mockReplaced[mockReplaced.length - 1]?.id).toBe('cam-1');
    expect(lastState().sharing).toBe(false);
  });

  it('a second share after a stop works, with a fresh capture', async () => {
    const { s } = open('video');
    await s.startCaller();
    let n = 0;
    mockDisplay = async () => new MockStream([mockTrack(`screen-${++n}`)]);
    await s.startShare();
    await s.stopShare();
    await s.startShare();
    expect(mockReplaced[mockReplaced.length - 1]?.id).toBe('screen-2');
    expect(lastState().sharing).toBe(true);
  });

  it('refusing the system capture prompt rejects and leaves the camera in place', async () => {
    const { s } = open('video');
    await s.startCaller();
    mockDisplay = async () => {
      throw new Error('NotAllowedError');
    };
    await expect(s.startShare()).rejects.toThrow('NotAllowedError');
    expect(lastState().sharing).toBe(false);
  });

  it('a capture that arrives after the call ended is stopped, not leaked', async () => {
    const { s } = open('video');
    await s.startCaller();
    const late = mockTrack('late');
    let release!: (st: MockStream) => void;
    mockDisplay = () => new Promise<MockStream>((r) => (release = r));
    const started = s.startShare();
    await new Promise((r) => setImmediate(r));
    s.close('ended');
    release(new MockStream([late]));
    expect(await started).toBe(false);
    expect(late.stopped).toBe(true);
  });

  it('hanging up mid-share stops the capture', async () => {
    const { s } = open('video');
    await s.startCaller();
    let screen!: Track;
    mockDisplay = async () => {
      screen = mockTrack('screen');
      return new MockStream([screen]);
    };
    await s.startShare();
    s.close('ended');
    expect(screen.stopped).toBe(true);
  });
});
