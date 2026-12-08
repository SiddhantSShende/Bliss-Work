// DEFERRED FEATURE — BLISSWORK EXTERNAL MAIL V2
//
// Intentionally retained for future Google/Microsoft SSO email integration.
// External Mail is temporarily disabled.
// DO NOT DELETE as dead code.
// DO NOT REMOVE associated services, interfaces, models, routes,
// migrations, or frontend components.
// Reactivation requires approved External Mail V2 implementation.
// See docs/architecture/DEFERRED_EXTERNAL_MAIL_V2.md.

// Package smtpc submits mail through a member's own SMTP server.
//
// Derived in approach from Aerion internal/smtp (Apache-2.0, see ../NOTICE.md),
// with its one dangerous behaviour reversed: Aerion's Connect logged
// "STARTTLS not supported by server" and CONTINUED, then authenticated — the
// password crossed the network in cleartext whenever a server (or an attacker
// stripping the capability from EHLO) declined to offer STARTTLS. Here a missing
// STARTTLS is a hard failure, and credentials are only ever sent after the
// channel is encrypted.
package smtpc

import (
	"context"
	"crypto/tls"
	"errors"
	"fmt"
	"net"
	"net/smtp"
	"net/textproto"
	"strings"
	"time"

	"github.com/task-board/messaging-svc/internal/extmail/limitconn"
	"github.com/task-board/messaging-svc/internal/extmail/netguard"
)

// maxReplyBytes bounds everything a submission server may send us in one
// transaction. SMTP replies are a few hundred bytes; net/smtp has no line-length
// cap of its own, so an endless "220-aaaa…" banner would otherwise be buffered.
const maxReplyBytes = 1 << 20

// Security is how the channel is encrypted. There is deliberately no "none".
type Security string

const (
	SecurityTLS      Security = "tls"      // implicit TLS, normally 465
	SecurityStartTLS Security = "starttls" // upgrade, normally 587; required
)

// Errors callers branch on.
var (
	ErrInsecure  = errors.New("smtp: secure channel unavailable")
	ErrAuth      = errors.New("smtp: authentication failed")
	ErrTemporary = errors.New("smtp: temporary failure") // 4xx — retry later
	ErrPermanent = errors.New("smtp: permanent failure") // 5xx — never retry
	// ErrAmbiguous: the message body was fully sent but the connection failed before
	// the server's final reply arrived. The server MAY have accepted it. SMTP offers
	// no way to find out from this side, so the caller must not blindly retry.
	ErrAmbiguous = errors.New("smtp: delivery outcome unknown")
)

// Receipt is what the provider said about a submission.
type Receipt struct {
	// Code and Text are the server's final reply to the end of the message ("250 2.0.0 OK queued as …").
	Code int
	Text string
	// DataStarted is true once the DATA phase began, i.e. from the moment the server
	// could have received the message.
	DataStarted bool
}

// Hooks lets the caller observe the submission.
type Hooks struct {
	// BeforeData runs immediately BEFORE the DATA command. A caller uses it to
	// durably record "this message may now be in the provider's hands" so a crash
	// after this point is recoverable as "ambiguous" rather than "never sent". If it
	// returns an error the transaction is aborted before DATA — nothing was sent.
	BeforeData func() error
}

// Config describes one submission.
type Config struct {
	Host     string
	Port     int
	Security Security

	Username string
	// Exactly one of Password / AccessToken (XOAUTH2).
	Password    string
	AccessToken string

	Policy  netguard.Policy
	Timeout time.Duration // whole transaction; 0 → 60s

	tlsRoots *tls.Config
}

// TestTLS adds trust anchors for a test server (never disables verification).
func (c Config) TestTLS(roots *tls.Config) Config { c.tlsRoots = roots; return c }

func (c Config) tlsConfig() *tls.Config {
	var tc *tls.Config
	if c.tlsRoots != nil {
		tc = c.tlsRoots.Clone()
	} else {
		tc = &tls.Config{}
	}
	tc.ServerName = c.Host
	tc.MinVersion = tls.VersionTLS12
	tc.InsecureSkipVerify = false
	return tc
}

type xoauth2 struct{ user, token string }

func (a xoauth2) Start(s *smtp.ServerInfo) (string, []byte, error) {
	if !s.TLS {
		return "", nil, ErrInsecure
	}
	return "XOAUTH2", []byte("user=" + a.user + "\x01auth=Bearer " + a.token + "\x01\x01"), nil
}

func (a xoauth2) Next(_ []byte, more bool) ([]byte, error) {
	if more {
		return []byte{}, nil // provider error JSON; acknowledge, server then fails the exchange
	}
	return nil, nil
}

// Send submits raw (a complete RFC 5322 message) from → rcpts.
func Send(ctx context.Context, cfg Config, from string, rcpts []string, raw []byte) error {
	_, err := SendWithReceipt(ctx, cfg, from, rcpts, raw, Hooks{})
	return err
}

// SendWithReceipt is Send plus the provider's reply and the BeforeData hook. The
// error classes are exact about what is KNOWN:
//
//	ErrAuth / ErrInsecure / ErrTemporary (4xx at any step, including to the final
//	reply) / ErrPermanent (5xx) / anything before DATA   → the server did NOT accept it.
//	ErrAmbiguous                                         → it may have.
func SendWithReceipt(ctx context.Context, cfg Config, from string, rcpts []string, raw []byte, h Hooks) (*Receipt, error) {
	if _, err := ParseAddress(from); err != nil {
		return nil, err
	}
	if len(rcpts) == 0 {
		return nil, errors.New("smtp: no recipients")
	}
	rec := &Receipt{}
	return rec, run(ctx, cfg, from, rcpts, raw, h, rec)
}

// run is the shared transaction: dial, secure, authenticate, and — when there is
// something to send — MAIL/RCPT/DATA.
func run(ctx context.Context, cfg Config, from string, rcpts []string, raw []byte, h Hooks, rec *Receipt) error {
	if cfg.Security != SecurityTLS && cfg.Security != SecurityStartTLS {
		return fmt.Errorf("%w: unsupported security %q", ErrInsecure, cfg.Security)
	}
	if (cfg.Password == "") == (cfg.AccessToken == "") {
		return errors.New("smtp: exactly one of password or access token is required")
	}
	for _, r := range rcpts {
		if _, err := ParseAddress(r); err != nil {
			return err
		}
	}
	timeout := cfg.Timeout
	if timeout <= 0 {
		timeout = 60 * time.Second
	}
	ctx, cancel := context.WithTimeout(ctx, timeout)
	defer cancel()

	raw0, err := cfg.Policy.Dial(ctx, cfg.Host, cfg.Port)
	if err != nil {
		return err
	}
	deadline, _ := ctx.Deadline()
	lc := limitconn.New(raw0, 30*time.Second, 30*time.Second)
	lc.Begin(maxReplyBytes, time.Until(deadline))
	// Cancelling the request tears the socket down, whatever the library is doing.
	stop := context.AfterFunc(ctx, func() { _ = lc.Close() })
	defer stop()
	tc := cfg.tlsConfig()

	var conn net.Conn = lc
	if cfg.Security == SecurityTLS {
		t := tls.Client(lc, tc)
		if err := t.HandshakeContext(ctx); err != nil {
			lc.Close()
			return fmt.Errorf("%w: %v", ErrInsecure, err)
		}
		conn = t // must stay a *tls.Conn so net/smtp knows the channel is encrypted
	}
	c, err := smtp.NewClient(conn, cfg.Host)
	if err != nil {
		conn.Close()
		return classify(err)
	}
	defer c.Close()

	if cfg.Security == SecurityStartTLS {
		if ok, _ := c.Extension("STARTTLS"); !ok {
			return fmt.Errorf("%w: server does not offer STARTTLS", ErrInsecure)
		}
		if err := c.StartTLS(tc); err != nil {
			return fmt.Errorf("%w: %v", ErrInsecure, err)
		}
	}

	var auth smtp.Auth
	if cfg.AccessToken != "" {
		auth = xoauth2{cfg.Username, cfg.AccessToken}
	} else {
		auth = smtp.PlainAuth("", cfg.Username, cfg.Password, cfg.Host)
	}
	if err := c.Auth(auth); err != nil {
		var pe *textproto.Error
		if errors.As(err, &pe) && (pe.Code == 535 || pe.Code == 534 || pe.Code == 530 || pe.Code == 454) {
			return ErrAuth
		}
		return classify(err)
	}
	if raw == nil {
		return c.Quit() // Verify: authenticated, nothing to send
	}
	if err := c.Mail(from); err != nil {
		return classify(err)
	}
	for _, r := range rcpts {
		if err := c.Rcpt(r); err != nil {
			return classify(err)
		}
	}
	if h.BeforeData != nil {
		if err := h.BeforeData(); err != nil {
			return fmt.Errorf("%w: could not record the send", ErrTemporary)
		}
	}
	rec.DataStarted = true
	// DATA is driven by hand (rather than c.Data()) because net/smtp discards the
	// server's final reply, and that reply is exactly what proves acceptance.
	id, err := c.Text.Cmd("DATA")
	if err != nil {
		return classify(err) // the command never reached the server: not accepted
	}
	c.Text.StartResponse(id)
	_, _, err = c.Text.ReadResponse(354)
	c.Text.EndResponse(id)
	if err != nil {
		return classify(err) // refused or the connection died before the body: not accepted
	}
	dw := c.Text.DotWriter()
	if _, err := dw.Write(raw); err != nil {
		return classify(err) // the end-of-data marker was never sent, so the server cannot have accepted it
	}
	if err := dw.Close(); err != nil {
		return fmt.Errorf("%w: %v", ErrAmbiguous, err) // the terminator may or may not have arrived
	}
	// Any 2xx is acceptance (RFC 5321 §4.2.1); servers legitimately answer 250 only,
	// but treating another 2xx as an error would re-queue a message they accepted.
	code, text, err := c.Text.ReadResponse(2)
	if err != nil {
		var pe *textproto.Error
		if errors.As(err, &pe) {
			return classify(err) // a definitive reply (4xx/5xx): the server answered, and said no
		}
		return fmt.Errorf("%w: %v", ErrAmbiguous, err) // the body was delivered; the verdict was lost
	}
	rec.Code, rec.Text = code, sanitizeReply(text)
	// The server has ACCEPTED the message; nothing after this may turn that into a
	// failure. A QUIT that errors, times out or is answered oddly would otherwise
	// surface as a network error, be classified as retryable and send a duplicate.
	_ = c.Quit()
	return nil
}

// classify maps an SMTP reply to a retry decision. Anything that is not a
// definitive 5xx is treated as temporary: re-sending after a network blip is
// right, whereas dropping a mail because a connection reset looked "final" is not.
func classify(err error) error {
	var pe *textproto.Error
	if errors.As(err, &pe) {
		if pe.Code >= 500 {
			return fmt.Errorf("%w: %d", ErrPermanent, pe.Code)
		}
		return fmt.Errorf("%w: %d", ErrTemporary, pe.Code)
	}
	return fmt.Errorf("%w: %v", ErrTemporary, err)
}

// Verify connects, secures the channel and authenticates, then quits without
// sending anything. Used when a mailbox is connected, so a wrong SMTP host or
// password is reported then — not the first time the member tries to send.
func Verify(ctx context.Context, cfg Config) error {
	return run(ctx, cfg, "", nil, nil, Hooks{}, &Receipt{})
}

// sanitizeReply bounds and cleans a server's reply text before it is stored.
func sanitizeReply(s string) string {
	s = strings.Map(func(r rune) rune {
		if r < 0x20 && r != '\n' || r == 0x7f {
			return -1
		}
		return r
	}, strings.ToValidUTF8(s, ""))
	if len(s) > 300 {
		s = s[:300]
	}
	return strings.TrimSpace(s)
}
