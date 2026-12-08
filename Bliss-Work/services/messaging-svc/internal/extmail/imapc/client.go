// DEFERRED FEATURE — BLISSWORK EXTERNAL MAIL V2
//
// Intentionally retained for future Google/Microsoft SSO email integration.
// External Mail is temporarily disabled.
// DO NOT DELETE as dead code.
// DO NOT REMOVE associated services, interfaces, models, routes,
// migrations, or frontend components.
// Reactivation requires approved External Mail V2 implementation.
// See docs/architecture/DEFERRED_EXTERNAL_MAIL_V2.md.

// Package imapc is the IMAP client behind external mailbox sync.
//
// Structure and the deadline-conn idea follow Aerion internal/imap (Apache-2.0,
// see ../NOTICE.md); the connection and authentication code was rewritten for a
// multi-tenant server:
//
//   - only implicit TLS or STARTTLS exist — there is no plaintext mode;
//   - TLS ≥ 1.2 with full certificate and hostname verification, and no way to
//     supply a custom trust decision;
//   - every dial goes through netguard (SSRF);
//   - credentials are never logged, and neither is the username;
//   - LOGIN/PLAIN is only ever sent after the channel is encrypted.
package imapc

import (
	"context"
	"crypto/tls"
	"errors"
	"fmt"
	"time"

	"github.com/emersion/go-imap/v2"
	"github.com/emersion/go-imap/v2/imapclient"
	"github.com/emersion/go-sasl"

	"github.com/task-board/messaging-svc/internal/extmail/limitconn"
	"github.com/task-board/messaging-svc/internal/extmail/netguard"
)

// Per-operation limits. A server is an adversary (see limitconn): none of these
// is a protocol limit, they are "no honest mailbox needs more than this".
const (
	greetingBytes = 1 << 20
	listBytes     = 16 << 20
	metaBytes     = 32 << 20
	smallBytes    = 1 << 20
	opTime        = 2 * time.Minute
	fetchTime     = 6 * time.Minute

	// MaxFolders and MaxUIDs bound what one mailbox may make us hold.
	MaxFolders   = 2000
	MaxUIDs      = 250000
	maxNameBytes = 1024
)

// begin starts an operation's budget on the socket.
func (c *Client) begin(maxBytes int64, d time.Duration) { c.nc.Begin(maxBytes, d) }

// Security is how the channel is encrypted. There is deliberately no "none".
type Security string

const (
	SecurityTLS      Security = "tls"      // implicit TLS, normally 993
	SecurityStartTLS Security = "starttls" // upgrade on 143; refused if not offered
)

// Sentinel errors callers branch on.
var (
	// ErrAuth: the server rejected the credentials. Permanent until the user acts.
	ErrAuth = errors.New("imap: authentication failed")
	// ErrInsecure: the server could not provide an encrypted channel.
	ErrInsecure = errors.New("imap: secure channel unavailable")
)

// Config describes one connection.
type Config struct {
	Host     string
	Port     int
	Security Security

	Username string
	// Exactly one of Password / AccessToken. AccessToken selects XOAUTH2.
	Password    string
	AccessToken string

	Policy         netguard.Policy
	ConnectTimeout time.Duration // 0 → 20s (includes TLS handshake)
	ReadTimeout    time.Duration // 0 → 60s per read
	WriteTimeout   time.Duration // 0 → 30s per write

	// tlsRoots lets tests trust a self-signed server (see TestTLS). It adds
	// trust anchors; verification itself can never be disabled.
	tlsRoots *tls.Config
}

// TestTLS returns a copy of c that trusts the given client TLS config's roots.
// Test-only seam; kept off the exported field list so production config cannot
// express "skip verification".
func (c Config) TestTLS(roots *tls.Config) Config { c.tlsRoots = roots; return c }

// Client is one authenticated session. Not safe for concurrent use: IMAP is
// one-command-at-a-time per connection, and the sync worker owns it exclusively.
type Client struct {
	c        *imapclient.Client
	nc       *limitconn.Conn // the socket: budgets every operation and can cut an abusive server off mid-literal
	stopCtx  func() bool
	cfg      Config
	selected string
	broken   bool
}

// Broken reports that the connection was deliberately dropped (oversize body)
// and the client must not be reused.
func (c *Client) Broken() bool { return c.broken }

func (cfg Config) tlsConfig() *tls.Config {
	var tc *tls.Config
	if cfg.tlsRoots != nil {
		tc = cfg.tlsRoots.Clone()
	} else {
		tc = &tls.Config{}
	}
	tc.ServerName = cfg.Host
	tc.MinVersion = tls.VersionTLS12
	tc.InsecureSkipVerify = false
	return tc
}

// Dial connects, secures the channel and authenticates.
func Dial(ctx context.Context, cfg Config) (*Client, error) {
	if cfg.Security != SecurityTLS && cfg.Security != SecurityStartTLS {
		return nil, fmt.Errorf("%w: unsupported security %q", ErrInsecure, cfg.Security)
	}
	if (cfg.Password == "") == (cfg.AccessToken == "") {
		return nil, errors.New("imap: exactly one of password or access token is required")
	}
	ct := cfg.ConnectTimeout
	if ct <= 0 {
		ct = 20 * time.Second
	}
	dctx, cancel := context.WithTimeout(ctx, ct)
	defer cancel()

	raw, err := cfg.Policy.Dial(dctx, cfg.Host, cfg.Port)
	if err != nil {
		return nil, err
	}
	rt, wt := cfg.ReadTimeout, cfg.WriteTimeout
	if rt <= 0 {
		rt = 60 * time.Second
	}
	if wt <= 0 {
		wt = 30 * time.Second
	}
	tc := cfg.tlsConfig()
	opts := &imapclient.Options{TLSConfig: tc}

	// The budget wrapper sits UNDER TLS, on the raw socket, so it bounds what the
	// remote end can make us read regardless of what is layered on top.
	lc := limitconn.New(raw, rt, wt)
	lc.Begin(greetingBytes, opTime)
	// Bound by the CALLER's context (not the connect timeout above): when the
	// request is cancelled or the account's time budget expires, the socket is
	// closed, which unblocks any read the protocol library is sitting in.
	stop := context.AfterFunc(ctx, func() { _ = lc.Close() })
	fail := func(err error) (*Client, error) {
		stop()
		_ = lc.Close()
		return nil, err
	}
	var cl *imapclient.Client
	switch cfg.Security {
	case SecurityTLS:
		tconn := tls.Client(lc, tc)
		if err := tconn.HandshakeContext(dctx); err != nil {
			return fail(fmt.Errorf("%w: %v", ErrInsecure, err))
		}
		cl = imapclient.New(tconn, opts)
	case SecurityStartTLS:
		// NewStartTLS issues STARTTLS and fails if the server refuses — there is
		// no path that continues in cleartext (Aerion's SMTP client had one).
		cl, err = imapclient.NewStartTLS(lc, opts)
		if err != nil {
			return fail(fmt.Errorf("%w: %v", ErrInsecure, err))
		}
	}
	if err := cl.WaitGreeting(); err != nil {
		_ = cl.Close()
		return fail(fmt.Errorf("imap greeting: %w", err))
	}
	c := &Client{c: cl, nc: lc, cfg: cfg, stopCtx: stop}
	if err := c.authenticate(); err != nil {
		_ = cl.Close()
		return fail(err)
	}
	return c, nil
}

func (c *Client) authenticate() error {
	var err error
	if c.cfg.AccessToken != "" {
		var x *XOAuth2
		if x, err = NewXOAuth2(c.cfg.Username, c.cfg.AccessToken); err != nil {
			return err
		}
		err = c.c.Authenticate(x)
	} else if c.c.Caps().Has(imap.CapLoginDisabled) {
		// LOGINDISABLED is only legitimate before TLS; after it, a server still
		// advertising it wants SASL. PLAIN over our already-encrypted channel.
		err = c.c.Authenticate(sasl.NewPlainClient("", c.cfg.Username, c.cfg.Password))
	} else {
		err = c.c.Login(c.cfg.Username, c.cfg.Password).Wait()
	}
	if err != nil {
		// The server's text is deliberately not wrapped: some servers echo the
		// username, and this error ends up in logs and in the account status.
		return ErrAuth
	}
	return nil
}

// Close logs out and drops the connection.
func (c *Client) Close() error {
	if c == nil || c.c == nil {
		return nil
	}
	if c.stopCtx != nil {
		c.stopCtx()
	}
	// Logout and close must not hang on a server that has stopped answering.
	c.begin(smallBytes, 10*time.Second)
	_ = c.c.Logout().Wait()
	return c.c.Close()
}

// Folder is one mailbox as listed.
type Folder struct {
	Name       string
	Delimiter  rune
	Role       Role
	Selectable bool
}

// ListFolders returns every mailbox, with roles. A role claimed via SPECIAL-USE
// beats a name-only match for the same role (a stale "Sent" folder created by
// another client must not shadow "[Gmail]/Sent Mail").
func (c *Client) ListFolders() ([]Folder, error) {
	c.begin(listBytes, opTime)
	cmd := c.c.List("", "*", nil)
	type entry struct {
		f       Folder
		special bool
	}
	var es []entry
	for {
		m := cmd.Next()
		if m == nil {
			break
		}
		if len(es) >= MaxFolders || len(m.Mailbox) > maxNameBytes {
			continue // a mailbox this large is not a mailbox; drop the entry, keep reading to stay in protocol
		}
		sel := true
		for _, a := range m.Attrs {
			if a == imap.MailboxAttrNoSelect || a == imap.MailboxAttrNonExistent {
				sel = false
			}
		}
		es = append(es, entry{
			f:       Folder{Name: m.Mailbox, Delimiter: m.Delim, Role: RoleOf(m.Mailbox, m.Delim, m.Attrs), Selectable: sel},
			special: hasSpecialUse(m.Attrs),
		})
	}
	if err := cmd.Close(); err != nil {
		return nil, fmt.Errorf("imap list: %w", err)
	}
	claimed := map[Role]bool{}
	for _, e := range es {
		if e.special {
			claimed[e.f.Role] = true
		}
	}
	out := make([]Folder, 0, len(es))
	for _, e := range es {
		if !e.special && e.f.Role != RoleInbox && e.f.Role != RoleOther && claimed[e.f.Role] {
			e.f.Role = RoleOther
		}
		out = append(out, e.f)
	}
	return out, nil
}

// State is the synchronisation-relevant state of a selected folder.
type State struct {
	UIDValidity   uint32
	UIDNext       uint32
	Exists        uint32
	HighestModSeq uint64
}

// Select opens a folder read-only (EXAMINE) unless write is true. Sync never
// needs write access, and a read-only open cannot mark mail \Seen by accident.
func (c *Client) Select(name string, write bool) (State, error) {
	c.begin(smallBytes, opTime)
	d, err := c.c.Select(name, &imap.SelectOptions{ReadOnly: !write}).Wait()
	if err != nil {
		return State{}, fmt.Errorf("imap select: %w", err)
	}
	c.selected = name
	return State{UIDValidity: d.UIDValidity, UIDNext: uint32(d.UIDNext), Exists: d.NumMessages, HighestModSeq: d.HighestModSeq}, nil
}
