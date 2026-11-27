import type { ClientFrame } from "@taskboard/shared";
import { AUDIO_CAPTURE_DEFAULTS } from "./mediaConstraints";
import { logMicProcessing } from "./callMediaErrors";
import { restoreCameraSender, tuneScreenSender } from "./rtcTuning";
import i18n from "../i18n";
import {
  AUDIO_LOSS_SETTLE_MS,
  SYSTEM_AUDIO_CONSTRAINTS,
  isLiveAudioTrack,
  type ShareStartOptions,
} from "./screenShareAudio";

export type CallMedia = "audio" | "video";

/**
 * Microphone capture constraints.
 *
 * `audio: true` alone leaves AUDIO_CAPTURE_DEFAULTS's three settings to the
 * user agent's discretion, and "whatever the UA felt like" is not a spec
 * guarantee — it varies by browser, by Electron version, and by whether the
 * OS driver is already doing some of it. That produced calls with audible
 * background noise: room tone and keyboard clatter carried through untouched,
 * and worse, the peer's voice leaving the speakers and re-entering the mic to
 * be sent back as echo.
 *
 * Requested as plain booleans rather than `{ ideal: true }` so a device that
 * genuinely cannot do them still yields a track instead of failing the call —
 * these are optional by nature, and a call with noise beats no call.
 */
const AUDIO_CONSTRAINTS: MediaTrackConstraints = AUDIO_CAPTURE_DEFAULTS;

/**
 * Anything the two ends of a call say to each other that is not media.
 *
 * Rides an SCTP data channel on the SAME peer connection as the audio and
 * video, rather than the signaling socket. Three reasons, in order of weight:
 * it is scoped to this call by construction (no callId to check, no frame that
 * can arrive for a call that ended); it needs no new frame type on the gateway,
 * which keeps a purely client-side feature purely client-side; and it arrives
 * at the speed of the media path, where the server-side call events go through
 * the outbox and land a beat later.
 *
 *   state   what the peer's own controls are doing, so "camera off" shows an
 *           avatar instead of a frozen frame and "sharing" can be labelled as a
 *           screen rather than a camera.
 *   record  the id of the persistent call row backing this ring. Minted by the
 *           caller after the invite goes out (see useCall) and told to the
 *           callee here, because both ends need it to call /share and
 *           /participants.
 *   room    "I have added someone; the two of us are moving to the SFU." Three
 *           people cannot share one peer connection.
 */
export type CallPeerMessage =
  | { t: "state"; mic: boolean; cam: boolean; sharing: boolean }
  | { t: "record"; callId: string }
  | { t: "room"; callId: string };

export interface CallSessionOpts {
  callId: string;
  peerId: string;
  media: CallMedia;
  iceConfig: RTCConfiguration;
  sendFrame: (f: ClientFrame) => void;
  onRemoteStream: (stream: MediaStream) => void;
  onConnected: () => void;
  onClosed: (reason: string) => void;
  /** Whether the peer's video track is actually carrying pictures right now —
   *  their camera or their screen. Drives "show the video element" vs "show the
   *  avatar", which cannot be inferred from the track's existence: the video
   *  slot is negotiated up front and stays there, empty, all through a voice
   *  call. */
  onRemoteVideo?: (live: boolean) => void;
  /** A CallPeerMessage from the other end. */
  onPeerMessage?: (msg: CallPeerMessage) => void;
  /** The user stopped the share from the browser's own "Stop sharing" bar
   *  rather than from ours. */
  onShareEnded?: () => void;
  /** The share's system audio stopped on its own (the source went away, or the
   *  capture failed) while the picture carries on. NOT raised when the
   *  presenter stopped the audio or the whole share themselves. */
  onShareAudioEnded?: () => void;
  /** The metadata channel is open. Anything that has to reach the peer exactly
   *  once — the id of the call row backing this ring — is sent from here,
   *  because a send before this point is silently dropped. */
  onMetaOpen?: () => void;
}

/**
 * One 1:1 WebRTC media session. Roles are fixed per call (no glare): the CALLER
 * creates the offer once the callee has accepted; the CALLEE answers. SDP + ICE
 * ride the existing rtc.offer/answer/ice frames with offerId === callId.
 *
 * ICE candidates are JSON-encoded (candidate + sdpMid + sdpMLineIndex) into the
 * frame's `candidate` string — for audio+video there are multiple m-lines, so
 * the bare candidate string the file-transfer path uses isn't enough. Calls own
 * a distinct callId, so they never collide with file-transfer offers on the
 * shared rtc.* channel.
 *
 * The session owns getUserMedia + the RTCPeerConnection and stops every track on
 * close so the camera/mic light goes off.
 *
 * ── Why the video slot exists even on a voice call ───────────────────────────
 * acquire() always adds a sendrecv VIDEO transceiver, whether or not there is a
 * camera track to put in it. That one line is what lets the in-call controls
 * turn the camera on, or start a screen share, in the middle of a call that
 * started as audio: the m-line is already negotiated, so switching what is sent
 * is a replaceTrack() on the existing sender and needs no second offer. Without
 * it those controls would require renegotiation, and this session deliberately
 * does not renegotiate — the fixed-roles design that keeps it free of glare is
 * the same design that makes a mid-call offer unsafe.
 *
 * It must be added BEFORE the remote offer is applied, which is why it lives in
 * acquire() rather than anywhere later: a transceiver created by applying an
 * offer comes out `recvonly`, and a recvonly sender never transmits however
 * many tracks you replace into it.
 */
export class CallSession {
  private readonly pc: RTCPeerConnection;
  private local?: MediaStream;
  /** The screen capture, while one is running. Separate from `local` so that
   *  stopping the share puts the camera back exactly as the user left it. */
  private screen?: MediaStream;
  /** The pre-negotiated video slot — see the class note. */
  private videoTx?: RTCRtpTransceiver;
  /** The pre-negotiated SECOND audio slot, reserved for shared system audio so
   *  it travels beside the microphone rather than replacing it. Same reasoning
   *  as the video slot: no renegotiation mid-call. Absent when the peer's app
   *  predates it (it then never offered one). */
  private screenAudioTx?: RTCRtpTransceiver;
  /** What the user has asked the camera to do, which is not the same as what is
   *  on the wire: while a screen is being shared the camera is off the sender
   *  and this is what it goes back to. */
  private camWanted: boolean;
  private meta?: RTCDataChannel;
  private readonly remote = new MediaStream();
  private readonly pendingIce: RTCIceCandidateInit[] = [];
  private remoteSet = false;
  private closed = false;
  private answered = false;
  /**
   * Serializes the signaling steps.
   *
   * Every handler below is async and awaits getUserMedia (which can block for
   * seconds on the permission prompt) and the SDP calls. Without a queue, two
   * frames arriving during those awaits interleave: both apply a remote offer,
   * the first completes setLocalDescription and returns the connection to
   * `stable`, and the second then calls createAnswer from `stable` — which is
   * the InvalidStateError seen in production ("cannot create an answer in a
   * state other than have-remote-offer or have-local-pranswer").
   */
  private ops: Promise<unknown> = Promise.resolve();

  constructor(private readonly o: CallSessionOpts) {
    this.pc = new RTCPeerConnection(o.iceConfig);
    this.camWanted = o.media === "video";

    // The caller opens the metadata channel (only the offerer may, without a
    // renegotiation); the callee is handed it here.
    this.pc.ondatachannel = (e) => this.bindMeta(e.channel);

    this.pc.onicecandidate = (e) => {
      if (!e.candidate) return;
      o.sendFrame({
        type: "rtc.ice",
        toUserId: o.peerId,
        offerId: o.callId,
        candidate: JSON.stringify(e.candidate.toJSON()),
      });
    };
    this.pc.ontrack = (e) => {
      const tracks = e.streams[0]?.getTracks() ?? [e.track];
      for (const t of tracks) if (!this.remote.getTracks().includes(t)) this.remote.addTrack(t);
      o.onRemoteStream(this.remote);
      if (e.track.kind === "video") this.watchRemoteVideo(e.track);
    };
    this.pc.onconnectionstatechange = () => {
      if (this.pc.connectionState === "connected") o.onConnected();
      else if (this.pc.connectionState === "failed") this.close(i18n.t("calls:endedReasons.connectionFailed"));
    };
  }

  private async acquire(asCaller = false): Promise<void> {
    if (this.local) return;
    const stream = await navigator.mediaDevices.getUserMedia({
      audio: AUDIO_CONSTRAINTS,
      video: this.o.media === "video",
    });
    // close() can run while getUserMedia is still awaiting the permission
    // prompt (e.g. the user cancels, or the peer connection fails, before the
    // browser resolves it). close() only stops tracks it already knows about,
    // so a stream that lands after that point would otherwise sit on the
    // session forever with the camera/mic light still on and nothing left to
    // stop it — the session is already closed and will never call stop() again.
    if (this.closed) {
      stream.getTracks().forEach((t) => t.stop());
      return;
    }
    this.local = stream;
    logMicProcessing("call:acquired", this.local.getAudioTracks()[0]);
    for (const track of this.local.getAudioTracks()) this.pc.addTrack(track, this.local);
    // One video slot, always — with the camera in it on a video call, and empty
    // on a voice call so the Video and Share Screen controls have somewhere to
    // put a track later. See the class note.
    const cam = this.local.getVideoTracks()[0] ?? null;
    this.videoTx = this.pc.addTransceiver(cam ?? "video", {
      direction: "sendrecv",
      streams: [this.local],
    });
    // The offerer reserves the system-audio slot; the answerer adopts the one
    // the offer carries (adoptScreenAudioSlot) — see the class note on why the
    // answerer cannot simply pre-create its own. An idle slot with no track
    // sends nothing.
    if (asCaller) {
      this.screenAudioTx = this.pc.addTransceiver("audio", { direction: "sendrecv", streams: [this.local] });
    }
  }

  /**
   * Answerer: find the offer's second audio section and make it sendrecv, so
   * this side can send its system audio too.
   *
   * Audio m= sections are told apart by position in the offer: the first is the
   * microphone (acquire() adds that track before anything else, on both sides),
   * the second is the system-audio slot. A transceiver the offer itself creates
   * comes out recvonly, which is why it has to be flipped here — before
   * createAnswer, so it lands in THIS answer with no second negotiation. An
   * offer from an older app has only one audio section, and then there is no
   * slot: sharing audio from this side is reported unavailable, never faked.
   */
  private adoptScreenAudioSlot(): void {
    if (this.screenAudioTx) return;
    const audioSections = this.pc
      .getTransceivers()
      .filter((t) => t.mid !== null && (t.receiver.track ?? t.sender.track)?.kind === "audio")
      .sort((a, b) => Number(a.mid) - Number(b.mid) || 0);
    const slot = audioSections[1];
    if (!slot) return;
    slot.direction = "sendrecv";
    this.screenAudioTx = slot;
  }

  /** Attach the metadata channel and start reporting our own state on it. */
  private bindMeta(ch: RTCDataChannel): void {
    this.meta = ch;
    const opened = () => {
      this.announce();
      this.o.onMetaOpen?.();
    };
    ch.onopen = opened;
    // The callee is handed a channel that some browsers have already opened, in
    // which case `open` has been and gone and the handler above never fires.
    if (ch.readyState === "open") opened();
    ch.onmessage = (e) => {
      try {
        this.o.onPeerMessage?.(JSON.parse(String(e.data)) as CallPeerMessage);
      } catch {
        /* not ours, or malformed — a call is not worth dropping over it */
      }
    };
  }

  /** Send the peer a non-media message. Best-effort by design: the channel is
   *  open for the life of a connected call, and anything sent before it opens
   *  or after it closes is state the other end re-learns from the next
   *  announce() or from the server. */
  send(msg: CallPeerMessage): void {
    if (this.meta?.readyState !== "open") return;
    try {
      this.meta.send(JSON.stringify(msg));
    } catch {
      /* channel closed under us */
    }
  }

  /** Tell the peer what our controls are doing. */
  private announce(): void {
    this.send({
      t: "state",
      mic: this.local?.getAudioTracks()[0]?.enabled ?? false,
      cam: this.camWanted,
      sharing: !!this.screen,
    });
  }

  /** Report whether the peer's video slot is actually carrying pictures. The
   *  track exists from the moment the call connects; `muted` is what says
   *  whether anything is coming down it. */
  private watchRemoteVideo(track: MediaStreamTrack): void {
    const report = () => this.o.onRemoteVideo?.(!track.muted && track.readyState === "live");
    track.addEventListener("mute", report);
    track.addEventListener("unmute", report);
    track.addEventListener("ended", report);
    report();
  }

  /** Caller: acquire media + send the offer (called after call.accept).
   *
   *  Queued like every other signaling step so the offer is fully applied before
   *  an answer can be. Otherwise an answer arriving while getUserMedia is still
   *  blocked on the permission prompt would find signalingState `stable` and be
   *  dropped, and the call would never connect. */
  startCaller(): Promise<void> {
    return this.enqueue(async () => {
      // Before the offer, so the channel is described by it: only the offerer
      // may open one, and this session does not renegotiate.
      this.bindMeta(this.pc.createDataChannel("call-meta"));
      await this.acquire(true);
      if (this.closed) return;
      const offer = await this.pc.createOffer();
      if (this.closed) return;
      await this.pc.setLocalDescription(offer);
      this.o.sendFrame({ type: "rtc.offer", toUserId: this.o.peerId, offerId: this.o.callId, sdp: offer.sdp ?? "" });
    });
  }

  /** Callee: acquire media up-front (on accept) so it's ready when the offer lands. */
  async prepareCallee(): Promise<void> {
    await this.acquire();
  }

  /** Caller: acquire media as soon as the ring goes out, so the caller's own
   *  preview is live immediately instead of waiting for startCaller() at
   *  call.accept. acquire() is idempotent, so startCaller() calling it again
   *  later is a no-op that reuses this same stream. */
  async prepareCaller(): Promise<void> {
    await this.acquire(true);
  }

  /** Run a signaling step after all earlier ones finish, and never on a closed
   *  session. One step throwing must not wedge the queue for the rest.
   *  Returns `undefined` (instead of running `fn`) if the session had already
   *  closed by the time its turn came up — callers whose own return type
   *  cannot naturally carry that (setCam, startShare) translate it back into
   *  their own "did nothing" result. */
  private enqueue<T>(fn: () => Promise<T>): Promise<T | undefined> {
    const next = this.ops.then(() => (this.closed ? undefined : fn()));
    this.ops = next.catch(() => undefined);
    return next;
  }

  onOffer(sdp: string): Promise<void> {
    return this.enqueue(() => this.applyOffer(sdp));
  }

  private async applyOffer(sdp: string): Promise<void> {
    // Roles are fixed and this session never renegotiates, so a second offer is
    // a retransmit. Answering it again is exactly what threw before.
    if (this.answered) return;
    await this.acquire();
    if (this.closed) return;
    await this.pc.setRemoteDescription({ type: "offer", sdp });
    if (this.closed) return;
    this.remoteSet = true;
    await this.flushIce();
    if (this.closed) return;
    // Re-check rather than assume: close() or a failed state transition during
    // the awaits above would make createAnswer throw.
    if (this.pc.signalingState !== "have-remote-offer") return;
    await this.reclaimVideoTransceiver();
    this.adoptScreenAudioSlot();
    const answer = await this.pc.createAnswer();
    if (this.closed) return;
    await this.pc.setLocalDescription(answer);
    this.answered = true;
    this.o.sendFrame({ type: "rtc.answer", toUserId: this.o.peerId, offerId: this.o.callId, sdp: answer.sdp ?? "" });
  }

  /**
   * Move the camera track onto whichever transceiver the browser actually
   * associated with the offer's video m= section, if that turns out not to be
   * `videoTx`.
   *
   * The class doc above already accounts for the "transceiver created BY the
   * offer comes out recvonly" hazard by reserving `videoTx` in acquire(),
   * BEFORE setRemoteDescription runs — but that guard turns out not to be
   * sufficient on its own. Verified against Chromium 130, twice: once through
   * this app end to end, and once in a two-line reproduction with no app code
   * at all (two bare RTCPeerConnections, nothing else). A transceiver created
   * via addTransceiver(track, {direction:"sendrecv"}) BEFORE the first
   * setRemoteDescription is NOT reliably matched against that same offer's
   * own m= section — the browser leaves it associated with nothing (mid stays
   * null forever) and creates a SEPARATE, fresh transceiver for the m= line,
   * defaulting that one to recvonly since it carries no track. `videoTx` ends
   * up pointing at a transceiver that is not part of the session at all,
   * while the one `createAnswer()` actually serializes has nothing to send —
   * so the answer tells the caller "receive only", and the caller never gets
   * a picture no matter what videoTx's sender later replaceTrack()s.
   *
   * Runs after setRemoteDescription (so the real transceiver exists to find)
   * and before createAnswer (so the correction lands in THIS answer with no
   * second negotiation, which this session does not support). Finds the
   * associated transceiver by its mid + receiving kind — never by array
   * index, since which slot ends up "the extra one" is an artifact of
   * whichever transceiver the browser chose to (mis)reuse, not something this
   * code controls — and re-points `videoTx` at it so a later setCam/
   * startShare/stopShare keeps replacing tracks on the transceiver that is
   * actually live, instead of one the peer will never see.
   */
  private async reclaimVideoTransceiver(): Promise<void> {
    const associated = this.pc
      .getTransceivers()
      .find((t) => t.mid !== null && (t.receiver.track ?? t.sender.track)?.kind === "video");
    if (!associated || associated === this.videoTx) return;
    // Same track acquire() would have attached here: the camera if this is a
    // video call, absent (an empty, reserved sendrecv slot) if it is a voice
    // call — see the class doc on why the slot exists either way.
    await associated.sender.replaceTrack(this.local?.getVideoTracks()[0] ?? null);
    associated.direction = "sendrecv";
    this.videoTx = associated;
  }

  onAnswer(sdp: string): Promise<void> {
    return this.enqueue(() => this.applyAnswer(sdp));
  }

  private async applyAnswer(sdp: string): Promise<void> {
    // Same shape of bug on the caller's side: setRemoteDescription({answer}) is
    // only legal from have-local-offer, so a duplicate answer frame threw too.
    if (this.pc.signalingState !== "have-local-offer") return;
    await this.pc.setRemoteDescription({ type: "answer", sdp });
    if (this.closed) return;
    this.remoteSet = true;
    await this.flushIce();
  }

  async onIce(encoded: string): Promise<void> {
    let init: RTCIceCandidateInit;
    try {
      init = JSON.parse(encoded) as RTCIceCandidateInit;
    } catch {
      return;
    }
    if (!this.remoteSet) {
      this.pendingIce.push(init);
      return;
    }
    try {
      await this.pc.addIceCandidate(init);
    } catch {
      /* late / duplicate candidate — safe to ignore */
    }
  }

  private async flushIce(): Promise<void> {
    for (const c of this.pendingIce.splice(0)) {
      try {
        await this.pc.addIceCandidate(c);
      } catch {
        /* ignore */
      }
    }
  }

  get localStream(): MediaStream | undefined {
    return this.local;
  }
  get remoteStream(): MediaStream {
    return this.remote;
  }
  /** The screen capture, for the sharer's own preview. */
  get screenStream(): MediaStream | undefined {
    return this.screen;
  }
  get sharing(): boolean {
    return !!this.screen;
  }
  /** System audio is being SENT right now: a live track on a live share. */
  get sharingAudio(): boolean {
    return !!this.screen?.getAudioTracks().some((t) => isLiveAudioTrack(t));
  }

  toggleMic(on?: boolean): boolean {
    const tracks = this.local?.getAudioTracks() ?? [];
    const enabled = on ?? !(tracks[0]?.enabled ?? false);
    for (const t of tracks) t.enabled = enabled;
    this.announce();
    return enabled;
  }

  /**
   * Turn the camera on or off, including on a call that started as voice-only.
   *
   * The first "on" for a voice call is the one that does real work: there is no
   * camera track yet, so it asks for one — a permission prompt the user has not
   * seen at this point in the call — and drops it into the video slot reserved
   * at acquire() time. Off is replaceTrack(null) rather than `enabled = false`
   * so the peer's track goes properly muted and their UI shows an avatar,
   * instead of a still frame of whatever the camera saw last, and the capture
   * is stopped so the device is released; turning it back on re-acquires.
   */
  async setCam(on?: boolean): Promise<boolean> {
    // Queued like every other signaling step (see enqueue): without this, two
    // rapid toggles both see "no track yet" and both call getUserMedia(),
    // leaving two live camera captures running until close() stops them.
    const result = await this.enqueue(async () => {
      if (!this.local) return false;
      const want = on ?? !this.camWanted;
      let track = this.local.getVideoTracks()[0];
      if (want && !track) {
        const extra = await navigator.mediaDevices.getUserMedia({ video: true });
        // Same race as acquire(): the call can end while this permission prompt
        // is still open. A track landing after close() has nothing left to stop
        // it, so it must be stopped here instead of added to the (torn-down) call.
        if (this.closed) {
          extra.getTracks().forEach((t) => t.stop());
          return false;
        }
        track = extra.getVideoTracks()[0];
        if (!track) return false;
        this.local.addTrack(track);
      }
      if (track) track.enabled = want;
      this.camWanted = want;
      // A live share owns the sender; the camera takes its place again when the
      // share stops (see stopShare).
      if (!this.screen) await this.videoTx?.sender.replaceTrack(want ? (track ?? null) : null);
      // Off releases the device, not just the picture: a merely disabled track
      // keeps the camera open (and its light on) until the call ends. The next
      // "on" takes the `want && !track` path above and captures a fresh one.
      // Stopped only AFTER the sender let go of it, so the peer sees the track
      // go muted rather than end.
      if (!want && track) {
        this.local.removeTrack(track);
        track.stop();
      }
      this.announce();
      return want;
    });
    // undefined means the session closed before this step's turn came up —
    // there is nothing to report on, so "camera is off" is the honest answer.
    return result ?? false;
  }

  /**
   * Start sharing a screen, window or tab, optionally with its audio.
   *
   * Returns what the user actually picked, as the browser reports it
   * (`displaySurface`): "monitor" | "window" | "browser". The API accepts those
   * spellings directly, so the caller can hand the value straight to
   * POST /calls/{id}/share without translating it.
   *
   * `audio` reports what was actually put on the wire, not what was asked for:
   * the browser may offer no audio for the chosen source, and the peer may have
   * no slot for it. `audioUnavailable` says which, when it was asked for and
   * did not happen.
   */
  async startShare(
    opts: ShareStartOptions = {},
  ): Promise<{ surface: string; audio: boolean; audioUnavailable?: "no-track" | "peer-unsupported" }> {
    // Queued like every other signaling step (see enqueue and setCam above):
    // without this, a share started the instant setCam is also mid-flight
    // could interleave their replaceTrack() calls on the same sender.
    const result = await this.enqueue(async () => {
      if (!this.videoTx) throw new Error("call has no video slot");
      // Audio is requested only when asked for AND there is somewhere to send it.
      const askAudio = !!opts.audio && !!this.screenAudioTx;
      const constraints = askAudio
        ? { video: true, audio: SYSTEM_AUDIO_CONSTRAINTS, selfBrowserSurface: "exclude", systemAudio: "include" }
        : { video: true, audio: false };
      const stream = await navigator.mediaDevices.getDisplayMedia(constraints as DisplayMediaStreamOptions);
      // Same race as acquire(): the call (or the share) can end while the
      // picker is still open. A stream landing after close() has nothing left
      // to stop it, so it must be stopped here rather than wired into the
      // (torn-down) call.
      if (this.closed) {
        stream.getTracks().forEach((t) => t.stop());
        throw new Error("call ended");
      }
      const track = stream.getVideoTracks()[0];
      if (!track) {
        stream.getTracks().forEach((t) => t.stop());
        throw new Error("no screen track");
      }
      this.screen?.getTracks().forEach((t) => t.stop());
      this.screen = stream;
      await this.videoTx.sender.replaceTrack(track);
      // Cap/hint the encoder for screen content (30 fps, keep resolution) —
      // without it the browser picks its own ceiling. Best-effort; see rtcTuning.
      await tuneScreenSender(this.videoTx.sender, track);
      // Chrome's own "Stop sharing" bar is not our button, but it ends the share
      // all the same. Without this the app would keep claiming to share a screen
      // that stopped, and would never put the camera back.
      track.addEventListener("ended", () => {
        void this.stopShare().then(() => this.o.onShareEnded?.());
      });
      const audioTrack = stream.getAudioTracks()[0];
      let audio = false;
      if (audioTrack && askAudio && this.screenAudioTx) {
        await this.screenAudioTx.sender.replaceTrack(audioTrack);
        audio = true;
        audioTrack.addEventListener("ended", () => {
          // The whole share ending ends this track too (audio first, then the
          // picture) — that is onShareEnded's to report, not a lost-audio
          // notice. Wait out the picture's own end before deciding (see
          // AUDIO_LOSS_SETTLE_MS); only a share still going afterwards counts.
          setTimeout(() => {
            if (this.closed || this.screen !== stream || track.readyState !== "live") return;
            void this.stopShareAudio().then(() => this.o.onShareAudioEnded?.());
          }, AUDIO_LOSS_SETTLE_MS);
        });
      } else if (audioTrack) {
        // Audio we did not ask for (or cannot send) must not linger, capturing.
        audioTrack.stop();
        stream.removeTrack(audioTrack);
      }
      this.announce();
      const settings = track.getSettings() as MediaTrackSettings & { displaySurface?: string };
      return {
        surface: settings.displaySurface ?? "monitor",
        audio,
        audioUnavailable: opts.audio && !audio ? (this.screenAudioTx ? "no-track" : "peer-unsupported") : undefined,
      } as const;
    });
    // undefined means the session closed before this step's turn came up.
    if (result === undefined) throw new Error("call ended");
    return result;
  }

  /** Stop sending the computer's sound but keep the picture. The microphone is
   *  a different sender and is not touched. Safe when there is no audio. */
  async stopShareAudio(): Promise<void> {
    await this.enqueue(async () => {
      for (const t of this.screen?.getAudioTracks() ?? []) {
        t.stop();
        this.screen?.removeTrack(t);
      }
      await this.screenAudioTx?.sender.replaceTrack(null);
      this.announce();
    });
  }

  /** Stop sharing and give the video slot back to the camera, if the user had
   *  it on. Safe to call when nothing is being shared.
   *
   *  Queued like every other signaling step (see enqueue and setCam/startShare
   *  above): without this, a camera toggle and a share stop racing each other —
   *  including the browser's own "Stop sharing" UI firing mid-toggle — could
   *  interleave their replaceTrack() calls on the same sender. */
  async stopShare(): Promise<void> {
    await this.enqueue(async () => {
      if (!this.screen) return;
      this.screen.getTracks().forEach((t) => t.stop());
      this.screen = undefined;
      const cam = this.local?.getVideoTracks()[0] ?? null;
      await this.videoTx?.sender.replaceTrack(this.camWanted ? cam : null);
      if (this.videoTx) await restoreCameraSender(this.videoTx.sender);
      // Nothing of the share may keep flowing once it is over.
      await this.screenAudioTx?.sender.replaceTrack(null);
      this.announce();
    });
  }

  close(reason = "ended"): void {
    if (this.closed) return;
    this.closed = true;
    this.local?.getTracks().forEach((t) => t.stop());
    this.screen?.getTracks().forEach((t) => t.stop());
    this.remote.getTracks().forEach((t) => t.stop());
    try {
      this.pc.close();
    } catch {
      /* ignore */
    }
    this.o.onClosed(reason);
  }
}
