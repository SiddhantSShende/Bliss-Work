// Package imaptest runs a real IMAP server (emersion/go-imap's in-memory
// implementation) on loopback for tests. Everything the client under test does
// — TLS handshake, STARTTLS upgrade, LOGIN, SEARCH, FETCH, STORE, MOVE — goes
// over a genuine socket to a genuine protocol implementation; nothing is mocked.
package imaptest

import (
	"crypto/tls"
	"errors"
	"net"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/emersion/go-imap/v2"
	"github.com/emersion/go-imap/v2/imapserver"
	"github.com/emersion/go-imap/v2/imapserver/imapmemserver"
	"github.com/emersion/go-sasl"

	"github.com/task-board/messaging-svc/internal/extmail/testtls"
)

// Mode selects how the server offers encryption.
type Mode int

const (
	ImplicitTLS Mode = iota // like port 993
	StartTLS                // like port 143 with STARTTLS
	PlainOnly               // offers no encryption at all — a client must refuse it
)

// Server is a running test server.
type Server struct {
	// SetBearerToken, when called before connections arrive, makes the server accept
	// AUTHENTICATE XOAUTH2 with exactly that token (for the OAuth path).
	bearerMu         sync.RWMutex
	bearer           string
	Host, User, Pass string
	Port             int
	// Roots trusts the server's self-signed certificate.
	Roots *tls.Config
	Mem   *imapmemserver.User
	ln    net.Listener
}

// Start launches a server and registers cleanup.
func Start(t testing.TB, mode Mode) *Server {
	t.Helper()
	cert, roots := testtls.SelfSigned(t)
	mem := imapmemserver.New()
	user := imapmemserver.NewUser("alice@example.com", "s3cret-pass")
	_ = user.Create("INBOX", nil)
	for name, attr := range map[string]imap.MailboxAttr{
		"Sent": imap.MailboxAttrSent, "Drafts": imap.MailboxAttrDrafts, "Trash": imap.MailboxAttrTrash,
		"Archive": imap.MailboxAttrArchive, "Junk": imap.MailboxAttrJunk,
	} {
		_ = user.Create(name, &imap.CreateOptions{SpecialUse: []imap.MailboxAttr{attr}})
	}
	mem.AddUser(user)

	tlsConf := &tls.Config{Certificates: []tls.Certificate{cert}, MinVersion: tls.VersionTLS12}
	srvObj := &Server{}
	opts := &imapserver.Options{
		NewSession: func(*imapserver.Conn) (imapserver.Session, *imapserver.GreetingData, error) {
			return &oauthSession{SessionIMAP4rev2: mem.NewSession().(imapserver.SessionIMAP4rev2), srv: srvObj}, nil, nil
		},
		Caps: imap.CapSet{imap.CapIMAP4rev1: {}, imap.CapIMAP4rev2: {}, imap.CapMove: {}, imap.CapUIDPlus: {}},
	}
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	switch mode {
	case ImplicitTLS:
		ln = tls.NewListener(ln, tlsConf)
		opts.InsecureAuth = false
	case StartTLS:
		opts.TLSConfig = tlsConf
	case PlainOnly:
		opts.InsecureAuth = true // the SERVER would accept cleartext auth; the client must not offer it
	}
	srv := imapserver.New(opts)
	go func() { _ = srv.Serve(ln) }()
	t.Cleanup(func() { _ = srv.Close(); _ = ln.Close() })
	srvObj.Host, srvObj.Port, srvObj.User, srvObj.Pass = "localhost", ln.Addr().(*net.TCPAddr).Port, "alice@example.com", "s3cret-pass"
	srvObj.Roots, srvObj.Mem, srvObj.ln = roots, user, ln
	return srvObj
}

// Deliver appends a raw RFC 5322 message to a folder and returns its UID.
func (s *Server) Deliver(t testing.TB, folder, raw string, flags ...imap.Flag) uint32 {
	t.Helper()
	return s.DeliverAt(t, folder, raw, time.Now(), flags...)
}

// DeliverAt is Deliver with an explicit INTERNALDATE.
func (s *Server) DeliverAt(t testing.TB, folder, raw string, at time.Time, flags ...imap.Flag) uint32 {
	t.Helper()
	raw = strings.ReplaceAll(strings.ReplaceAll(raw, "\r\n", "\n"), "\n", "\r\n")
	d, err := s.Mem.Append(folder, literal(raw), &imap.AppendOptions{Flags: flags, Time: at})
	if err != nil {
		t.Fatalf("deliver to %s: %v", folder, err)
	}
	return uint32(d.UID)
}

// oauthSession adds SASL XOAUTH2 to the in-memory session.
type oauthSession struct {
	imapserver.SessionIMAP4rev2
	srv *Server
}

func (o *oauthSession) AuthenticateMechanisms() []string {
	if o.srv.Bearer() == "" {
		return nil
	}
	return []string{"XOAUTH2"}
}

func (o *oauthSession) Authenticate(mech string) (sasl.Server, error) {
	if mech != "XOAUTH2" || o.srv.Bearer() == "" {
		return nil, errors.New("unsupported mechanism")
	}
	return &xoauthServer{o: o}, nil
}

type xoauthServer struct{ o *oauthSession }

func (x *xoauthServer) Next(resp []byte) ([]byte, bool, error) {
	str := string(resp)
	i := strings.Index(str, "auth=Bearer ")
	if i < 0 {
		return nil, true, errors.New("bad xoauth2")
	}
	tok := str[i+len("auth=Bearer "):]
	if j := strings.IndexByte(tok, 1); j >= 0 {
		tok = tok[:j]
	}
	if tok != x.o.srv.Bearer() {
		return nil, true, errors.New("invalid token")
	}
	if err := x.o.SessionIMAP4rev2.Login(x.o.srv.User, x.o.srv.Pass); err != nil {
		return nil, true, err
	}
	return nil, true, nil
}

// SetBearerToken makes the server accept XOAUTH2 with this token ("" turns it off).
// Guarded, because the server's connection goroutines read it concurrently with the test.
func (s *Server) SetBearerToken(tok string) {
	s.bearerMu.Lock()
	s.bearer = tok
	s.bearerMu.Unlock()
}

// Bearer returns the accepted XOAUTH2 token.
func (s *Server) Bearer() string {
	s.bearerMu.RLock()
	defer s.bearerMu.RUnlock()
	return s.bearer
}
