package imapc

import (
	"context"
	"errors"
	"testing"

	"github.com/emersion/go-imap/v2"

	"github.com/task-board/messaging-svc/internal/extmail/imaptest"
	"github.com/task-board/messaging-svc/internal/extmail/netguard"
)

func cfgFor(s *imaptest.Server, sec Security) Config {
	return Config{
		Host: s.Host, Port: s.Port, Security: sec, Username: s.User, Password: s.Pass,
		Policy: netguard.Policy{AllowPrivate: true, Ports: []int{s.Port}},
	}.TestTLS(s.Roots)
}

const msg1 = "From: Bob <bob@example.org>\nTo: alice@example.com\nSubject: Hello\nMessage-ID: <1@example.org>\nDate: Mon, 02 Jan 2026 15:04:05 +0000\nContent-Type: text/plain\n\nHi Alice\n"

func TestImplicitTLSAndStartTLSConnect(t *testing.T) {
	for _, tc := range []struct {
		name string
		mode imaptest.Mode
		sec  Security
	}{{"implicit", imaptest.ImplicitTLS, SecurityTLS}, {"starttls", imaptest.StartTLS, SecurityStartTLS}} {
		t.Run(tc.name, func(t *testing.T) {
			s := imaptest.Start(t, tc.mode)
			c, err := Dial(context.Background(), cfgFor(s, tc.sec))
			if err != nil {
				t.Fatal(err)
			}
			defer c.Close()
			folders, err := c.ListFolders()
			if err != nil {
				t.Fatal(err)
			}
			roles := map[string]Role{}
			for _, f := range folders {
				roles[f.Name] = f.Role
			}
			want := map[string]Role{"INBOX": RoleInbox, "Sent": RoleSent, "Drafts": RoleDrafts, "Trash": RoleTrash, "Archive": RoleArchive, "Junk": RoleJunk}
			for n, r := range want {
				if roles[n] != r {
					t.Errorf("%s: role %q want %q", n, roles[n], r)
				}
			}
		})
	}
}

// The central security property: a server that cannot encrypt is refused, and
// the password is never sent. (Aerion's SMTP client logged a warning and
// carried on in cleartext.)
func TestStartTLSRefusedWhenServerCannotUpgrade(t *testing.T) {
	s := imaptest.Start(t, imaptest.PlainOnly)
	_, err := Dial(context.Background(), cfgFor(s, SecurityStartTLS))
	if !errors.Is(err, ErrInsecure) {
		t.Fatalf("want ErrInsecure, got %v", err)
	}
}

func TestPlainServerRefusedForImplicitTLS(t *testing.T) {
	s := imaptest.Start(t, imaptest.PlainOnly)
	if _, err := Dial(context.Background(), cfgFor(s, SecurityTLS)); !errors.Is(err, ErrInsecure) {
		t.Fatalf("want ErrInsecure, got %v", err)
	}
}

func TestUnknownCertificateIsRejected(t *testing.T) {
	s := imaptest.Start(t, imaptest.ImplicitTLS)
	cfg := cfgFor(s, SecurityTLS)
	cfg.tlsRoots = nil // system roots only: the test server's self-signed cert must fail
	if _, err := Dial(context.Background(), cfg); !errors.Is(err, ErrInsecure) {
		t.Fatalf("want ErrInsecure for untrusted cert, got %v", err)
	}
}

func TestHostnameMismatchIsRejected(t *testing.T) {
	s := imaptest.Start(t, imaptest.ImplicitTLS)
	cfg := cfgFor(s, SecurityTLS)
	cfg.Host = "127.0.0.2" // reachable on loopback, but the cert names localhost/127.0.0.1
	cfg.Policy.AllowPrivate = true
	if _, err := Dial(context.Background(), cfg); err == nil {
		t.Fatal("hostname mismatch must fail")
	}
}

func TestBadPasswordIsErrAuthAndDoesNotLeakTheUsername(t *testing.T) {
	s := imaptest.Start(t, imaptest.ImplicitTLS)
	cfg := cfgFor(s, SecurityTLS)
	cfg.Password = "wrong"
	_, err := Dial(context.Background(), cfg)
	if !errors.Is(err, ErrAuth) {
		t.Fatalf("want ErrAuth, got %v", err)
	}
	if got := err.Error(); containsAny(got, s.User, "wrong") {
		t.Fatalf("error leaks credentials: %q", got)
	}
}

func TestNoPlaintextSecurityModeExists(t *testing.T) {
	s := imaptest.Start(t, imaptest.PlainOnly)
	for _, sec := range []Security{"", "none", "plain", "NONE"} {
		cfg := cfgFor(s, sec)
		if _, err := Dial(context.Background(), cfg); !errors.Is(err, ErrInsecure) {
			t.Errorf("security %q: want ErrInsecure, got %v", sec, err)
		}
	}
}

func TestSSRFGuardAppliesToDial(t *testing.T) {
	cfg := Config{Host: "169.254.169.254", Port: 993, Security: SecurityTLS, Username: "u", Password: "p"}
	if _, err := Dial(context.Background(), cfg); !errors.Is(err, netguard.ErrBlocked) {
		t.Fatalf("want ErrBlocked, got %v", err)
	}
	cfg = Config{Host: "mail.example.com", Port: 5432, Security: SecurityTLS, Username: "u", Password: "p"}
	if _, err := Dial(context.Background(), cfg); !errors.Is(err, netguard.ErrBlocked) {
		t.Fatalf("want ErrBlocked for postgres port, got %v", err)
	}
}

func TestSyncPrimitives(t *testing.T) {
	s := imaptest.Start(t, imaptest.ImplicitTLS)
	u1 := s.Deliver(t, "INBOX", msg1)
	u2 := s.Deliver(t, "INBOX", "From: c@example.org\nSubject: Two\nMessage-ID: <2@example.org>\n\nbody2\n", imap.FlagSeen)
	c, err := Dial(context.Background(), cfgFor(s, SecurityTLS))
	if err != nil {
		t.Fatal(err)
	}
	defer c.Close()
	st, err := c.Select("INBOX", false)
	if err != nil {
		t.Fatal(err)
	}
	if st.UIDValidity == 0 || st.Exists != 2 || st.UIDNext != u2+1 {
		t.Fatalf("state %+v", st)
	}
	uids, err := c.SearchUIDs(timeZero())
	if err != nil || len(uids) != 2 || uids[0] != u1 || uids[1] != u2 {
		t.Fatalf("uids %v err %v", uids, err)
	}
	meta, err := c.FetchMeta(uids)
	if err != nil || len(meta) != 2 {
		t.Fatalf("meta %v err %v", meta, err)
	}
	for _, m := range meta {
		if m.UID == u2 && !m.Flags.Seen {
			t.Error("u2 should be \\Seen")
		}
		if m.UID == u1 && m.Flags.Seen {
			t.Error("u1 should be unseen")
		}
		if m.Size <= 0 {
			t.Error("size missing")
		}
	}
	raw, err := c.FetchRaw(u1, 1<<20)
	if err != nil || !contains(raw, "Hi Alice") {
		t.Fatalf("raw %q err %v", raw, err)
	}
	// Reading with EXAMINE must not have marked the message seen.
	f, _ := c.FetchFlags([]uint32{u1})
	if f[u1].Seen {
		t.Fatal("read-only fetch changed \\Seen")
	}
	if _, err := c.FetchRaw(u1, 10); !errors.Is(err, ErrTooLarge) {
		t.Fatalf("want ErrTooLarge, got %v", err)
	}
}

func TestFlagsAndMove(t *testing.T) {
	s := imaptest.Start(t, imaptest.ImplicitTLS)
	u1 := s.Deliver(t, "INBOX", msg1)
	c, err := Dial(context.Background(), cfgFor(s, SecurityTLS))
	if err != nil {
		t.Fatal(err)
	}
	defer c.Close()
	if _, err := c.Select("INBOX", true); err != nil {
		t.Fatal(err)
	}
	if err := c.SetFlags([]uint32{u1}, true, imap.FlagSeen, imap.FlagFlagged); err != nil {
		t.Fatal(err)
	}
	f, _ := c.FetchFlags([]uint32{u1})
	if !f[u1].Seen || !f[u1].Flagged {
		t.Fatalf("flags %+v", f[u1])
	}
	if err := c.MoveTo([]uint32{u1}, "Archive"); err != nil {
		t.Fatal(err)
	}
	uids, _ := c.SearchUIDs(timeZero())
	if len(uids) != 0 {
		t.Fatalf("inbox should be empty, got %v", uids)
	}
	if st, _ := c.Select("Archive", false); st.Exists != 1 {
		t.Fatalf("archive exists=%d", st.Exists)
	}
}
