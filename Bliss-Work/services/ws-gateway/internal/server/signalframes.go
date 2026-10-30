package server

import (
	"context"
	"encoding/json"
	"errors"
	"time"

	"github.com/task-board/ws-gateway/internal/hub"
	wsmetrics "github.com/task-board/ws-gateway/internal/metrics"
	"github.com/task-board/ws-gateway/internal/signal"
)

type clientFrame struct {
	Type        string `json:"type"`
	LastSeenSeq *int64 `json:"lastSeenSeq"`
	// Caps are what a hello says the client understands (see replay.go).
	Caps       []string `json:"caps"`
	Token      string   `json:"token"`
	MessageIDs []string `json:"messageIds"`
	// rtc.* discriminants
	ToUserID             string `json:"toUserId"`
	OfferID              string `json:"offerId"`
	SDP                  string `json:"sdp"`
	Candidate            string `json:"candidate"`
	Reason               string `json:"reason"`
	ResumeFromChunkIndex *int64 `json:"resumeFromChunkIndex"`
	// typing discriminants
	ConversationID string `json:"conversationId"`
	State          string `json:"state"`
	// call discriminants
	CallID string `json:"callId"`
	Media  string `json:"media"`
}

// maxAckBatch caps a single message.ack frame size — a client that
// over-batches is throttled at the source.
const maxAckBatch = 64

// handleClientFrame parses and runs one frame synchronously. The read loop does
// not use it (it dispatches, see frames.go); it is the in-process entry point for
// code and tests that want a frame handled to completion.
func (s *Server) handleClientFrame(ctx context.Context, conn *hub.Conn, sess *session, data []byte) {
	var f clientFrame
	if err := json.Unmarshal(data, &f); err != nil {
		return
	}
	s.runFrame(ctx, conn, sess, &f)
}

// runFrame executes one validated frame under its own deadline, so a slow
// dependency delays that frame and nothing else.
func (s *Server) runFrame(ctx context.Context, conn *hub.Conn, sess *session, f *clientFrame) {
	fctx, cancel := context.WithTimeout(ctx, frameTimeout(f.Type))
	defer cancel()
	defer func() {
		if errors.Is(fctx.Err(), context.DeadlineExceeded) && ctx.Err() == nil {
			wsmetrics.StageError(wsmetrics.StageFrame, fctx.Err())
			s.log.Warn("frame handler exceeded its deadline", "type", f.Type, "conn", conn.ConnID)
		}
	}()

	switch f.Type {
	case "hello":
		s.hello(fctx, conn, sess, f)
	case "ping":
		s.enqueueJSON(conn, map[string]string{"type": "pong"})
	case "message.ack":
		// Phase 5: the recipient ack'd receipt of these messageIds. The
		// dispatcher batches per-recipient and POSTs to messaging-svc, which
		// is the canonical producer for MessageDelivered events.
		if s.dispatcher == nil {
			return
		}
		ids := f.MessageIDs
		if len(ids) > maxAckBatch {
			ids = ids[:maxAckBatch]
		}
		user := sess.claims.Load().UserID
		for _, id := range ids {
			if len(id) > maxAckIDLen {
				continue
			}
			s.dispatcher.Ack(user, id)
		}
	case "auth.renew":
		s.handleAuthRenew(fctx, conn, sess, f.Token)
	case "rtc.offer", "rtc.answer", "rtc.ice", "rtc.cancel":
		s.handleSignalingFrame(fctx, conn, sess, f)
	case "typing":
		s.handleTypingFrame(fctx, sess, f)
	case "call.invite", "call.accept", "call.decline", "call.cancel", "call.end":
		s.handleCallFrame(fctx, conn, sess, f)
	default:
		// "subscribe" and any unknown frames are ignored (fan-out is implicit).
	}
}

// handleSignalingFrame validates + routes one rtc.* frame.
//
//   - Rate-limit at MaxRatePerSec; reply with rtc.rate_limited if exceeded.
//   - Validate toUserId (uuid + not self).
//   - Forward via signal.Dispatcher; on unreachable, reply rtc.peer.unreachable.
//
// Cross-org sends are guarded inside the Dispatcher via the org claim.
func (s *Server) handleSignalingFrame(ctx context.Context, conn *hub.Conn, sess *session, f *clientFrame) {
	if s.signal == nil {
		return
	}
	if !sess.rtcRate.Allow(time.Now()) {
		if raw, err := signal.RateLimitedFrame(int(signal.RateWindow / time.Millisecond)); err == nil {
			select {
			case conn.Send <- raw:
			default:
				conn.Close()
			}
		}
		return
	}
	if f.ToUserID == "" || f.ToUserID == sess.claims.Load().UserID {
		// Bad target or self-send. Quietly drop.
		return
	}
	if !f.relayFieldsOK() {
		return
	}
	frame := signal.Frame{
		Type:                 f.Type,
		OfferID:              f.OfferID,
		SDP:                  f.SDP,
		Candidate:            f.Candidate,
		Reason:               f.Reason,
		ResumeFromChunkIndex: f.ResumeFromChunkIndex,
	}
	delivered := s.signal.Forward(ctx, sess.claims.Load().OrgID, sess.claims.Load().UserID, f.ToUserID, frame)
	if !delivered {
		if raw, err := signal.UnreachableFrame(f.OfferID, "offline"); err == nil {
			select {
			case conn.Send <- raw:
			default:
				conn.Close()
			}
		}
	}
}

// handleTypingFrame relays an ephemeral 1:1 typing hint to the peer. Unlike
// rtc.*, it is best-effort: a hint to an offline / cross-org peer is silently
// dropped (no peer.unreachable echo), and an over-budget connection is simply
// ignored (typing is debounced, so it should never approach the rate cap).
func (s *Server) handleTypingFrame(ctx context.Context, sess *session, f *clientFrame) {
	if s.signal == nil {
		return
	}
	if !sess.rtcRate.Allow(time.Now()) {
		return
	}
	if f.ToUserID == "" || f.ToUserID == sess.claims.Load().UserID {
		return
	}
	if f.State != "start" && f.State != "stop" {
		return
	}
	if !f.relayFieldsOK() {
		return
	}
	_ = s.signal.Forward(ctx, sess.claims.Load().OrgID, sess.claims.Load().UserID, f.ToUserID, signal.Frame{
		Type:           "typing",
		ConversationID: f.ConversationID,
		State:          f.State,
	})
}

// callFrameFor builds the frame forwarded to the peer. Only the discriminant,
// callId and media are copied off the client frame; the caller's NAME comes
// from the verified JWT claims (clientFrame has no fromName field), so a peer
// can never ring someone under a borrowed name. The callee needs it because the
// ring screen has no other way to say who is calling.
func callFrameFor(sess *session, f *clientFrame) signal.Frame {
	return signal.Frame{
		Type:     f.Type,
		CallID:   f.CallID,
		Media:    f.Media,
		FromName: sess.claims.Load().Username,
	}
}

// handleCallFrame relays a 1:1 call lifecycle frame (invite/accept/decline/
// cancel/end) to the peer over the same signaling path as rtc.*. The media SDP
// and ICE candidates ride the existing rtc.offer/answer/ice frames (offerId ==
// callId). Only a call.invite to an offline / cross-org / blocked peer echoes
// back a peer.unreachable (reusing the rtc frame with offerId == callId) so
// the caller stops ringing; the rest are best-effort.
//
// call.invite alone also runs the block check (P0-A): a caller who has
// blocked, or been blocked by, the target must never have their ring
// forwarded. accept/decline/cancel/end need no check of their own — they only
// exist in response to an invite that already had to pass this gate, and the
// high-frequency rtc.offer/answer/ice frames that carry the actual media
// negotiation are deliberately left out of scope (see
// signal.Dispatcher.CallInviteAllowed's doc comment for why a per-frame check
// there would be too expensive).
func (s *Server) handleCallFrame(ctx context.Context, conn *hub.Conn, sess *session, f *clientFrame) {
	if s.signal == nil {
		return
	}
	if !sess.rtcRate.Allow(time.Now()) {
		return
	}
	if f.ToUserID == "" || f.ToUserID == sess.claims.Load().UserID || f.CallID == "" {
		return
	}
	if !f.relayFieldsOK() {
		return
	}

	if f.Type == "call.invite" {
		allowed, err := s.signal.CallInviteAllowed(ctx, sess.claims.Load().OrgID, sess.claims.Load().UserID, f.ToUserID)
		if err != nil {
			s.log.Warn("call block check failed", "from", sess.claims.Load().UserID, "to", f.ToUserID, "err", err)
		}
		if err != nil || !allowed {
			// Same "offline" reason a genuinely unreachable peer gets below —
			// a blocked caller must learn nothing from this failure beyond
			// "the call did not go through."
			if raw, uerr := signal.UnreachableFrame(f.CallID, "offline"); uerr == nil {
				select {
				case conn.Send <- raw:
				default:
					conn.Close()
				}
			}
			return
		}
	}

	delivered := s.signal.Forward(ctx, sess.claims.Load().OrgID, sess.claims.Load().UserID, f.ToUserID, callFrameFor(sess, f))
	if !delivered && f.Type == "call.invite" {
		if raw, err := signal.UnreachableFrame(f.CallID, "offline"); err == nil {
			select {
			case conn.Send <- raw:
			default:
				conn.Close()
			}
		}
	}

	// call.invite already reaches every device the CALLEE has open (Forward
	// targets toUserId, and Fanout delivers to all of that user's sockets) —
	// that is why the same ring shows up on web and desktop at once. But
	// call.accept/call.decline are addressed to the PEER only, so a second
	// device belonging to the user who just acted on the ring never heard
	// about it: it kept ringing the full RING_TIMEOUT_MS and then recorded
	// (or showed) a missed call that was, in fact, answered or declined
	// elsewhere. Tell the acting user's OWN other sessions what happened so
	// they can drop the ring immediately, with no missed-call fallout.
	if f.Type == "call.accept" || f.Type == "call.decline" {
		s.signal.EchoToSelf(ctx, sess.claims.Load().UserID, signal.Frame{
			Type:   "call.resolved",
			CallID: f.CallID,
			Reason: f.Type,
		})
	}
}
