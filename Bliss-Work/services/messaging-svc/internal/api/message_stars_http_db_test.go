package api

// Star and Star History through the REAL router: the real auth middleware (a signed JWT
// checked against a JWKS endpoint), real handlers and store, Postgres with RLS enforcing.
// This is the test that shows the authorization holds against hand-built requests — and
// that the acting user is always the token's, never anything in the URL or body.
//
// Opt-in on its own database variable; see meeting_series_http_db_test.go for why and how:
//
//	MESSAGING_API_TEST_DATABASE_URL='postgres://messaging_user:pw@127.0.0.1:5599/api_test' \
//	  go test ./internal/api/ -run TestStarsHTTP -v

import (
	"encoding/json"
	"fmt"
	"net/http"
	"testing"

	"github.com/google/uuid"
)

type starPage struct {
	Items []struct {
		MessageID         string `json:"messageId"`
		Kind              string `json:"kind"`
		ScopeName         string `json:"scopeName"`
		Body              string `json:"body"`
		SenderDisplayName string `json:"senderDisplayName"`
		StarredAt         string `json:"starredAt"`
		ChannelID         string `json:"channelId"`
		ConversationID    string `json:"conversationId"`
		PeerID            string `json:"peerId"`
	} `json:"items"`
	NextCursor string `json:"nextCursor"`
}

func (f *httpFixture) channelMessage(channel, sender, body string, seq int) string {
	id := uuid.NewString()
	f.exec(`INSERT INTO channel_messages (id, org_id, channel_id, seq, sender_id, body, client_msg_id)
	        VALUES ($1,$2,$3,$4,$5,$6,$7)`, id, f.org, channel, seq, sender, body, uuid.NewString())
	return id
}

func (f *httpFixture) history(do func(string, string, any) (int, []byte), query string) starPage {
	f.t.Helper()
	code, body := do(http.MethodGet, "/api/v1/stars"+query, nil)
	if code != http.StatusOK {
		f.t.Fatalf("GET /stars%s = %d %s", query, code, body)
	}
	var p starPage
	if err := json.Unmarshal(body, &p); err != nil {
		f.t.Fatalf("decode: %v (%s)", err, body)
	}
	return p
}

func TestStarsHTTP_StarHistoryUnstar_AuthorizationAndIsolation(t *testing.T) {
	f := newHTTPFixture(t)
	ada, grace, stranger := f.as(f.ada, f.org), f.as(f.grace, f.org), f.as(f.stranger, f.other)

	m1 := f.channelMessage(f.channel, f.host, "welcome to the channel", 1)
	m2 := f.channelMessage(f.channel, f.grace, "see the attached report", 2)

	// A DM through the real send endpoint.
	code, body := ada(http.MethodPost, "/api/v1/conversations/messages", map[string]any{
		"recipientId": f.grace, "body": "private hello", "clientMsgId": uuid.NewString(),
	})
	if code != http.StatusOK && code != http.StatusCreated {
		t.Fatalf("send DM = %d %s", code, body)
	}
	var sent struct {
		MessageID      string `json:"messageId"`
		ConversationID string `json:"conversationId"`
	}
	_ = json.Unmarshal(body, &sent)
	if sent.MessageID == "" {
		t.Fatalf("no message id in %s", body)
	}

	t.Run("authentication is required", func(t *testing.T) {
		for _, c := range []struct{ method, path string }{
			{http.MethodGet, "/api/v1/stars"},
			{http.MethodPut, "/api/v1/channel-messages/" + m1 + "/star"},
			{http.MethodDelete, "/api/v1/messages/" + sent.MessageID + "/star"},
		} {
			if code, _ := f.do(c.method, c.path, "", nil); code != http.StatusUnauthorized {
				t.Errorf("%s %s without a token = %d, want 401", c.method, c.path, code)
			}
		}
	})

	t.Run("star a channel message and a DM; both appear, newest first, with context", func(t *testing.T) {
		if code, b := ada(http.MethodPut, "/api/v1/channel-messages/"+m1+"/star", nil); code != http.StatusNoContent {
			t.Fatalf("star channel msg = %d %s", code, b)
		}
		if code, b := ada(http.MethodPut, "/api/v1/messages/"+sent.MessageID+"/star", nil); code != http.StatusNoContent {
			t.Fatalf("star DM = %d %s", code, b)
		}
		p := f.history(ada, "")
		if len(p.Items) != 2 || p.Items[0].MessageID != sent.MessageID || p.Items[1].MessageID != m1 {
			t.Fatalf("history = %+v, want [dm, channel] newest star first", p.Items)
		}
		dm, ch := p.Items[0], p.Items[1]
		if dm.Kind != "dm" || dm.Body != "private hello" || dm.PeerID != f.grace || dm.ConversationID != sent.ConversationID || dm.ScopeName == "" {
			t.Errorf("dm entry = %+v", dm)
		}
		if ch.Kind != "channel" || ch.Body != "welcome to the channel" || ch.ChannelID != f.channel || ch.ScopeName != "general" || ch.StarredAt == "" {
			t.Errorf("channel entry = %+v", ch)
		}
	})

	t.Run("duplicate requests do not create duplicates", func(t *testing.T) {
		for i := 0; i < 3; i++ {
			if code, _ := ada(http.MethodPut, "/api/v1/channel-messages/"+m1+"/star", nil); code != http.StatusNoContent {
				t.Fatalf("repeat star = %d", code)
			}
		}
		if n := f.count(`SELECT count(*) FROM message_stars WHERE message_id = $1 AND user_id = $2`, m1, f.ada); n != 1 {
			t.Fatalf("star rows = %d, want 1", n)
		}
	})

	t.Run("the history is the caller's alone", func(t *testing.T) {
		// Grace is in the DM and the channel and starred nothing.
		if p := f.history(grace, ""); len(p.Items) != 0 {
			t.Fatalf("grace sees %+v of Ada's stars", p.Items)
		}
		// A user id in the query string or a header is not a thing the server reads.
		if p := f.history(grace, "?userId="+f.ada+"&user_id="+f.ada); len(p.Items) != 0 {
			t.Fatalf("a client-supplied user id exposed another user's history: %+v", p.Items)
		}
		// Another org's user sees nothing either.
		if p := f.history(stranger, ""); len(p.Items) != 0 {
			t.Fatalf("a user from another org sees %+v", p.Items)
		}
	})

	t.Run("one user's unstar does not touch another's star", func(t *testing.T) {
		if code, _ := grace(http.MethodPut, "/api/v1/channel-messages/"+m1+"/star", nil); code != http.StatusNoContent {
			t.Fatalf("grace star = %d", code)
		}
		if code, _ := grace(http.MethodDelete, "/api/v1/channel-messages/"+m1+"/star", nil); code != http.StatusNoContent {
			t.Fatalf("grace unstar = %d", code)
		}
		if p := f.history(grace, ""); len(p.Items) != 0 {
			t.Errorf("grace's history after unstar = %+v", p.Items)
		}
		found := false
		for _, it := range f.history(ada, "").Items {
			found = found || it.MessageID == m1
		}
		if !found {
			t.Fatal("Grace's unstar removed Ada's star")
		}
	})

	t.Run("cannot star what you cannot access", func(t *testing.T) {
		// Another org's user, and a same-org user who is not in the channel.
		if code, _ := stranger(http.MethodPut, "/api/v1/channel-messages/"+m2+"/star", nil); code != http.StatusForbidden {
			t.Errorf("cross-org star = %d, want 403", code)
		}
		outsider := f.as(f.rival, f.org) // same org, not a member of the channel
		if code, _ := outsider(http.MethodPut, "/api/v1/channel-messages/"+m2+"/star", nil); code != http.StatusForbidden {
			t.Errorf("non-member star = %d, want 403", code)
		}
		if code, _ := outsider(http.MethodPut, "/api/v1/messages/"+sent.MessageID+"/star", nil); code != http.StatusForbidden {
			t.Errorf("non-participant DM star = %d, want 403", code)
		}
		if n := f.count(`SELECT count(*) FROM message_stars WHERE user_id = ANY($1)`, []string{f.stranger, f.rival}); n != 0 {
			t.Errorf("%d star rows were written for users with no access", n)
		}
		// A message id that does not exist is indistinguishable from one you may not see.
		if code, _ := ada(http.MethodPut, "/api/v1/channel-messages/"+uuid.NewString()+"/star", nil); code != http.StatusForbidden {
			t.Errorf("unknown message star = %d, want 403", code)
		}
	})

	t.Run("input is validated", func(t *testing.T) {
		if code, _ := ada(http.MethodPut, "/api/v1/channel-messages/not-a-uuid/star", nil); code != http.StatusBadRequest {
			t.Errorf("bad id = %d, want 400", code)
		}
		if code, _ := ada(http.MethodGet, "/api/v1/stars?cursor=%25%25bad", nil); code != http.StatusBadRequest {
			t.Errorf("bad cursor = %d, want 400", code)
		}
		if code, _ := ada(http.MethodGet, "/api/v1/stars?limit=-1", nil); code != http.StatusOK {
			t.Errorf("negative limit = %d, want it clamped to the default", code)
		}
		if code, _ := ada(http.MethodGet, "/api/v1/stars?limit=99999999", nil); code != http.StatusOK {
			t.Errorf("huge limit = %d, want it clamped", code)
		}
	})

	t.Run("unstar removes it from the history, and is idempotent", func(t *testing.T) {
		for i := 0; i < 2; i++ {
			if code, _ := ada(http.MethodDelete, "/api/v1/messages/"+sent.MessageID+"/star", nil); code != http.StatusNoContent {
				t.Fatalf("unstar #%d = %d", i, code)
			}
		}
		for _, it := range f.history(ada, "").Items {
			if it.MessageID == sent.MessageID {
				t.Fatal("an unstarred DM is still in the history")
			}
		}
	})
}

func TestStarsHTTP_HistoryPagesThroughNextCursor(t *testing.T) {
	f := newHTTPFixture(t)
	ada := f.as(f.ada, f.org)
	var want []string
	for i := 1; i <= 12; i++ {
		id := f.channelMessage(f.channel, f.host, fmt.Sprintf("message %02d", i), 100+i)
		if code, _ := ada(http.MethodPut, "/api/v1/channel-messages/"+id+"/star", nil); code != http.StatusNoContent {
			t.Fatalf("star %d = %d", i, code)
		}
		want = append(want, id)
	}
	seen, cursor := map[string]bool{}, ""
	for pages := 0; pages < 10; pages++ {
		q := "?limit=5"
		if cursor != "" {
			q += "&cursor=" + cursor
		}
		p := f.history(ada, q)
		for _, it := range p.Items {
			if seen[it.MessageID] {
				t.Fatalf("%s served twice", it.MessageID)
			}
			seen[it.MessageID] = true
		}
		if p.NextCursor == "" {
			break
		}
		cursor = p.NextCursor
	}
	if len(seen) != len(want) {
		t.Fatalf("paged through %d of %d starred messages", len(seen), len(want))
	}
}
