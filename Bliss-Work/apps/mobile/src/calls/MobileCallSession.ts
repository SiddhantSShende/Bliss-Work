import { AppState } from 'react-native';
import {
  MediaStream,
  RTCPeerConnection,
  mediaDevices,
  type MediaStreamTrack,
  type RTCRtpTransceiver,
} from '@livekit/react-native-webrtc';
import type { CameraPreview, PeerMessage, SessionLike, SessionOpts, StreamHandle } from './callController';

/**
 * One 1:1 WebRTC media session on the native WebRTC stack.
 *
 * Wire-compatible with the web/desktop `CallSession` (packages/app
 * callManager.ts) so a mobile user and a browser/desktop user can call each
 * other: the CALLER creates the offer after the callee accepts, the CALLEE
 * answers, SDP/ICE ride the existing rtc.offer/answer/ice frames with
 * offerId === callId, and non-media messages (peer camera state, the call-row
 * id, "moved to the room") ride the "call-meta" data channel the caller opens.
 *
 * The one deliberate structural match with web: a single sendrecv VIDEO
 * transceiver is added up front even on a voice call. That is what lets the
 * camera be switched on mid-call with replaceTrack() and no renegotiation.
 *
 * Screen sharing mirrors web: the screen is captured with MediaProjection
 * (react-native-webrtc's getDisplayMedia, which runs its own mediaProjection
 * foreground service) and swapped into that same video slot with replaceTrack().
 * A live share therefore OWNS the slot — the camera takes it back when the share
 * stops — and the peer is told through the `sharing` flag on the state message.
 */
type RTCDataChannel = ReturnType<RTCPeerConnection['createDataChannel']>;

export class MobileCallSession implements SessionLike {
  private readonly pc: RTCPeerConnection;
  private local?: MediaStream;
  private videoTx?: RTCRtpTransceiver;
  private camWanted: boolean;
  /** The live screen capture, while sharing. Owns the video sender until stopShare(). */
  private screen?: MediaStream;
  private facing: 'user' | 'environment' = 'user';
  private appSub?: { remove(): void };
  private meta?: RTCDataChannel;
  private readonly remote = new MediaStream();
  private readonly pendingIce: unknown[] = [];
  private remoteSet = false;
  private closed = false;
  private answered = false;
  /** Serialises signalling steps — see the web session for the InvalidState
   *  race this prevents. */
  private ops: Promise<unknown> = Promise.resolve();

  constructor(private readonly o: SessionOpts) {
    this.pc = new RTCPeerConnection(o.iceConfig as never);
    this.camWanted = o.media === 'video';
    // Android takes the camera away while the screen is locked / the app is
    // stopped; the track then reads 'ended' and the preview would freeze.
    this.appSub = AppState.addEventListener('change', (st) => {
      if (st === 'active') void this.recoverCamera();
    });

    this.pc.addEventListener('datachannel', (e: { channel: RTCDataChannel }) => this.bindMeta(e.channel));
    this.pc.addEventListener('icecandidate', (e: { candidate: { toJSON(): unknown } | null }) => {
      if (!e.candidate) return;
      o.sendFrame({
        type: 'rtc.ice',
        toUserId: o.peerId,
        offerId: o.callId,
        candidate: JSON.stringify(e.candidate.toJSON()),
      });
    });
    this.pc.addEventListener('track', (e) => {
      const tracks = e.streams[0]?.getTracks() ?? (e.track ? [e.track] : []);
      for (const t of tracks) {
        if (!this.remote.getTracks().includes(t)) this.remote.addTrack(t);
        this.watchRemoteVideo(t);
      }
      o.onRemoteStream(this.remote as unknown as StreamHandle);
    });
    this.pc.addEventListener('connectionstatechange', () => {
      const state = this.pc.connectionState;
      o.onConnectionState(state);
      if (state === 'connected') o.onConnected();
      else if (state === 'failed') this.close('connection failed');
    });
  }

  /** Remote video tracks already being watched, so a repeated `track` event never adds a second listener. */
  private readonly watched = new WeakSet<object>();

  /**
   * Report whether the peer's video FRAMES are really arriving. The native stack marks a remote video track muted
   * when frames stop (their camera went off, the sender dropped the track, the network stalled) and unmuted when they
   * resume — on the very same track and the same peer connection, so nothing is torn down or renegotiated. The UI
   * uses this to swap a stalled picture for a placeholder instead of leaving the last frame up as if it were live.
   */
  private watchRemoteVideo(t: MediaStreamTrack): void {
    if (t.kind !== 'video' || this.watched.has(t)) return;
    this.watched.add(t);
    const flow = (flowing: boolean) => () => {
      if (!this.closed) this.o.onRemoteVideoFlow?.(flowing);
    };
    t.addEventListener('mute', flow(false));
    t.addEventListener('unmute', flow(true));
  }

  get localStream(): StreamHandle | undefined {
    return this.local as unknown as StreamHandle | undefined;
  }
  get remoteStream(): StreamHandle {
    return this.remote as unknown as StreamHandle;
  }

  private async acquire(): Promise<void> {
    if (this.local) return;
    // A camera opened while the call rang is adopted as is (opening it twice would fight over the device);
    // only the microphone is added to it.
    if (this.o.preview && this.o.media === 'video') {
      const early = this.o.preview.stream as unknown as MediaStream;
      let mic: MediaStream;
      try {
        mic = await mediaDevices.getUserMedia({ audio: true, video: false });
      } catch (e) {
        early.getTracks().forEach((t: MediaStreamTrack) => t.stop());
        throw e;
      }
      if (this.closed) {
        mic.getTracks().forEach((t: MediaStreamTrack) => t.stop());
        early.getTracks().forEach((t: MediaStreamTrack) => t.stop());
        return;
      }
      for (const t of mic.getAudioTracks()) early.addTrack(t);
      this.local = early;
      for (const track of early.getAudioTracks()) this.pc.addTrack(track, early);
      const cam = early.getVideoTracks()[0] ?? null;
      this.videoTx = this.pc.addTransceiver(cam ?? 'video', { direction: 'sendrecv', streams: [early] });
      return;
    }
    const stream = await mediaDevices.getUserMedia({
      // Echo cancellation, noise suppression and AGC are on by default in the
      // native WebRTC audio module (this stack's constraint type has no keys
      // for them), which is the same trio web requests explicitly.
      audio: true,
      video: this.o.media === 'video' ? { facingMode: this.facing } : false,
    });
    // close() can run while the permission prompt is open; a stream that lands
    // afterwards would otherwise keep the mic/camera on with nothing to stop it.
    if (this.closed) {
      stream.getTracks().forEach((t: MediaStreamTrack) => t.stop());
      return;
    }
    this.local = stream;
    for (const track of stream.getAudioTracks()) this.pc.addTrack(track, stream);
    const cam = stream.getVideoTracks()[0] ?? null;
    this.videoTx = this.pc.addTransceiver(cam ?? 'video', { direction: 'sendrecv', streams: [stream] });
  }

  private bindMeta(ch: RTCDataChannel): void {
    this.meta = ch;
    const opened = () => {
      this.announce();
      this.o.onMetaOpen();
    };
    ch.addEventListener('open', opened);
    if (ch.readyState === 'open') opened();
    ch.addEventListener('message', (e: { data: unknown }) => {
      try {
        this.o.onPeerMessage(JSON.parse(String(e.data)) as PeerMessage);
      } catch {
        /* not ours, or malformed — a call is not worth dropping over it */
      }
    });
  }

  send(msg: PeerMessage): void {
    if (this.meta?.readyState !== 'open') return;
    try {
      this.meta.send(JSON.stringify(msg));
    } catch {
      /* channel closed under us */
    }
  }

  private announce(): void {
    this.send({
      t: 'state',
      mic: this.local?.getAudioTracks()[0]?.enabled ?? false,
      cam: this.camWanted,
      sharing: !!this.screen,
    });
  }

  private enqueue<T>(fn: () => Promise<T>): Promise<T | undefined> {
    const next = this.ops.then(() => (this.closed ? undefined : fn()));
    this.ops = next.catch(() => undefined);
    return next;
  }

  startCaller(): Promise<void> {
    return this.enqueue(async () => {
      this.bindMeta(this.pc.createDataChannel('call-meta'));
      await this.acquire();
      if (this.closed) return;
      const offer = await this.pc.createOffer({});
      if (this.closed) return;
      await this.pc.setLocalDescription(offer);
      this.o.sendFrame({ type: 'rtc.offer', toUserId: this.o.peerId, offerId: this.o.callId, sdp: offer.sdp ?? '' });
    }) as Promise<void>;
  }

  async prepareCallee(): Promise<void> {
    await this.acquire();
  }

  onOffer(sdp: string): Promise<void> {
    return this.enqueue(async () => {
      if (this.answered) return; // a retransmit
      await this.acquire();
      if (this.closed) return;
      await this.pc.setRemoteDescription({ type: 'offer', sdp } as never);
      if (this.closed) return;
      this.remoteSet = true;
      await this.flushIce();
      if (this.closed || this.pc.signalingState !== 'have-remote-offer') return;
      const answer = await this.pc.createAnswer();
      if (this.closed) return;
      await this.pc.setLocalDescription(answer);
      this.answered = true;
      this.o.sendFrame({ type: 'rtc.answer', toUserId: this.o.peerId, offerId: this.o.callId, sdp: answer.sdp ?? '' });
    }) as Promise<void>;
  }

  onAnswer(sdp: string): Promise<void> {
    return this.enqueue(async () => {
      if (this.pc.signalingState !== 'have-local-offer') return;
      await this.pc.setRemoteDescription({ type: 'answer', sdp } as never);
      if (this.closed) return;
      this.remoteSet = true;
      await this.flushIce();
    }) as Promise<void>;
  }

  async onIce(encoded: string): Promise<void> {
    let init: unknown;
    try {
      init = JSON.parse(encoded);
    } catch {
      return;
    }
    if (!this.remoteSet) {
      this.pendingIce.push(init);
      return;
    }
    try {
      await this.pc.addIceCandidate(init as never);
    } catch {
      /* late / duplicate candidate */
    }
  }

  private async flushIce(): Promise<void> {
    for (const c of this.pendingIce.splice(0)) {
      try {
        await this.pc.addIceCandidate(c as never);
      } catch {
        /* ignore */
      }
    }
  }

  toggleMic(on?: boolean): boolean {
    const tracks = this.local?.getAudioTracks() ?? [];
    const enabled = on ?? !(tracks[0]?.enabled ?? false);
    for (const t of tracks) t.enabled = enabled;
    this.announce();
    return enabled;
  }

  /** Camera on/off, including the first "on" of a voice call, which acquires a
   *  track and drops it into the video slot reserved by acquire(). Off is
   *  replaceTrack(null) so the peer's UI shows an avatar, not a frozen frame. */
  async setCam(on?: boolean): Promise<boolean> {
    const result = await this.enqueue(async () => {
      if (!this.local) return false;
      const want = on ?? !this.camWanted;
      let track = this.local.getVideoTracks()[0];
      if (want && (!track || track.readyState === 'ended')) {
        if (track) this.local.removeTrack(track);
        const extra = await mediaDevices.getUserMedia({ video: { facingMode: this.facing } });
        if (this.closed) {
          extra.getTracks().forEach((t: MediaStreamTrack) => t.stop());
          return false;
        }
        track = extra.getVideoTracks()[0];
        if (!track) return false;
        this.local.addTrack(track);
      }
      if (track) track.enabled = want;
      this.camWanted = want;
      // A live share owns the sender; the camera takes its place again when the share stops.
      if (!this.screen) await this.videoTx?.sender.replaceTrack(want ? (track ?? null) : null);
      this.announce();
      return want;
    });
    return result ?? false;
  }

  /** Front <-> back camera. The call stays connected: a capturer on the other
   *  facingMode is swapped onto the SAME sender (replaceTrack — no
   *  renegotiation, the peer's video simply continues from the other camera).
   *
   *  NOT `track._switchCamera()`: in @livekit/react-native-webrtc 144 that is
   *  applyConstraints({facingMode}), which the native side refuses to honour
   *  (facing can't change through applyConstraints), so it silently did nothing. */
  async switchCamera(): Promise<void> {
    await this.enqueue(async () => {
      const old = this.local?.getVideoTracks()[0];
      if (this.closed || !this.local || !this.camWanted || !old) return;
      const next: 'user' | 'environment' = this.facing === 'user' ? 'environment' : 'user';
      // One camera at a time: free the current capturer before opening the other.
      this.local.removeTrack(old);
      old.stop();
      (old as MediaStreamTrack & { release?: () => void }).release?.();
      let fresh: MediaStreamTrack | undefined;
      let facing: 'user' | 'environment' = next;
      try {
        fresh = (await mediaDevices.getUserMedia({ video: { facingMode: next } })).getVideoTracks()[0];
      } catch {
        // No such camera: go back to the one we had.
        facing = this.facing;
        fresh = (await mediaDevices.getUserMedia({ video: { facingMode: facing } })).getVideoTracks()[0];
      }
      if (!fresh) return;
      if (this.closed) {
        fresh.stop();
        return;
      }
      this.local.addTrack(fresh);
      this.facing = facing;
      this._camEpoch++;
      if (!this.screen) await this.videoTx?.sender.replaceTrack(fresh);
    });
  }

  /** Capture this device's screen and send it in the video slot. Android shows the system
   *  "start recording" prompt; refusing it rejects (the controller treats that as a plain "no").
   *  Resolves false if the call ended while the prompt was open. */
  async startShare(): Promise<boolean> {
    const result = await this.enqueue(async () => {
      if (!this.videoTx) throw new Error('call has no video slot');
      const stream = await mediaDevices.getDisplayMedia();
      // The call can end while the system prompt is open; a capture landing afterwards has
      // nothing left to stop it.
      if (this.closed) {
        stream.getTracks().forEach((t: MediaStreamTrack) => t.stop());
        return false;
      }
      const track = stream.getVideoTracks()[0];
      if (!track) {
        stream.getTracks().forEach((t: MediaStreamTrack) => t.stop());
        throw new Error('no screen track');
      }
      this.screen?.getTracks().forEach((t: MediaStreamTrack) => t.stop());
      this.screen = stream;
      // Android's own "stop sharing" ends the track without us. Without this the app would keep
      // claiming to share a screen that stopped, and never put the camera back.
      track.addEventListener('ended', () => {
        if (this.screen !== stream) return;
        void this.stopShare().then(() => this.o.onShareEnded?.());
      });
      await this.videoTx.sender.replaceTrack(track);
      this.announce();
      return true;
    });
    return result ?? false;
  }

  /** Stop sharing and give the video slot back to the camera, if the user had it on. Safe to
   *  call when nothing is being shared. */
  async stopShare(): Promise<void> {
    await this.enqueue(async () => {
      if (!this.screen) return;
      this.screen.getTracks().forEach((t: MediaStreamTrack) => t.stop());
      this.screen = undefined;
      const cam = this.local?.getVideoTracks()[0] ?? null;
      await this.videoTx?.sender.replaceTrack(this.camWanted ? cam : null);
      this.announce();
    });
  }

  /** Bumped each time a new camera track is swapped into the (unchanged) local
   *  stream. The stream's URL stays the same, so a native RTCView would keep
   *  rendering the stopped track; the UI keys the preview on this to rebind it. */
  get camEpoch(): number {
    return this._camEpoch;
  }
  private _camEpoch = 0;

  get frontFacing(): boolean {
    return this.facing === 'user';
  }

  /** The OS ended our camera while we were away: get a fresh one into the same slot. */
  private async recoverCamera(): Promise<void> {
    await this.enqueue(async () => {
      const old = this.local?.getVideoTracks()[0];
      if (this.closed || !this.local || !this.camWanted || !old || old.readyState !== 'ended') return;
      const fresh = (await mediaDevices.getUserMedia({ video: { facingMode: this.facing } })).getVideoTracks()[0];
      if (!fresh) return;
      if (this.closed) {
        fresh.stop();
        return;
      }
      this.local.removeTrack(old);
      this.local.addTrack(fresh);
      if (!this.screen) await this.videoTx?.sender.replaceTrack(fresh);
    }).catch(() => {});
  }

  close(reason = 'ended'): void {
    if (this.closed) return;
    this.closed = true;
    this.appSub?.remove();
    this.appSub = undefined;
    this.local?.getTracks().forEach((t: MediaStreamTrack) => t.stop());
    this.screen?.getTracks().forEach((t: MediaStreamTrack) => t.stop());
    this.screen = undefined;
    this.remote.getTracks().forEach((t: MediaStreamTrack) => t.stop());
    try {
      this.pc.close();
    } catch {
      /* ignore */
    }
    this.o.onClosed(reason);
  }
}

/**
 * Open the front camera on its own (no microphone), for the caller's self-view while a video call rings. The session
 * adopts the returned stream when the call is answered; if the call ends first the caller releases it.
 */
export async function openCameraPreview(): Promise<CameraPreview> {
  const stream = await mediaDevices.getUserMedia({ audio: false, video: { facingMode: 'user' } });
  return {
    stream: stream as unknown as StreamHandle,
    release: () => stream.getTracks().forEach((t: MediaStreamTrack) => t.stop()),
  };
}
