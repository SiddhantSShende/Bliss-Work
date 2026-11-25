package smtpc

import (
	"context"
	"errors"
	"strings"
	"testing"
	"time"

	"github.com/task-board/messaging-svc/internal/extmail/netguard"
	"github.com/task-board/messaging-svc/internal/extmail/smtptest"
)

func cfgFor(s *smtptest.Server, sec Security) Config {
	return Config{
		Host: s.Host, Port: s.Port, Security: sec, Username: s.User, Password: s.Pass,
		Policy: netguard.Policy{AllowPrivate: true, Ports: []int{s.Port}}, Timeout: 10 * time.Second,
	}.TestTLS(s.Roots)
}

func sampleMsg() *Message {
	return &Message{
		From:     Address{"Alice", "alice@example.com"},
		To:       []Address{{"Bob", "bob@example.org"}},
		Bcc:      []Address{{"", "carol@example.net"}},
		Subject:  "Héllo",
		TextBody: "hi there\n",
	}
}

func send(t *testing.T, cfg Config, m *Message) error {
	t.Helper()
	raw, err := m.RFC822()
	if err != nil {
		t.Fatal(err)
	}
	from, rc, err := m.Envelope()
	if err != nil {
		t.Fatal(err)
	}
	return Send(context.Background(), cfg, from, rc, raw)
}

func TestSendOverImplicitTLSAndStartTLS(t *testing.T) {
	for _, tc := range []struct {
		name string
		mode smtptest.Mode
		sec  Security
	}{{"implicit", smtptest.ImplicitTLS, SecurityTLS}, {"starttls", smtptest.StartTLS, SecurityStartTLS}} {
		t.Run(tc.name, func(t *testing.T) {
			s := smtptest.Start(t, tc.mode)
			if err := send(t, cfgFor(s, tc.sec), sampleMsg()); err != nil {
				t.Fatal(err)
			}
			got := s.Messages()
			if len(got) != 1 || got[0].From != "alice@example.com" || len(got[0].Rcpts) != 2 {
				t.Fatalf("got %+v", got)
			}
			// Bcc is in the envelope but must never appear in the headers.
			if strings.Contains(got[0].Data, "carol@example.net") {
				t.Fatal("Bcc leaked into message headers")
			}
			if !strings.Contains(got[0].Data, "To: \"Bob\" <bob@example.org>") {
				t.Fatalf("headers: %s", got[0].Data)
			}
		})
	}
}

// Aerion continued in cleartext here and then sent the password.
func TestNoSTARTTLSMeansNoAuthAtAll(t *testing.T) {
	s := smtptest.Start(t, smtptest.PlainOnly)
	err := send(t, cfgFor(s, SecurityStartTLS), sampleMsg())
	if !errors.Is(err, ErrInsecure) {
		t.Fatalf("want ErrInsecure, got %v", err)
	}
	if s.AuthAttempts() != 0 {
		t.Fatalf("credentials were offered to an unencrypted server (%d attempts)", s.AuthAttempts())
	}
	if len(s.Messages()) != 0 {
		t.Fatal("a message was delivered over cleartext")
	}
}

func TestImplicitTLSAgainstPlainServerFails(t *testing.T) {
	s := smtptest.Start(t, smtptest.PlainOnly)
	if err := send(t, cfgFor(s, SecurityTLS), sampleMsg()); !errors.Is(err, ErrInsecure) {
		t.Fatalf("want ErrInsecure, got %v", err)
	}
	if s.AuthAttempts() != 0 {
		t.Fatal("auth attempted")
	}
}

func TestNoPlaintextModeAndUntrustedCert(t *testing.T) {
	s := smtptest.Start(t, smtptest.StartTLS)
	for _, sec := range []Security{"", "none", "plain"} {
		if err := send(t, cfgFor(s, sec), sampleMsg()); !errors.Is(err, ErrInsecure) {
			t.Errorf("%q: want ErrInsecure, got %v", sec, err)
		}
	}
	cfg := cfgFor(s, SecurityStartTLS)
	cfg.tlsRoots = nil
	if err := send(t, cfg, sampleMsg()); !errors.Is(err, ErrInsecure) {
		t.Fatalf("untrusted cert: want ErrInsecure, got %v", err)
	}
	if s.AuthAttempts() != 0 {
		t.Fatal("auth attempted on an unverified channel")
	}
}

func TestBadPasswordIsErrAuth(t *testing.T) {
	s := smtptest.Start(t, smtptest.StartTLS)
	cfg := cfgFor(s, SecurityStartTLS)
	cfg.Password = "nope"
	err := send(t, cfg, sampleMsg())
	if !errors.Is(err, ErrAuth) {
		t.Fatalf("want ErrAuth, got %v", err)
	}
	if strings.Contains(err.Error(), "nope") || strings.Contains(err.Error(), s.User) {
		t.Fatalf("error leaks credentials: %v", err)
	}
}

func TestXOAuth2(t *testing.T) {
	s := smtptest.Start(t, smtptest.StartTLS)
	cfg := cfgFor(s, SecurityStartTLS)
	cfg.Password, cfg.AccessToken = "", "good-token"
	if err := send(t, cfg, sampleMsg()); err != nil {
		t.Fatal(err)
	}
	if s.LastMech() != "XOAUTH2" || s.LastBearer() != "good-token" {
		t.Fatalf("mech=%q bearer=%q", s.LastMech(), s.LastBearer())
	}
	cfg.AccessToken = "expired"
	if err := send(t, cfg, sampleMsg()); !errors.Is(err, ErrAuth) {
		t.Fatalf("want ErrAuth for a bad token, got %v", err)
	}
}

func TestSSRFGuard(t *testing.T) {
	cfg := Config{Host: "169.254.169.254", Port: 587, Security: SecurityStartTLS, Username: "u", Password: "p"}
	if err := Send(context.Background(), cfg, "a@b.com", []string{"c@d.com"}, []byte("x")); !errors.Is(err, netguard.ErrBlocked) {
		t.Fatalf("want ErrBlocked, got %v", err)
	}
}

func TestHeaderAndCommandInjectionRejected(t *testing.T) {
	bad := []func(*Message){
		func(m *Message) { m.Subject = "hi\r\nBcc: evil@x.com" },
		func(m *Message) { m.From.Name = "Al\r\nBcc: evil@x.com" },
		func(m *Message) { m.To[0].Name = "Bob\nX: y" },
		func(m *Message) { m.To[0].Address = "bob@example.org>\r\nRCPT TO:<evil@x.com" },
		func(m *Message) { m.To[0].Address = "bob@example.org\r\nBcc: evil@x.com" },
		func(m *Message) { m.InReplyTo = "<a@b>\r\nBcc: evil@x.com" },
		func(m *Message) { m.References = []string{"<a@b>", "<c@d>\nX: y"} },
		func(m *Message) { m.Bcc[0].Address = "c@d.com\x00" },
	}
	for i, mut := range bad {
		m := sampleMsg()
		mut(m)
		if _, err := m.RFC822(); err == nil {
			t.Errorf("case %d: expected rejection", i)
		}
	}
}

func TestAttachmentNamesAreSanitised(t *testing.T) {
	m := sampleMsg()
	m.Attachments = []Attachment{{Filename: "../../etc/passwd\r\nX-Evil: 1", ContentType: "text/plain", Content: []byte("data")}}
	raw, err := m.RFC822()
	if err != nil {
		t.Fatal(err)
	}
	if strings.Contains(string(raw), "X-Evil: 1\r\n") || strings.Contains(string(raw), "../") {
		t.Fatalf("filename not sanitised:\n%s", raw)
	}
	for in, want := range map[string]string{"": "attachment", "..": "attachment", "a/b/c.txt": "a_b_c.txt", `C:\x\y.exe`: "C__x_y.exe", "ok name.pdf": "ok name.pdf"} {
		if got := SafeFilename(in); got != want {
			t.Errorf("SafeFilename(%q)=%q want %q", in, got, want)
		}
	}
}

func TestEnvelopeLimits(t *testing.T) {
	m := sampleMsg()
	m.To = nil
	m.Bcc = nil
	if _, _, err := m.Envelope(); err == nil {
		t.Fatal("no recipients must fail")
	}
	m = sampleMsg()
	for i := 0; i < 101; i++ {
		m.Cc = append(m.Cc, Address{"", "x@example.com"})
	}
	if _, _, err := m.Envelope(); err == nil {
		t.Fatal("too many recipients must fail")
	}
}

func TestAddressesCannotSmuggleSMTPParametersOrBreakOutOfThePath(t *testing.T) {
	for _, bad := range []string{`"a> SIZE=1"@example.com`, `"a b"@example.com`, "\"a\tb\"@example.com", `"a<b"@example.com`, `<>@example.com`, "@example.com", "a@"} {
		if got, err := ParseAddress(bad); err == nil {
			t.Errorf("accepted %q → %q", bad, got)
		}
	}
	for _, ok := range []string{"a@example.com", "first.last+tag@sub.example.org", "Bob <bob@example.org>"} {
		if _, err := ParseAddress(ok); err != nil {
			t.Errorf("rejected %q: %v", ok, err)
		}
	}
}

func sendRaw(t *testing.T, cfg Config, h Hooks) (*Receipt, error) {
	t.Helper()
	m := sampleMsg()
	raw, err := m.RFC822()
	if err != nil {
		t.Fatal(err)
	}
	from, rc, _ := m.Envelope()
	return SendWithReceipt(context.Background(), cfg, from, rc, raw, h)
}

func TestReceiptCarriesTheProvidersFinalReply(t *testing.T) {
	s := smtptest.Start(t, smtptest.ImplicitTLS)
	var calls int
	rec, err := sendRaw(t, cfgFor(s, SecurityTLS), Hooks{BeforeData: func() error { calls++; return nil }})
	if err != nil {
		t.Fatal(err)
	}
	if rec.Code != 250 || !rec.DataStarted || calls != 1 {
		t.Fatalf("%+v hook calls=%d", rec, calls)
	}
	if rec.Text == "" {
		t.Fatal("the server's reply text was not captured")
	}
}

// The one SMTP cannot disambiguate: the server took the message, the verdict was lost.
func TestLostFinalReplyIsAmbiguousNotTemporary(t *testing.T) {
	s := smtptest.Start(t, smtptest.ImplicitTLS)
	s.DropAfterData.Store(true)
	rec, err := sendRaw(t, cfgFor(s, SecurityTLS), Hooks{})
	if !errors.Is(err, ErrAmbiguous) {
		t.Fatalf("want ErrAmbiguous, got %v", err)
	}
	if errors.Is(err, ErrTemporary) {
		t.Fatal("an ambiguous outcome must never read as a retryable temporary failure")
	}
	if !rec.DataStarted {
		t.Fatal("DataStarted must be set")
	}
	// …and it really WAS delivered, which is exactly why a blind retry would duplicate it.
	if n := len(s.Messages()); n != 1 {
		t.Fatalf("server accepted %d copies", n)
	}
}

func TestDefinitiveRepliesAfterDataAreNotAmbiguous(t *testing.T) {
	s := smtptest.Start(t, smtptest.ImplicitTLS)
	s.ReplyToData(451, "try again later")
	_, err := sendRaw(t, cfgFor(s, SecurityTLS), Hooks{})
	if !errors.Is(err, ErrTemporary) || errors.Is(err, ErrAmbiguous) {
		t.Fatalf("451 after DATA: %v", err)
	}
	s.ReplyToData(554, "rejected as spam")
	_, err = sendRaw(t, cfgFor(s, SecurityTLS), Hooks{})
	if !errors.Is(err, ErrPermanent) || errors.Is(err, ErrAmbiguous) {
		t.Fatalf("554 after DATA: %v", err)
	}
	if len(s.Messages()) != 0 {
		t.Fatal("a refused message was recorded as delivered")
	}
}

func TestBeforeDataIsAReliableBarrier(t *testing.T) {
	s := smtptest.Start(t, smtptest.ImplicitTLS)
	// If the caller cannot record "about to send", nothing may be sent.
	_, err := sendRaw(t, cfgFor(s, SecurityTLS), Hooks{BeforeData: func() error { return errors.New("db down") }})
	if !errors.Is(err, ErrTemporary) || s.DataCalls() != 0 || len(s.Messages()) != 0 {
		t.Fatalf("err=%v dataCalls=%d", err, s.DataCalls())
	}
	// It does not run for a submission that fails earlier (bad credentials).
	called := false
	cfg := cfgFor(s, SecurityTLS)
	cfg.Password = "wrong"
	if _, err := sendRaw(t, cfg, Hooks{BeforeData: func() error { called = true; return nil }}); !errors.Is(err, ErrAuth) || called {
		t.Fatalf("err=%v called=%v", err, called)
	}
}

func TestNewMessageIDUsesTheSendersDomain(t *testing.T) {
	a, b := NewMessageID("ada@example.com"), NewMessageID("ada@example.com")
	if a == b || !strings.HasPrefix(a, "<") || !strings.HasSuffix(a, "@example.com>") {
		t.Fatalf("%q %q", a, b)
	}
}
