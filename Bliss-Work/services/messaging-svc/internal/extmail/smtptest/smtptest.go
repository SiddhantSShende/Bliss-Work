// Package smtptest runs a real SMTP server (emersion/go-smtp) on loopback so the
// submission client is exercised over genuine sockets, TLS and SASL.
package smtptest

import (
	"crypto/tls"
	"errors"
	"io"
	"net"
	"sync"
	"sync/atomic"
	"testing"

	"github.com/emersion/go-sasl"
	"github.com/emersion/go-smtp"

	"github.com/task-board/messaging-svc/internal/extmail/testtls"
)

// Mode selects how the server offers encryption.
type Mode int

const (
	ImplicitTLS Mode = iota // like port 465
	StartTLS                // like port 587
	PlainOnly               // never offers STARTTLS, and would happily take a cleartext password
)

// Received is one accepted message.
type Received struct {
	From  string
	Rcpts []string
	Data  string
}

// Server is a running test server.
type Server struct {
	Host, User, Pass string
	Port             int
	Roots            *tls.Config

	mu          sync.Mutex
	msgs        []Received
	authTries   int
	lastMech    string
	lastBearer  string
	cleartextOK bool // PlainOnly: allow AUTH on an unencrypted channel

	// DropAfterData: accept (and store) the message, then kill the connection
	// WITHOUT sending the final reply — the one situation SMTP cannot disambiguate.
	DropAfterData atomic.Bool
	// DataReply, when set, is the (non-2xx) reply returned for a message.
	dataReply *smtp.SMTPError
	// OnDataCalls counts DATA commands that reached the server.
	dataCalls atomic.Int64
}

// ReplyToData makes the server answer the end of the next messages with code/text
// (a definitive 4xx/5xx), or with success when code is 0.
func (s *Server) ReplyToData(code int, text string) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if code == 0 {
		s.dataReply = nil
		return
	}
	s.dataReply = &smtp.SMTPError{Code: code, Message: text}
}

// DataCalls is how many messages reached the DATA phase.
func (s *Server) DataCalls() int { return int(s.dataCalls.Load()) }

// Messages returns what was accepted so far.
func (s *Server) Messages() []Received {
	s.mu.Lock()
	defer s.mu.Unlock()
	return append([]Received(nil), s.msgs...)
}

// AuthAttempts is how many times a client tried to authenticate at all.
func (s *Server) AuthAttempts() int { s.mu.Lock(); defer s.mu.Unlock(); return s.authTries }

// LastMech is the SASL mechanism of the latest successful authentication.
func (s *Server) LastMech() string { s.mu.Lock(); defer s.mu.Unlock(); return s.lastMech }

// LastBearer is the OAuth token presented, if XOAUTH2 was used.
func (s *Server) LastBearer() string { s.mu.Lock(); defer s.mu.Unlock(); return s.lastBearer }

type backend struct{ s *Server }

func (b backend) NewSession(c *smtp.Conn) (smtp.Session, error) {
	return &session{s: b.s, conn: c}, nil
}

type session struct {
	s     *Server
	conn  *smtp.Conn
	from  string
	rcpts []string
}

func (x *session) AuthMechanisms() []string { return []string{sasl.Plain, "XOAUTH2"} }

func (x *session) Auth(mech string) (sasl.Server, error) {
	x.s.mu.Lock()
	x.s.authTries++
	x.s.mu.Unlock()
	switch mech {
	case sasl.Plain:
		return sasl.NewPlainServer(func(_, user, pass string) error {
			if user != x.s.User || pass != x.s.Pass {
				return errors.New("bad credentials")
			}
			x.s.mu.Lock()
			x.s.lastMech = "PLAIN"
			x.s.mu.Unlock()
			return nil
		}), nil
	case "XOAUTH2":
		return &xoauthServer{x.s}, nil
	}
	return nil, errors.New("unsupported")
}

type xoauthServer struct{ s *Server }

func (x *xoauthServer) Next(resp []byte) ([]byte, bool, error) {
	// "user=U\x01auth=Bearer T\x01\x01"
	const pre = "auth=Bearer "
	str := string(resp)
	i := indexOf(str, pre)
	if i < 0 {
		return nil, true, errors.New("bad xoauth2")
	}
	tok := str[i+len(pre):]
	if j := indexOf(tok, "\x01"); j >= 0 {
		tok = tok[:j]
	}
	x.s.mu.Lock()
	x.s.lastMech, x.s.lastBearer = "XOAUTH2", tok
	x.s.mu.Unlock()
	if tok != "good-token" {
		return nil, true, errors.New("invalid token")
	}
	return nil, true, nil
}

func indexOf(s, sub string) int {
	for i := 0; i+len(sub) <= len(s); i++ {
		if s[i:i+len(sub)] == sub {
			return i
		}
	}
	return -1
}

func (x *session) Reset()        { x.from, x.rcpts = "", nil }
func (x *session) Logout() error { return nil }
func (x *session) Mail(from string, _ *smtp.MailOptions) error {
	x.from = from
	return nil
}
func (x *session) Rcpt(to string, _ *smtp.RcptOptions) error {
	x.rcpts = append(x.rcpts, to)
	return nil
}
func (x *session) Data(r io.Reader) error {
	b, err := io.ReadAll(r)
	if err != nil {
		return err
	}
	x.s.dataCalls.Add(1)
	x.s.mu.Lock()
	reply := x.s.dataReply
	if reply == nil {
		x.s.msgs = append(x.s.msgs, Received{From: x.from, Rcpts: x.rcpts, Data: string(b)})
	}
	x.s.mu.Unlock()
	if reply != nil {
		return reply
	}
	if x.s.DropAfterData.Load() {
		// The message is stored (accepted), then the line goes dead before the 250.
		_ = x.conn.Conn().Close()
	}
	return nil
}

// Start launches a server and registers cleanup.
func Start(t testing.TB, mode Mode) *Server {
	t.Helper()
	cert, roots := testtls.SelfSigned(t)
	tlsConf := &tls.Config{Certificates: []tls.Certificate{cert}, MinVersion: tls.VersionTLS12}
	s := &Server{Host: "localhost", User: "alice@example.com", Pass: "s3cret-pass", Roots: roots}
	srv := smtp.NewServer(backend{s})
	srv.Domain = "localhost"
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	switch mode {
	case ImplicitTLS:
		ln = tls.NewListener(ln, tlsConf)
	case StartTLS:
		srv.TLSConfig = tlsConf
	case PlainOnly:
		srv.AllowInsecureAuth = true
		s.cleartextOK = true
	}
	s.Port = ln.Addr().(*net.TCPAddr).Port
	go func() { _ = srv.Serve(ln) }()
	t.Cleanup(func() { _ = srv.Close() })
	return s
}
