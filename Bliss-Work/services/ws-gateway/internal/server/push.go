package server

import (
	"bytes"
	"encoding/json"
	"errors"
	"io"
	"net/http"

	"github.com/task-board/shared-internalauth"
	wsmetrics "github.com/task-board/ws-gateway/internal/metrics"
	"github.com/task-board/ws-gateway/internal/push"
)

// handlePush receives fan-out deliveries addressed to sockets on THIS node.
//
// The receiving half of routed delivery. Where the Kafka consumer computes
// recipients for the whole platform and discards the ones it does not hold,
// this is handed only the users it does hold — so the work it does is the work
// that was needed.
//
// ── What this endpoint is trusted to do, and what it is not ──────────────────
// It fans a payload out to a named user's sockets, verbatim. It does NOT parse
// the payload, decide who should receive it, or check that the caller is
// entitled to reach that user — all of that was settled by the delivery service
// reading a recipient list the producers computed. The shared secret is the
// whole authorization, which is the same trust model the delivery-ack path
// already uses in the other direction.
//
// Authentication has two factors. WS_GATEWAY_INTERNAL_TOKEN says "an internal
// caller"; a short-lived Ed25519-signed credential (X-Internal-Push-JWT, see
// internal/push/svcjwt.go) says WHICH caller, for THIS request body, once. The
// route must never be exposed off the internal network and is deliberately not
// part of the CORS-allowed browser surface.
//
// With no verify key configured the endpoint accepts nothing, unless
// WS_GATEWAY_PUSH_ALLOW_LEGACY_AUTH re-enables the old shared-token +
// self-asserted-header form for roles that have no key. A single-gateway
// deployment has no legitimate callers at all and needs neither.
//
// ── Authorization beyond authentication ──────────────────────────────────────
// Two roles exist: delivery-svc posts addressed `Deliveries` of fan-out events,
// and every other gateway node posts a `Broadcast` of presence/signalling
// frames (see authorizePushBatch). Each may send only its own shape and its own
// event vocabulary, in bounded batches, and only to sockets held by this node.
//
// ── What this does NOT fix ────────────────────────────────────────────────────
// Whether a caller is entitled to reach a particular user is still decided
// upstream (router.Route's RecipientsOf for delivery-svc, presence/signal
// lookups for a gateway peer): the gateway has no org/tenant membership data of
// its own. A holder of a role's private key can therefore still address any user
// connected to this node with that role's event types. That residual risk is
// confined to the signing keys, which only the two legitimate processes hold.
func (s *Server) handlePush(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
		return
	}
	// Constant-time compare (shared internalauth package, so every service's
	// /internal/* check is byte-for-byte the same comparison): this is a
	// secret equality check on a request path, and a length-independent
	// early return would leak the token a byte at a time to anyone who can
	// measure it.
	got := r.Header.Get(push.TokenHeader)
	if !internalauth.Matches(got, s.cfg.WSGatewayInternalToken) {
		pushRejected(w, "unauthorized", http.StatusUnauthorized)
		return
	}

	// The body is read before identity is decided: the signed credential is
	// bound to its exact bytes.
	body, err := io.ReadAll(http.MaxBytesReader(w, r.Body, push.MaxBodyBytes))
	if err != nil {
		http.Error(w, "invalid body", http.StatusBadRequest)
		return
	}
	caller, ok := s.authenticatePush(w, r, body)
	if !ok {
		return
	}

	var batch push.Batch
	if err := json.Unmarshal(body, &batch); err != nil {
		http.Error(w, "invalid body", http.StatusBadRequest)
		return
	}
	if result, status := authorizePushBatch(caller, batch); status != 0 {
		pushRejected(w, result, status)
		return
	}

	var res push.Result
	// Fanout is non-blocking and sheds a socket whose buffer is full, so a slow
	// client cannot make this request hang — the same property that lets the
	// Kafka consumer share one goroutine across every recipient.
	deliver := func(userID string, payload []byte) {
		if s.hub.Fanout(userID, payload) {
			res.Accepted++
			wsmetrics.PushReceivedTotal.WithLabelValues("delivered").Inc()
			return
		}
		// The user disconnected between the sender reading the routing table
		// and this landing. Ordinary rather than an error: for fan-out the
		// event is in their replay outbox, and signalling and presence are
		// both best-effort by design.
		res.Missing++
		wsmetrics.PushReceivedTotal.WithLabelValues("missing").Inc()
	}

	for _, d := range batch.Deliveries {
		if d.UserID == "" || !hasPayload(d.Payload) {
			continue
		}
		deliver(d.UserID, d.Payload)
	}

	// One payload, many recipients — the presence shape. Handled alongside
	// Deliveries rather than instead of them: a batch carrying both is a caller
	// bug worth tolerating, not worth dropping deliveries over.
	if b := batch.Broadcast; b != nil && hasPayload(b.Payload) {
		for _, uid := range b.UserIDs {
			if uid == "" {
				continue
			}
			deliver(uid, b.Payload)
		}
	}

	w.Header().Set("Content-Type", "application/json")
	_ = json.NewEncoder(w).Encode(res)
}

// authenticatePush decides who the caller is, writing the rejection itself
// when it cannot.
//
// A request that carries push.PushJWTHeader is judged on that credential alone:
// it must verify against a configured role key, match the body, and not have
// been seen before, or it is rejected outright. Falling back to the header once
// an invalid signed credential has been offered would let a caller probe for
// whichever check is weaker.
//
// A request with no signed credential is accepted only when the operator has
// set WS_GATEWAY_PUSH_ALLOW_LEGACY_AUTH, and then only for a role that has no
// verify key configured. Once a role has a key, the unsigned form is refused for
// it, so holding the shared token is never enough to impersonate a role that
// has been migrated. X-Internal-Caller is logged as a cross-check against the
// verified signer but is never the source of truth.
func (s *Server) authenticatePush(w http.ResponseWriter, r *http.Request, body []byte) (string, bool) {
	jwtStr := r.Header.Get(push.PushJWTHeader)
	if jwtStr == "" {
		return s.authenticateLegacyPush(w, r)
	}
	claims, err := push.VerifyPushJWT(jwtStr, s.pushVerifyKeys, body)
	if err == nil {
		err = s.pushReplay.Admit(claims.ID, claims.Expires)
	}
	if err != nil {
		result := "unauthorized"
		switch {
		case errors.Is(err, push.ErrReplayed):
			result = "replayed"
		case errors.Is(err, push.ErrReplayGuardFull):
			result = "replay_guard_full"
		}
		if s.log != nil {
			// Never logs the token itself — only that verification failed.
			s.log.Warn("push: signed caller identity rejected", "err", err)
		}
		pushRejected(w, result, http.StatusUnauthorized)
		return "", false
	}
	if claimed := r.Header.Get(push.CallerHeader); claimed != "" && claimed != claims.Role && s.log != nil {
		s.log.Warn("push: X-Internal-Caller does not match verified signer; verified identity used", "claimed", claimed, "verified", claims.Role)
	}
	return claims.Role, true
}

func (s *Server) authenticateLegacyPush(w http.ResponseWriter, r *http.Request) (string, bool) {
	caller := r.Header.Get(push.CallerHeader)
	_, hasKey := s.pushVerifyKeys[caller]
	switch {
	case !s.cfg.PushAllowLegacy:
		pushRejected(w, "legacy_rejected", http.StatusUnauthorized)
	case hasKey:
		// This role is provisioned for signing; an unsigned request claiming it
		// is a downgrade attempt, not a straggler.
		pushRejected(w, "downgrade_rejected", http.StatusUnauthorized)
	case caller != push.CallerDeliverySvc && caller != push.CallerGatewayPeer:
		// Missing, misspelled, or a role that does not exist. An authenticated
		// but unidentified caller is rejected rather than defaulted into a role.
		pushRejected(w, "unauthorized", http.StatusUnauthorized)
	default:
		wsmetrics.PushReceivedTotal.WithLabelValues("legacy_header_path").Inc()
		return caller, true
	}
	return "", false
}

// peerFrameTypes are the event types a gateway peer relays on behalf of its
// own sockets: presence transitions and the client-originated signalling frames
// the dispatcher forwards (see conn.go's frame switch). They are the entire
// vocabulary of the Broadcast shape.
var peerFrameTypes = map[string]bool{
	"presence.online": true, "presence.offline": true, "presence.snapshot": true,
	"rtc.offer": true, "rtc.answer": true, "rtc.ice": true, "rtc.cancel": true,
	"typing":      true,
	"call.invite": true, "call.accept": true, "call.decline": true, "call.cancel": true, "call.end": true,
	"call.resolved": true,
}

// payloadType returns the event type of a push payload, "" if it has none.
func payloadType(p json.RawMessage) string {
	var head struct {
		Type string `json:"type"`
	}
	if json.Unmarshal(p, &head) != nil {
		return ""
	}
	return head.Type
}

// authorizePushBatch applies what this endpoint can know about a verified
// caller: which batch shape and which event types its role may send, and how
// much it may send at once. It returns a metrics result and HTTP status when
// the batch is refused, and status 0 when it is allowed.
//
// What it cannot know is whether the caller is entitled to reach a named
// recipient: the gateway holds no membership data. Recipient selection stays
// the sender's responsibility; here a role can only reach users connected to
// this node (hub.Fanout), only with event types its role legitimately emits,
// and only in bounded numbers.
func authorizePushBatch(caller string, batch push.Batch) (string, int) {
	recipients := len(batch.Deliveries)
	if batch.Broadcast != nil {
		recipients += len(batch.Broadcast.UserIDs)
	}
	if recipients > push.MaxBatchRecipients {
		return "too_large", http.StatusRequestEntityTooLarge
	}
	if len(batch.Deliveries) > 0 && caller != push.CallerDeliverySvc {
		return "forbidden", http.StatusForbidden
	}
	if batch.Broadcast != nil && hasPayload(batch.Broadcast.Payload) && caller != push.CallerGatewayPeer {
		return "forbidden", http.StatusForbidden
	}
	for _, d := range batch.Deliveries {
		// A fan-out event is anything the contract produces EXCEPT the peer
		// vocabulary: delivery-svc must not be able to forge presence or a call
		// signalling frame that appears to come from another user.
		if t := payloadType(d.Payload); hasPayload(d.Payload) && (t == "" || peerFrameTypes[t]) {
			return "forbidden_type", http.StatusForbidden
		}
	}
	if b := batch.Broadcast; b != nil && hasPayload(b.Payload) && !peerFrameTypes[payloadType(b.Payload)] {
		return "forbidden_type", http.StatusForbidden
	}
	return "", 0
}

func pushRejected(w http.ResponseWriter, result string, status int) {
	wsmetrics.PushReceivedTotal.WithLabelValues(result).Inc()
	http.Error(w, http.StatusText(status), status)
}

// hasPayload reports whether a delivery carries an actual event.
//
// The JSON null check is not defensive padding. A Delivery built with no
// Payload marshals its nil json.RawMessage as the literal `null`, which decodes
// back into a FOUR-BYTE slice rather than an empty one — so a length check
// alone passes it, and the gateway forwards `null` to the socket as a frame no
// client can parse. Absent and null are the same thing here and both are
// skipped.
func hasPayload(p json.RawMessage) bool {
	trimmed := bytes.TrimSpace(p)
	return len(trimmed) > 0 && !bytes.Equal(trimmed, []byte("null"))
}
