package server

import (
	"bytes"
	"crypto/ed25519"
	"encoding/json"
	"fmt"
	"net/http"
	"net/http/httptest"
	"testing"
	"time"

	"github.com/lestrrat-go/jwx/v2/jwa"
	"github.com/lestrrat-go/jwx/v2/jwt"

	"github.com/task-board/ws-gateway/internal/hub"
	"github.com/task-board/ws-gateway/internal/push"
)

// These tests cover /internal/push in its default, secure configuration: no
// legacy opt-in, signed credentials bound to the request body, single use, and
// role-scoped event vocabulary.

const hardeningToken = "supersecret"

type pushKeys struct {
	deliveryPriv ed25519.PrivateKey
	peerPriv     ed25519.PrivateKey
	server       *Server
}

func newHardenedServer(t *testing.T) pushKeys {
	t.Helper()
	dPub, dPriv := genTestKeypair(t)
	pPub, pPriv := genTestKeypair(t)
	s := signedPushTestServer(hardeningToken, map[string]ed25519.PublicKey{
		push.CallerDeliverySvc: dPub,
		push.CallerGatewayPeer: pPub,
	})
	return pushKeys{deliveryPriv: dPriv, peerPriv: pPriv, server: s}
}

func batchJSON(t *testing.T, b push.Batch) []byte {
	t.Helper()
	out, err := json.Marshal(b)
	if err != nil {
		t.Fatalf("marshal: %v", err)
	}
	return out
}

func signedPush(t *testing.T, s *Server, role string, priv ed25519.PrivateKey, body []byte) *httptest.ResponseRecorder {
	t.Helper()
	return doSignedPush(t, s, hardeningToken, role, mustSignedToken(t, role, priv, body), body)
}

func TestHardenedPush_UnsignedRequestRejectedByDefault(t *testing.T) {
	// Valid shared token, valid-looking role header, no signed credential: the
	// exact request the audit showed prod would accept.
	s := signedPushTestServer(hardeningToken, nil)
	for _, role := range []string{push.CallerDeliverySvc, push.CallerGatewayPeer} {
		rec := doSignedPush(t, s, hardeningToken, role, "", broadcastBody(t))
		if rec.Code != http.StatusUnauthorized {
			t.Fatalf("unsigned %s push with no legacy opt-in: got %d, want 401", role, rec.Code)
		}
	}
}

func TestHardenedPush_MissingConfigurationFailsClosed(t *testing.T) {
	// No verify keys at all (the single-gateway production shape): a signed
	// token cannot be verified, so nothing is accepted.
	_, priv := genTestKeypair(t)
	s := signedPushTestServer(hardeningToken, nil)
	body := deliveriesBody(t)
	rec := doSignedPush(t, s, hardeningToken, "", mustSignedToken(t, push.CallerDeliverySvc, priv, body), body)
	if rec.Code != http.StatusUnauthorized {
		t.Fatalf("got %d, want 401", rec.Code)
	}
	// And an unconfigured shared token rejects even a perfectly signed request.
	k := newHardenedServer(t)
	k.server.cfg.WSGatewayInternalToken = ""
	rec = doSignedPush(t, k.server, "", "", mustSignedToken(t, push.CallerDeliverySvc, k.deliveryPriv, body), body)
	if rec.Code != http.StatusUnauthorized {
		t.Fatalf("empty server secret: got %d, want 401", rec.Code)
	}
}

func TestHardenedPush_WrongSharedTokenRejectedEvenWhenSigned(t *testing.T) {
	k := newHardenedServer(t)
	body := batchJSON(t, push.Batch{Deliveries: []push.Delivery{{UserID: "u1", Payload: json.RawMessage(`{"type":"message.created"}`)}}})
	tok := mustSignedToken(t, push.CallerDeliverySvc, k.deliveryPriv, body)
	rec := doSignedPush(t, k.server, "wrong", "", tok, body)
	if rec.Code != http.StatusUnauthorized {
		t.Fatalf("got %d, want 401", rec.Code)
	}
}

func TestHardenedPush_TokenIsBoundToItsBody(t *testing.T) {
	k := newHardenedServer(t)
	signedFor := batchJSON(t, push.Batch{Deliveries: []push.Delivery{{UserID: "alice", Payload: json.RawMessage(`{"type":"message.created"}`)}}})
	tampered := batchJSON(t, push.Batch{Deliveries: []push.Delivery{{UserID: "victim", Payload: json.RawMessage(`{"type":"message.created"}`)}}})
	tok := mustSignedToken(t, push.CallerDeliverySvc, k.deliveryPriv, signedFor)

	rec := doSignedPush(t, k.server, hardeningToken, "", tok, tampered)
	if rec.Code != http.StatusUnauthorized {
		t.Fatalf("token reused for a different recipient list: got %d, want 401", rec.Code)
	}
}

func TestHardenedPush_TokenIsSingleUse(t *testing.T) {
	k := newHardenedServer(t)
	body := batchJSON(t, push.Batch{Deliveries: []push.Delivery{{UserID: "u1", Payload: json.RawMessage(`{"type":"message.created"}`)}}})
	tok := mustSignedToken(t, push.CallerDeliverySvc, k.deliveryPriv, body)

	if rec := doSignedPush(t, k.server, hardeningToken, "", tok, body); rec.Code != http.StatusOK {
		t.Fatalf("first use: got %d, want 200", rec.Code)
	}
	if rec := doSignedPush(t, k.server, hardeningToken, "", tok, body); rec.Code != http.StatusUnauthorized {
		t.Fatalf("replayed token: got %d, want 401", rec.Code)
	}
}

func TestHardenedPush_ForgedSubjectAndOverlongLifetimeRejected(t *testing.T) {
	k := newHardenedServer(t)
	body := batchJSON(t, push.Batch{Deliveries: []push.Delivery{{UserID: "u1", Payload: json.RawMessage(`{"type":"message.created"}`)}}})
	sign := func(sub string, ttl time.Duration) string {
		tok, err := jwt.NewBuilder().
			Issuer("ws-gateway").
			Audience([]string{"ws-gateway-internal-push"}).
			Subject(sub).
			JwtID(fmt.Sprintf("%s-%d", sub, ttl)).
			IssuedAt(time.Now()).
			Expiration(time.Now().Add(ttl)).
			Claim("bh", push.BodyHash(body)).
			Build()
		if err != nil {
			t.Fatalf("build: %v", err)
		}
		signed, err := jwt.Sign(tok, jwt.WithKey(jwa.EdDSA, k.deliveryPriv))
		if err != nil {
			t.Fatalf("sign: %v", err)
		}
		return string(signed)
	}
	if rec := doSignedPush(t, k.server, hardeningToken, "", sign(push.CallerGatewayPeer, 30*time.Second), body); rec.Code != http.StatusUnauthorized {
		t.Fatalf("forged subject: got %d, want 401", rec.Code)
	}
	if rec := doSignedPush(t, k.server, hardeningToken, "", sign(push.CallerDeliverySvc, time.Hour), body); rec.Code != http.StatusUnauthorized {
		t.Fatalf("long-lived token: got %d, want 401", rec.Code)
	}
	if rec := doSignedPush(t, k.server, hardeningToken, "", sign(push.CallerDeliverySvc, 30*time.Second), body); rec.Code != http.StatusOK {
		t.Fatalf("control token: got %d, want 200", rec.Code)
	}
}

func TestHardenedPush_LegacyOptInCannotDowngradeAProvisionedRole(t *testing.T) {
	k := newHardenedServer(t)
	k.server.cfg.PushAllowLegacy = true
	// Both roles have keys: the unsigned form is refused for them even though
	// the operator enabled legacy for roles that lack one.
	rec := doSignedPush(t, k.server, hardeningToken, push.CallerDeliverySvc, "", deliveriesBody(t))
	if rec.Code != http.StatusUnauthorized {
		t.Fatalf("unsigned push claiming a provisioned role: got %d, want 401", rec.Code)
	}
}

func TestHardenedPush_RolesCannotSendEachOthersEventTypes(t *testing.T) {
	k := newHardenedServer(t)
	cases := []struct {
		name  string
		role  string
		priv  ed25519.PrivateKey
		batch push.Batch
	}{
		{"delivery-svc forging presence", push.CallerDeliverySvc, k.deliveryPriv,
			push.Batch{Deliveries: []push.Delivery{{UserID: "u1", Payload: json.RawMessage(`{"type":"presence.offline"}`)}}}},
		{"delivery-svc forging a call frame", push.CallerDeliverySvc, k.deliveryPriv,
			push.Batch{Deliveries: []push.Delivery{{UserID: "u1", Payload: json.RawMessage(`{"type":"call.invite"}`)}}}},
		{"delivery-svc sending an untyped payload", push.CallerDeliverySvc, k.deliveryPriv,
			push.Batch{Deliveries: []push.Delivery{{UserID: "u1", Payload: json.RawMessage(`{"a":1}`)}}}},
		{"peer forging a chat message", push.CallerGatewayPeer, k.peerPriv,
			push.Batch{Broadcast: &push.Broadcast{UserIDs: []string{"u1"}, Payload: json.RawMessage(`{"type":"message.created"}`)}}},
		{"peer sending an untyped payload", push.CallerGatewayPeer, k.peerPriv,
			push.Batch{Broadcast: &push.Broadcast{UserIDs: []string{"u1"}, Payload: json.RawMessage(`"x"`)}}},
	}
	for _, c := range cases {
		rec := signedPush(t, k.server, c.role, c.priv, batchJSON(t, c.batch))
		if rec.Code != http.StatusForbidden {
			t.Errorf("%s: got %d, want 403", c.name, rec.Code)
		}
	}
}

func TestHardenedPush_OversizedRecipientListRejected(t *testing.T) {
	k := newHardenedServer(t)
	ids := make([]string, push.MaxBatchRecipients+1)
	for i := range ids {
		ids[i] = "u"
	}
	body := batchJSON(t, push.Batch{Broadcast: &push.Broadcast{UserIDs: ids, Payload: json.RawMessage(`{"type":"presence.online"}`)}})
	if rec := signedPush(t, k.server, push.CallerGatewayPeer, k.peerPriv, body); rec.Code != http.StatusRequestEntityTooLarge {
		t.Fatalf("got %d, want 413", rec.Code)
	}
}

// Recipients are only ever reached through this node's own hub: naming a user
// who is not connected here delivers nothing, and a connected user receives
// exactly the payload that was signed.
func TestHardenedPush_OnlyLocallyConnectedRecipientsReceive(t *testing.T) {
	k := newHardenedServer(t)
	local := hub.NewConn("local-user", "c1", "")
	if !k.server.hub.Add(local, 0, 0) {
		t.Fatal("hub.Add refused the test connection")
	}
	payload := `{"type":"message.created","eventId":"e1"}`
	body := batchJSON(t, push.Batch{Deliveries: []push.Delivery{
		{UserID: "local-user", Payload: json.RawMessage(payload)},
		{UserID: "someone-elsewhere", Payload: json.RawMessage(payload)},
	}})
	rec := signedPush(t, k.server, push.CallerDeliverySvc, k.deliveryPriv, body)
	if rec.Code != http.StatusOK {
		t.Fatalf("got %d: %s", rec.Code, rec.Body.String())
	}
	var res push.Result
	if err := json.NewDecoder(bytes.NewReader(rec.Body.Bytes())).Decode(&res); err != nil {
		t.Fatal(err)
	}
	if res.Accepted != 1 || res.Missing != 1 {
		t.Fatalf("got %+v, want accepted=1 missing=1", res)
	}
	select {
	case got := <-local.Send:
		if string(got) != payload {
			t.Fatalf("delivered %q, want the signed payload %q", got, payload)
		}
	default:
		t.Fatal("connected recipient received nothing")
	}
}

// The real client against the real handler over HTTP: what a deployment
// actually runs, including the body hash and a fresh jti per request.
func TestHardenedPush_ClientToHandlerRoundTrip(t *testing.T) {
	dPub, dPriv := genTestKeypair(t)
	s := signedPushTestServer(hardeningToken, map[string]ed25519.PublicKey{push.CallerDeliverySvc: dPub})
	srv := httptest.NewServer(http.HandlerFunc(s.handlePush))
	defer srv.Close()

	local := hub.NewConn("u1", "c1", "")
	s.hub.Add(local, 0, 0)

	c := push.NewSignedClient(hardeningToken, push.CallerDeliverySvc, dPriv)
	d := []push.Delivery{{UserID: "u1", Payload: json.RawMessage(`{"type":"message.created"}`)}}
	for i := 0; i < 2; i++ { // two pushes: each mints its own token, so neither is a replay
		res, err := c.Push(t.Context(), srv.URL, d)
		if err != nil || res.Accepted != 1 {
			t.Fatalf("push %d: res=%+v err=%v", i, res, err)
		}
	}

	unsigned := push.NewClient(hardeningToken, push.CallerDeliverySvc)
	if _, err := unsigned.Push(t.Context(), srv.URL, d); err == nil {
		t.Fatal("an unsigned client must be rejected by a default-configured gateway")
	}
}
