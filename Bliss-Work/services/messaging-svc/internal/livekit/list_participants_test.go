package livekit

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/lestrrat-go/jwx/v2/jwa"
	"github.com/lestrrat-go/jwx/v2/jwt"
)

func listParticipantsServer(t *testing.T, status int, body string, got *struct{ path, auth, room string }) *Minter {
	t.Helper()
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if got != nil {
			got.path = r.URL.Path
			got.auth = r.Header.Get("authorization")
			var b map[string]string
			_ = json.NewDecoder(r.Body).Decode(&b)
			got.room = b["room"]
		}
		w.Header().Set("content-type", "application/json")
		w.WriteHeader(status)
		_, _ = w.Write([]byte(body))
	}))
	t.Cleanup(srv.Close)
	m, err := New("APIkey", testSecret, srv.URL, MinterOptions{})
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	return m
}

// The grant matters: livekit-server v1.13.5 answers ListParticipants only to
// `roomAdmin` scoped to that room (roomCreate alone → 401). Pinned here so a
// "tidy-up" to roomManagementToken cannot silently turn reconciliation into a
// permanent sfu_error, and so the token stays the narrow one: one room, no
// create/delete/list.
func TestListParticipantsAsksWithARoomScopedAdminGrant(t *testing.T) {
	var got struct{ path, auth, room string }
	m := listParticipantsServer(t, 200, `{"participants":[]}`, &got)

	if _, err := m.ListParticipants(context.Background(), "call-9"); err != nil {
		t.Fatalf("ListParticipants: %v", err)
	}
	if got.path != "/twirp/livekit.RoomService/ListParticipants" || got.room != "call-9" {
		t.Fatalf("request = %+v", got)
	}
	tok, err := jwt.Parse([]byte(strings.TrimPrefix(got.auth, "Bearer ")), jwt.WithKey(jwa.HS256, []byte(testSecret)))
	if err != nil {
		t.Fatalf("token: %v", err)
	}
	grant, _ := tok.PrivateClaims()["video"].(map[string]any)
	if grant["roomAdmin"] != true || grant["room"] != "call-9" {
		t.Fatalf("grant = %v, want roomAdmin scoped to call-9", grant)
	}
	for _, broad := range []string{"roomCreate", "roomList", "roomRecord"} {
		if v, ok := grant[broad]; ok && v == true {
			t.Errorf("grant carries %s: the reconciler's token must be able to do nothing but read one room", broad)
		}
	}
}

func TestListParticipantsReadsIdentitiesAndStates(t *testing.T) {
	m := listParticipantsServer(t, 200, `{"participants":[
		{"identity":"u1","sid":"PA_1","state":"ACTIVE"},
		{"identity":"u2","sid":"PA_2","state":"JOINING"},
		{"identity":"u3","sid":"PA_3","state":"DISCONNECTED"},
		{"identity":"u4","sid":"PA_4","state":2},
		{"identity":"u5","sid":"PA_5","state":3},
		{"identity":"","sid":"PA_6","state":"ACTIVE"}]}`, nil)

	ps, err := m.ListParticipants(context.Background(), "call-1")
	if err != nil {
		t.Fatal(err)
	}
	want := map[string]bool{"u1": true, "u2": true, "u3": false, "u4": true, "u5": false}
	connected := map[string]bool{}
	for _, p := range ps {
		if p.Identity == "" {
			if p.Connected() {
				t.Error("a participant with no identity counted as connected")
			}
			continue
		}
		connected[p.Identity] = p.Connected()
	}
	for id, w := range want {
		if connected[id] != w {
			t.Errorf("%s connected = %v, want %v", id, connected[id], w)
		}
	}
}

// An unknown room is the truth — nobody is connected — not a failure.
func TestListParticipantsTreatsAnEmptyListAsNobodyHere(t *testing.T) {
	m := listParticipantsServer(t, 200, `{}`, nil)
	ps, err := m.ListParticipants(context.Background(), "gone")
	if err != nil || len(ps) != 0 {
		t.Fatalf("got %v, %v; want an empty list and no error", ps, err)
	}
}

// Every way the SFU can fail to answer is an ERROR, never an empty list: the
// caller reads an error as "unknown" and does nothing, an empty list as "empty".
func TestListParticipantsNeverTurnsAFailureIntoAnEmptyRoom(t *testing.T) {
	for name, tc := range map[string]struct {
		status int
		body   string
	}{
		"unauthorised":   {401, `{"code":"unauthenticated","msg":"permissions denied"}`},
		"server error":   {500, `{"code":"internal"}`},
		"proxy HTML":     {502, `<html>bad gateway</html>`},
		"malformed body": {200, `not json`},
		"unknown state":  {200, `{"participants":[{"identity":"u1","state":"FUTURE_STATE"}]}`},
		"missing state":  {200, `{"participants":[{"identity":"u1"}]}`},
	} {
		m := listParticipantsServer(t, tc.status, tc.body, nil)
		ps, err := m.ListParticipants(context.Background(), "call-1")
		if err == nil {
			t.Errorf("%s: no error, participants=%v — a failure was read as an empty room", name, ps)
		}
	}
	// And a dead endpoint.
	m, _ := New("APIkey", testSecret, "http://127.0.0.1:1", MinterOptions{})
	if _, err := m.ListParticipants(context.Background(), "call-1"); err == nil {
		t.Error("an unreachable SFU was read as an empty room")
	}
}
