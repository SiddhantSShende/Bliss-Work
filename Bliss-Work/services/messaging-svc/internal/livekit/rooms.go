package livekit

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"strings"
	"time"
)

// Room administration on the SFU.
//
// ── Why this exists ─────────────────────────────────────────────────────────
// Ending a call used to be a database fact and nothing more: the row went to
// ENDED and a call.ended event went out, but the SFU was never told. Everyone
// stayed connected to the room — cameras on, microphones live, media still
// flowing — because nothing had actually closed it. The organiser "ended" a
// meeting that carried on without them.
//
// Deleting the room server-side is what makes ending AUTHORITATIVE. It does not
// depend on every client receiving the event, honouring it, or even still being
// on a network: participants are disconnected by the SFU itself. Clients still
// react to call.ended so the UI closes promptly, but that is now the fast path
// rather than the only one.
//
// Lives on Minter because Minter already holds the API credentials and the URL;
// a second type would be a second lot of construction plumbing for one method.

// Bounds what ending a call can add to the request. Deliberately short: the
// call is already ended in the database by the time this runs, so a slow SFU
// must not hold the response open.
const roomAPITimeout = 5 * time.Second

var roomAPIClient = &http.Client{Timeout: roomAPITimeout}

// DeleteRoom disconnects every participant and removes the room from the SFU.
//
// Idempotent by LiveKit's own contract — deleting a room that does not exist
// (nobody ever joined, or it was already cleaned up) succeeds — so callers can
// run it unconditionally when a call ends.
func (m *Minter) DeleteRoom(ctx context.Context, room string) error {
	if !m.Configured() {
		return ErrNotConfigured
	}
	if strings.TrimSpace(room) == "" {
		return fmt.Errorf("livekit: DeleteRoom: empty room name")
	}

	tok, err := m.roomManagementToken()
	if err != nil {
		return err
	}
	payload, err := json.Marshal(map[string]string{"room": room})
	if err != nil {
		return err
	}

	base := m.apiURL
	if base == "" {
		base = httpBase(m.url)
	}
	if base == "" {
		return ErrNotConfigured
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost,
		strings.TrimSuffix(base, "/")+"/twirp/livekit.RoomService/DeleteRoom",
		bytes.NewReader(payload))
	if err != nil {
		return err
	}
	req.Header.Set("content-type", "application/json")
	req.Header.Set("authorization", "Bearer "+tok)

	resp, err := roomAPIClient.Do(req)
	if err != nil {
		return fmt.Errorf("livekit: DeleteRoom: %w", err)
	}
	defer resp.Body.Close()
	// Bounded: an error body from a misconfigured proxy can be a whole HTML
	// page, and none of it belongs in a log line.
	raw, _ := io.ReadAll(io.LimitReader(resp.Body, 64<<10))
	if resp.StatusCode != http.StatusOK {
		return fmt.Errorf("livekit: DeleteRoom: %s: %s",
			resp.Status, strings.TrimSpace(string(raw)))
	}
	return nil
}

// RoomParticipant is one connection the SFU reports in a room.
type RoomParticipant struct {
	// Identity is the BlissWork user id (see Grant.Identity).
	Identity string
	// SID is LiveKit's handle for THIS connection.
	SID string
	// State is LiveKit's own: JOINING, JOINED, ACTIVE or DISCONNECTED.
	State string
}

// Connected reports whether the SFU still counts this connection as in the
// room. Deliberately generous: only an explicit DISCONNECTED is "gone", because
// the reconciler's whole job is to avoid mistaking a connection that is still
// forming (JOINING/JOINED) for an absent one.
func (p RoomParticipant) Connected() bool {
	return p.Identity != "" &&
		(strings.EqualFold(p.State, "JOINING") ||
			strings.EqualFold(p.State, "JOINED") ||
			strings.EqualFold(p.State, "ACTIVE"))
}

func (p RoomParticipant) KnownState() bool {
	return strings.EqualFold(p.State, "JOINING") ||
		strings.EqualFold(p.State, "JOINED") ||
		strings.EqualFold(p.State, "ACTIVE") ||
		strings.EqualFold(p.State, "DISCONNECTED")
}

// ListParticipants asks the SFU who is in a room right now.
//
// ── A different grant from DeleteRoom ────────────────────────────────────────
// DeleteRoom is authorised by the service-wide `roomCreate` grant (see
// roomManagementToken). ListParticipants is not: this server answers it to
// `roomAdmin` scoped to ONE room, and refuses `roomCreate` alone (verified
// against livekit-server v1.13.5: roomCreate → 401, roomAdmin+room → 200,
// roomAdmin without a room → 401). The room-scoped grant is also the narrower
// one, so the token minted here can read this one call's roster and do nothing
// else — it cannot list other rooms, create or delete any.
//
// An unknown room is NOT an error: the SFU answers 200 with no participants,
// which is exactly the truth for a call nobody is connected to.
//
// Any error — transport, status, malformed body — is returned as an error and
// must be read by the caller as "unknown", never as "nobody is here".
func (m *Minter) ListParticipants(ctx context.Context, room string) ([]RoomParticipant, error) {
	if !m.Configured() {
		return nil, ErrNotConfigured
	}
	if strings.TrimSpace(room) == "" {
		return nil, fmt.Errorf("livekit: ListParticipants: empty room name")
	}
	exp := time.Now().UTC().Add(roomAPITimeout + time.Minute)
	tok, err := signVideoJWT(m.apiKey, m.apiSecret, m.apiKey, exp, map[string]any{
		"video": map[string]any{"roomAdmin": true, "room": room},
	})
	if err != nil {
		return nil, err
	}
	payload, err := json.Marshal(map[string]string{"room": room})
	if err != nil {
		return nil, err
	}
	base := m.apiURL
	if base == "" {
		base = httpBase(m.url)
	}
	if base == "" {
		return nil, ErrNotConfigured
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost,
		strings.TrimSuffix(base, "/")+"/twirp/livekit.RoomService/ListParticipants",
		bytes.NewReader(payload))
	if err != nil {
		return nil, err
	}
	req.Header.Set("content-type", "application/json")
	req.Header.Set("authorization", "Bearer "+tok)

	resp, err := roomAPIClient.Do(req)
	if err != nil {
		return nil, fmt.Errorf("livekit: ListParticipants: %w", err)
	}
	defer resp.Body.Close()
	raw, _ := io.ReadAll(io.LimitReader(resp.Body, 1<<20))
	if resp.StatusCode != http.StatusOK {
		return nil, fmt.Errorf("livekit: ListParticipants: %s: %s",
			resp.Status, strings.TrimSpace(string(raw[:min(len(raw), 512)])))
	}
	var body struct {
		Participants []struct {
			Identity string `json:"identity"`
			SID      string `json:"sid"`
			// protojson emits the enum NAME; a sender configured for numbers
			// emits an integer — json.Number-free handling: accept either.
			State json.RawMessage `json:"state"`
		} `json:"participants"`
	}
	if err := json.Unmarshal(raw, &body); err != nil {
		return nil, fmt.Errorf("livekit: ListParticipants: body: %w", err)
	}
	out := make([]RoomParticipant, 0, len(body.Participants))
	for _, p := range body.Participants {
		participant := RoomParticipant{Identity: p.Identity, SID: p.SID, State: participantState(p.State)}
		if !participant.KnownState() {
			return nil, fmt.Errorf("livekit: ListParticipants: unknown participant state %q", participant.State)
		}
		out = append(out, participant)
	}
	return out, nil
}

// participantState normalises LiveKit's ParticipantInfo.State, which arrives as
// an enum name ("ACTIVE") or, from a numeric sender, an integer (3 = DISCONNECTED).
func participantState(raw json.RawMessage) string {
	var name string
	if err := json.Unmarshal(raw, &name); err == nil {
		return strings.ToUpper(name)
	}
	var n int
	if err := json.Unmarshal(raw, &n); err == nil {
		switch n {
		case 0:
			return "JOINING"
		case 1:
			return "JOINED"
		case 2:
			return "ACTIVE"
		case 3:
			return "DISCONNECTED"
		}
	}
	return ""
}

// roomManagementToken mints the credential the Twirp RoomService API requires.
//
// ── roomCreate, not roomAdmin — these are not the same grant ────────────────
// `roomAdmin` (used in token.go's Mint, correctly) governs what a PARTICIPANT
// may do once connected to a room over the realtime signaling connection —
// mute or remove others, end the room from inside it. `DeleteRoom` is a
// different thing entirely: a server-to-server call to LiveKit's Twirp
// RoomService HTTP API, which authorizes purely on `roomCreate` (the same
// grant that gates CreateRoom/ListRooms) and does not recognise `roomAdmin`
// at all. A token minted with `roomAdmin: true` here is REJECTED — verified
// against a live deployment as a 401 "permissions denied", not merely
// undertested.
//
// `roomCreate` is, by LiveKit's own design, a service-wide grant — there is
// no room-scoped variant of "may call RoomService". Including a `room` claim
// alongside it does not narrow it; it would only misstate what the token can
// actually do. The mitigation available here is the one already in place:
// a lifetime of barely longer than the single request that uses it.
func (m *Minter) roomManagementToken() (string, error) {
	exp := time.Now().UTC().Add(roomAPITimeout + time.Minute)
	return signVideoJWT(m.apiKey, m.apiSecret, m.apiKey, exp, map[string]any{
		"video": map[string]any{"roomCreate": true},
	})
}

// ── Room lifecycle, as the SFU reports it ────────────────────────────────────

// Room webhook events this service acts on. LiveKit sends several more
// (room_started, track_published…) and they are read as "nothing to do"
// rather than errors — the route answers 200 to everything it can
// authenticate, because a non-2xx makes the SFU retry an event we will ignore
// again.
const (
	// EventParticipantJoined fires when a NEW SFU connection is established —
	// including a reconnect, which gets its own fresh participant SID even
	// though the identity is unchanged. Read purely to record which session is
	// now current for that identity (see call_participants.session_id, 0030),
	// so a stale EventParticipantLeft for a superseded connection can be told
	// apart from a real departure.
	EventParticipantJoined = "participant_joined"
	// EventParticipantLeft fires when the SFU loses a participant, whether they
	// disconnected politely or their client simply stopped answering. The
	// second is the case this whole path exists for: it is the only signal
	// there is when a browser is closed, a laptop sleeps, or a network drops.
	EventParticipantLeft = "participant_left"
	// EventRoomFinished fires when the last participant leaves and the SFU
	// tears the room down.
	EventRoomFinished = "room_finished"
)

// RoomEvent is what a room-lifecycle webhook said, reduced to the facts this
// service uses.
type RoomEvent struct {
	// Event is one of the constants above, or "" for an event to ignore.
	Event string
	// Room is the room name, which IS the call id — see Grant.Room. Empty on an
	// event that named no room.
	Room string
	// Identity is the participant's identity, which IS the BlissWork user id.
	// Set on participant events only.
	Identity string
	// SID is LiveKit's own handle for THIS connection — unique per connect,
	// even for a reconnect of the same identity. Set on participant events
	// only. See call_participants.session_id (0030) for why this exists: an
	// identity-keyed roster row cannot otherwise tell "this session left" from
	// "a DIFFERENT, newer session for the same person left".
	SID string
	// At is when the SFU says the event happened (the webhook's `createdAt`),
	// or the zero time when the sender gave none. Webhook delivery is
	// at-least-once and unordered, so this — not the arrival time — is what
	// tells a stale join from a current one (store.MarkJoinedFromSFUAt).
	At time.Time
}

// roomWebhookBody is the subset of LiveKit's WebhookEvent this reads.
//
// Both spellings of each nested object are accepted for the same reason
// egress.go accepts both: protojson emits camelCase, and a sender configured to
// emit proto names emits snake_case. Reading only one of them compiles, passes
// a hand-written test, and then silently ignores every real webhook.
type roomWebhookBody struct {
	Event string `json:"event"`
	// CreatedAt is unix SECONDS, which protojson emits as a quoted int64 and a
	// hand-rolled sender may emit as a bare number — json.Number takes both.
	CreatedAt   json.Number      `json:"createdAt"`
	CreatedAt2  json.Number      `json:"created_at"`
	Room        *roomInfo        `json:"room"`
	Participant *participantInfo `json:"participant"`
}

type roomInfo struct {
	Name string `json:"name"`
}

type participantInfo struct {
	Identity string `json:"identity"`
	// SID is a single proto word, so protojson emits the same spelling either
	// way — unlike the multi-word fields elsewhere in this file, one tag covers
	// both senders.
	SID string `json:"sid"`
}

// ParseRoomWebhook authenticates a LiveKit webhook and extracts what it says
// about a room or one of its participants.
//
// Lives on Minter rather than Recorder because it must work on a deployment
// with no recording at all: an SFU is configured whenever calling is on, egress
// only when RECORDINGS_ENABLED is. Reading room events off the Recorder would
// have made "who is still in this call" depend on whether calls are recorded.
//
// An event this service does not act on returns a zero RoomEvent and no error,
// so the caller can treat "not for me" and "malformed" differently — only the
// second is worth logging.
func (m *Minter) ParseRoomWebhook(authHeader string, body []byte) (*RoomEvent, error) {
	if !m.Configured() {
		return nil, ErrNotConfigured
	}
	if err := verifyWebhook(m.apiKey, m.apiSecret, authHeader, body); err != nil {
		return nil, err
	}

	var wb roomWebhookBody
	if err := json.Unmarshal(body, &wb); err != nil {
		return nil, fmt.Errorf("livekit: webhook body: %w", err)
	}
	if wb.Event != EventParticipantJoined && wb.Event != EventParticipantLeft && wb.Event != EventRoomFinished {
		return &RoomEvent{}, nil
	}
	ev := &RoomEvent{Event: wb.Event}
	for _, n := range []json.Number{wb.CreatedAt, wb.CreatedAt2} {
		if secs, perr := n.Int64(); perr == nil && secs > 0 {
			ev.At = time.Unix(secs, 0).UTC()
			break
		}
	}
	if wb.Room != nil {
		ev.Room = wb.Room.Name
	}
	if wb.Participant != nil {
		ev.Identity = wb.Participant.Identity
		ev.SID = wb.Participant.SID
	}
	isParticipantEvent := ev.Event == EventParticipantJoined || ev.Event == EventParticipantLeft
	// A room event with no room names nothing to act on. Reported as an ignored
	// event rather than an error: it is the SFU being odd, not an attack, and
	// there is nothing to retry.
	if ev.Room == "" || (isParticipantEvent && ev.Identity == "") {
		return &RoomEvent{}, nil
	}
	return ev, nil
}
