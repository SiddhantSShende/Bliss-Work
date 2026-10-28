package push

import (
	"context"
	"crypto"
	"crypto/rand"
	"crypto/rsa"
	"crypto/sha256"
	"crypto/x509"
	"encoding/base64"
	"encoding/json"
	"encoding/pem"
	"errors"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

// fakeGoogle stands in for oauth2.googleapis.com and fcm.googleapis.com.
type fakeGoogle struct {
	t          *testing.T
	pub        *rsa.PublicKey
	oauthCalls atomic.Int32
	fcmStatus  atomic.Int32 // status the next FCM calls return
	fcmBody    atomic.Value // string body for non-200
	mu         sync.Mutex
	sent       []map[string]any
	auths      []string
	srv        *httptest.Server
}

func newFake(t *testing.T) (*fakeGoogle, *FCM) {
	t.Helper()
	key, err := rsa.GenerateKey(rand.Reader, 2048)
	if err != nil {
		t.Fatal(err)
	}
	der, _ := x509.MarshalPKCS8PrivateKey(key)
	pemKey := string(pem.EncodeToMemory(&pem.Block{Type: "PRIVATE KEY", Bytes: der}))

	g := &fakeGoogle{t: t, pub: &key.PublicKey}
	g.fcmStatus.Store(http.StatusOK)
	g.fcmBody.Store("")
	mux := http.NewServeMux()
	mux.HandleFunc("/token", g.handleToken)
	mux.HandleFunc("/v1/projects/demo-proj/messages:send", g.handleSend)
	g.srv = httptest.NewServer(mux)
	t.Cleanup(g.srv.Close)

	sa, _ := json.Marshal(map[string]string{
		"project_id": "demo-proj", "client_email": "svc@demo-proj.iam.gserviceaccount.com",
		"private_key": pemKey, "token_uri": g.srv.URL + "/token",
	})
	f, err := ParseServiceAccount(sa)
	if err != nil {
		t.Fatal(err)
	}
	f.fcmBase = g.srv.URL
	return g, f
}

func (g *fakeGoogle) handleToken(w http.ResponseWriter, r *http.Request) {
	g.oauthCalls.Add(1)
	_ = r.ParseForm()
	if r.Form.Get("grant_type") != "urn:ietf:params:oauth:grant-type:jwt-bearer" {
		http.Error(w, "bad grant", 400)
		return
	}
	parts := strings.Split(r.Form.Get("assertion"), ".")
	if len(parts) != 3 {
		http.Error(w, "bad jwt", 400)
		return
	}
	sig, _ := base64.RawURLEncoding.DecodeString(parts[2])
	sum := sha256.Sum256([]byte(parts[0] + "." + parts[1]))
	if err := rsa.VerifyPKCS1v15(g.pub, crypto.SHA256, sum[:], sig); err != nil {
		http.Error(w, "bad signature", 401)
		return
	}
	claims, _ := base64.RawURLEncoding.DecodeString(parts[1])
	var c map[string]any
	_ = json.Unmarshal(claims, &c)
	if c["scope"] != fcmScope || c["iss"] != "svc@demo-proj.iam.gserviceaccount.com" {
		http.Error(w, "bad claims", 400)
		return
	}
	_ = json.NewEncoder(w).Encode(map[string]any{"access_token": "ya29.fake", "expires_in": 3600})
}

func (g *fakeGoogle) handleSend(w http.ResponseWriter, r *http.Request) {
	body, _ := io.ReadAll(r.Body)
	g.mu.Lock()
	var m map[string]any
	_ = json.Unmarshal(body, &m)
	g.sent = append(g.sent, m)
	g.auths = append(g.auths, r.Header.Get("Authorization"))
	g.mu.Unlock()
	if st := int(g.fcmStatus.Load()); st != http.StatusOK {
		w.WriteHeader(st)
		_, _ = w.Write([]byte(g.fcmBody.Load().(string)))
		return
	}
	_, _ = w.Write([]byte(`{"name":"projects/demo-proj/messages/1"}`))
}

func sampleMessage() Message {
	return Build(Notification{
		ID: "n-1", RecipientID: "u-2", OrgID: "o-1", Kind: "DM_MESSAGE", Text: "Rahul: hello", Preview: "hello",
		ConversationID: "c-9", MessageID: "m-3", SenderID: "u-1", SenderName: "Rahul",
	})
}

func TestSendBuildsAuthorisedFCMRequest(t *testing.T) {
	g, f := newFake(t)
	if err := f.Send(context.Background(), "tok-abc", sampleMessage()); err != nil {
		t.Fatal(err)
	}
	if got := g.auths[0]; got != "Bearer ya29.fake" {
		t.Fatalf("authorization header = %q", got)
	}
	msg := g.sent[0]["message"].(map[string]any)
	if msg["token"] != "tok-abc" {
		t.Fatalf("token = %v", msg["token"])
	}
	n := msg["notification"].(map[string]any)
	if n["title"] != "Rahul" || n["body"] != "hello" {
		t.Fatalf("notification = %v", n)
	}
	a := msg["android"].(map[string]any)
	if a["priority"] != "HIGH" {
		t.Fatalf("android priority = %v (must be HIGH to wake a dozing phone)", a["priority"])
	}
	an := a["notification"].(map[string]any)
	if an["channel_id"] != "messages" || an["tag"] != "n-1" {
		t.Fatalf("android.notification = %v", an)
	}
	d := msg["data"].(map[string]any)
	for k, want := range map[string]string{"type": "push", "kind": "DM_MESSAGE", "notificationId": "n-1", "conversationId": "c-9", "senderId": "u-1", "senderName": "Rahul"} {
		if d[k] != want {
			t.Errorf("data[%s] = %v, want %s", k, d[k], want)
		}
	}
	if _, has := d["taskId"]; has {
		t.Error("empty ids must be omitted, not sent as empty strings")
	}
}

func TestAccessTokenIsCachedAcrossSends(t *testing.T) {
	g, f := newFake(t)
	for i := 0; i < 3; i++ {
		if err := f.Send(context.Background(), "tok", sampleMessage()); err != nil {
			t.Fatal(err)
		}
	}
	if n := g.oauthCalls.Load(); n != 1 {
		t.Fatalf("oauth token fetched %d times for 3 sends, want 1", n)
	}
}

func TestExpiredAccessTokenIsRefreshed(t *testing.T) {
	g, f := newFake(t)
	clock := time.Now()
	f.now = func() time.Time { return clock }
	_ = f.Send(context.Background(), "tok", sampleMessage())
	clock = clock.Add(2 * time.Hour)
	_ = f.Send(context.Background(), "tok", sampleMessage())
	if n := g.oauthCalls.Load(); n != 2 {
		t.Fatalf("oauth fetched %d times, want 2 (token expired between sends)", n)
	}
}

func TestErrorClassification(t *testing.T) {
	cases := []struct {
		name   string
		status int
		body   string
		check  func(error) bool
	}{
		{"unregistered detail", 404, `{"error":{"code":404,"status":"NOT_FOUND","details":[{"errorCode":"UNREGISTERED"}]}}`, func(e error) bool { return errors.Is(e, ErrUnregistered) }},
		{"sender mismatch", 403, `{"error":{"status":"PERMISSION_DENIED","details":[{"errorCode":"SENDER_ID_MISMATCH"}]}}`, func(e error) bool { return errors.Is(e, ErrUnregistered) }},
		{"invalid argument is NOT a dead token", 400, `{"error":{"status":"INVALID_ARGUMENT","details":[{"errorCode":"INVALID_ARGUMENT"}]}}`, func(e error) bool { return e != nil && !errors.Is(e, ErrUnregistered) && !errors.Is(e, ErrTransient) }},
		{"server error is transient", 503, `{"error":{"status":"UNAVAILABLE"}}`, func(e error) bool { return errors.Is(e, ErrTransient) }},
		{"quota is transient", 429, `{"error":{"status":"RESOURCE_EXHAUSTED"}}`, func(e error) bool { return errors.Is(e, ErrTransient) }},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			g, f := newFake(t)
			g.fcmStatus.Store(int32(tc.status))
			g.fcmBody.Store(tc.body)
			if err := f.Send(context.Background(), "tok", sampleMessage()); !tc.check(err) {
				t.Fatalf("status %d -> %v", tc.status, err)
			}
		})
	}
}

func TestRejectedAccessTokenIsDroppedSoRetryRefreshes(t *testing.T) {
	g, f := newFake(t)
	g.fcmStatus.Store(401)
	if err := f.Send(context.Background(), "tok", sampleMessage()); !errors.Is(err, ErrTransient) {
		t.Fatalf("401 -> %v, want transient", err)
	}
	g.fcmStatus.Store(200)
	if err := f.Send(context.Background(), "tok", sampleMessage()); err != nil {
		t.Fatal(err)
	}
	if n := g.oauthCalls.Load(); n != 2 {
		t.Fatalf("oauth fetched %d times, want 2 (cache dropped after 401)", n)
	}
}

func TestParseServiceAccountAcceptsBase64AndRejectsBadInput(t *testing.T) {
	_, f := newFake(t)
	raw, _ := json.Marshal(f.sa)
	b64 := base64.StdEncoding.EncodeToString(raw)
	// f.sa.PrivateKey is the real PEM, so a base64 round trip must parse.
	if _, err := ParseServiceAccount([]byte(b64)); err != nil {
		t.Fatalf("base64 form rejected: %v", err)
	}
	for name, in := range map[string]string{
		"empty":       ``,
		"not json":    `{nope`,
		"missing key": `{"project_id":"p","client_email":"e","private_key":""}`,
		"not pem":     `{"project_id":"p","client_email":"e","private_key":"abc"}`,
	} {
		if _, err := ParseServiceAccount([]byte(in)); err == nil {
			t.Errorf("%s: expected an error", name)
		}
	}
}

func TestBuildMapsEveryKindToAChannelAndTitle(t *testing.T) {
	cases := map[string][2]string{
		"DM_MESSAGE":         {"New message", "messages"},
		"CHANNEL_MESSAGE":    {"New channel message", "messages"},
		"TASK_ASSIGNED":      {"New task assigned", "tasks-v2"},
		"TASK_COMPLETED":     {"Task update", "tasks-v2"},
		"TASK_WITHDRAWN":     {"Task update", "tasks-v2"},
		"MEETING_INVITATION": {"Meeting invitation", "meetings"},
		"MEETING_SCHEDULED":  {"Meeting scheduled", "meetings"},
		"CHANNEL_ADDED":      {"Channels", "general-v2"},
		"SOMETHING_NEW":      {"BlissWork", "general-v2"},
	}
	for kind, want := range cases {
		m := Build(Notification{ID: "n", Kind: kind, Text: "t"})
		if m.Title != want[0] || m.ChannelID != want[1] {
			t.Errorf("%s -> %q/%q, want %q/%q", kind, m.Title, m.ChannelID, want[0], want[1])
		}
	}
	if m := Build(Notification{Kind: "CHANNEL_MESSAGE", ChannelName: "general", Text: "x"}); m.Title != "#general" {
		t.Errorf("channel message title = %q, want #general", m.Title)
	}
}

// ── dispatcher ───────────────────────────────────────────────────────────────

type fakeTokens struct {
	mu      sync.Mutex
	byUser  map[string][]string
	deleted []string
}

func (f *fakeTokens) TokensFor(_ context.Context, u string) ([]string, error) {
	f.mu.Lock()
	defer f.mu.Unlock()
	return f.byUser[u], nil
}
func (f *fakeTokens) DeleteToken(_ context.Context, tok string) error {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.deleted = append(f.deleted, tok)
	return nil
}

type fakeSender struct {
	mu    sync.Mutex
	calls []string
	errs  map[string][]error // per-token queue of results
}

func (s *fakeSender) Send(_ context.Context, tok string, _ Message) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.calls = append(s.calls, tok)
	q := s.errs[tok]
	if len(q) == 0 {
		return nil
	}
	s.errs[tok] = q[1:]
	return q[0]
}

func run(t *testing.T, tk *fakeTokens, s *fakeSender, ns ...Notification) {
	t.Helper()
	ctx, cancel := context.WithCancel(context.Background())
	d := NewDispatcher(ctx, s, tk, slog.New(slog.NewTextHandler(io.Discard, nil)))
	d.retryDelay = time.Millisecond
	d.Notify(ns)
	deadline := time.Now().Add(5 * time.Second)
	for time.Now().Before(deadline) && len(d.queue) > 0 {
		time.Sleep(5 * time.Millisecond)
	}
	time.Sleep(50 * time.Millisecond)
	cancel()
	d.Wait()
}

func TestDispatcherPushesToEveryDeviceOfTheRecipientOnly(t *testing.T) {
	tk := &fakeTokens{byUser: map[string][]string{"bob": {"bob-phone", "bob-tablet"}, "carol": {"carol-phone"}}}
	s := &fakeSender{}
	run(t, tk, s, Notification{ID: "n1", RecipientID: "bob", Kind: "DM_MESSAGE", Text: "hi"})
	if len(s.calls) != 2 || s.calls[0] != "bob-phone" || s.calls[1] != "bob-tablet" {
		t.Fatalf("sent to %v, want bob's two devices only", s.calls)
	}
}

func TestDispatcherSkipsRecipientsWithNoDevice(t *testing.T) {
	s := &fakeSender{}
	run(t, &fakeTokens{byUser: map[string][]string{}}, s, Notification{ID: "n1", RecipientID: "nobody", Kind: "DM_MESSAGE"})
	if len(s.calls) != 0 {
		t.Fatalf("sent %v to a user with no registered device", s.calls)
	}
}

func TestDispatcherRemovesDeadTokenAndKeepsGoodOne(t *testing.T) {
	tk := &fakeTokens{byUser: map[string][]string{"bob": {"dead", "good"}}}
	s := &fakeSender{errs: map[string][]error{"dead": {ErrUnregistered}}}
	run(t, tk, s, Notification{ID: "n1", RecipientID: "bob", Kind: "DM_MESSAGE"})
	if len(tk.deleted) != 1 || tk.deleted[0] != "dead" {
		t.Fatalf("deleted %v, want only the dead token", tk.deleted)
	}
	if len(s.calls) != 2 {
		t.Fatalf("calls %v: the good token must still be pushed", s.calls)
	}
}

func TestDispatcherRetriesATransientFailureOnceThenGivesUp(t *testing.T) {
	tk := &fakeTokens{byUser: map[string][]string{"bob": {"a", "b"}}}
	s := &fakeSender{errs: map[string][]error{"a": {ErrTransient}, "b": {ErrTransient, ErrTransient}}}
	run(t, tk, s, Notification{ID: "n1", RecipientID: "bob", Kind: "DM_MESSAGE"})
	count := map[string]int{}
	for _, c := range s.calls {
		count[c]++
	}
	if count["a"] != 2 || count["b"] != 2 {
		t.Fatalf("attempts %v, want exactly 2 each (one retry)", count)
	}
	if len(tk.deleted) != 0 {
		t.Fatalf("a transient failure must never delete a token: %v", tk.deleted)
	}
}

func TestNotifyNeverBlocksWhenQueueIsFull(t *testing.T) {
	d := &Dispatcher{log: slog.New(slog.NewTextHandler(io.Discard, nil)), queue: make(chan Notification, 1)}
	done := make(chan struct{})
	go func() {
		d.Notify([]Notification{{ID: "1"}, {ID: "2"}, {ID: "3"}})
		close(done)
	}()
	select {
	case <-done:
	case <-time.After(time.Second):
		t.Fatal("Notify blocked on a full queue; it would stall the Kafka consumer")
	}
}

func TestBuildChatPushReadsLikeAChatApp(t *testing.T) {
	dm := Build(Notification{Kind: "DM_MESSAGE", SenderName: "Rahul", Preview: "lunch?", Text: "Rahul: lunch?"})
	if dm.Title != "Rahul" || dm.Body != "lunch?" {
		t.Errorf("dm = %q / %q, want sender as title and message as body", dm.Title, dm.Body)
	}
	ch := Build(Notification{Kind: "CHANNEL_MESSAGE", ChannelName: "ops", SenderName: "Asha", Preview: "deploy done", Text: "Asha in #ops: deploy done"})
	if ch.Title != "#ops" || ch.Body != "Asha: deploy done" {
		t.Errorf("channel = %q / %q", ch.Title, ch.Body)
	}
	// An event without the separate pieces keeps the combined text rather than an empty body.
	old := Build(Notification{Kind: "DM_MESSAGE", Text: "Rahul: hi"})
	if old.Title != "New message" || old.Body != "Rahul: hi" {
		t.Errorf("fallback = %q / %q", old.Title, old.Body)
	}
}

func TestBuildChannelRenamedPush(t *testing.T) {
	m := Build(Notification{Kind: "CHANNEL_RENAMED", ChannelID: "ch-1", ChannelName: "ops-oncall", SenderID: "u-1", SenderName: "Asha",
		Text: `Asha renamed "ops" to "ops-oncall"`})
	if m.Title != "Channel name updated" || m.Body != `Asha renamed "ops" to "ops-oncall"` || m.ChannelID != ChannelGeneral {
		t.Fatalf("message = %+v", m)
	}
	if m.Data["channelId"] != "ch-1" || m.Data["channelName"] != "ops-oncall" || m.Data["kind"] != "CHANNEL_RENAMED" || m.Data["type"] != "push" {
		t.Fatalf("data = %v", m.Data)
	}
}
