// DEFERRED FEATURE — BLISSWORK EXTERNAL MAIL V2
//
// Intentionally retained for future Google/Microsoft SSO email integration.
// External Mail is temporarily disabled.
// DO NOT DELETE as dead code.
// DO NOT REMOVE associated services, interfaces, models, routes,
// migrations, or frontend components.
// Reactivation requires approved External Mail V2 implementation.
// See docs/architecture/DEFERRED_EXTERNAL_MAIL_V2.md.

// Package scan inspects attachment bytes before BlissWork serves them.
//
// Two independent layers, both mandatory:
//
//   - Policy (policy.go): file-type restrictions and signature/MIME validation.
//     Pure, no dependencies; always runs.
//   - A malware scanner (this file: ClamAV over the clamd INSTREAM protocol).
//
// The contract callers rely on is FAIL CLOSED: if the scanner is not configured,
// unreachable, times out, or answers anything other than a clean verdict, the
// attachment is NOT served. "Scanner unavailable" is a verdict of its own
// (Unavailable), never silently mapped to "clean", and nothing in this package
// ever returns Clean without a scanner having said so.
package scan

import (
	"bufio"
	"context"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"net"
	"strings"
	"time"
)

// Verdict is the outcome of scanning one attachment.
type Verdict string

const (
	// Clean: the scanner examined the bytes and found nothing.
	Clean Verdict = "clean"
	// Infected: the scanner matched a signature. Quarantined; never served.
	Infected Verdict = "infected"
	// Unavailable: the scanner could not give a verdict. Never served.
	Unavailable Verdict = "scan_unavailable"
)

// Result of a scan.
type Result struct {
	Verdict   Verdict
	Signature string // matched signature name, when Infected
	Scanner   string // e.g. "clamav"
}

// Scanner examines bytes.
type Scanner interface {
	Scan(ctx context.Context, data []byte) (Result, error)
	// Ping reports whether the scanner is reachable and ready (health checks).
	Ping(ctx context.Context) error
	Name() string
}

// ErrNotConfigured is returned by the nil scanner.
var ErrNotConfigured = errors.New("no malware scanner configured")

// None is the scanner used when none is configured: it can only ever fail closed.
type None struct{}

func (None) Scan(context.Context, []byte) (Result, error) {
	return Result{Verdict: Unavailable}, ErrNotConfigured
}
func (None) Ping(context.Context) error { return ErrNotConfigured }
func (None) Name() string               { return "none" }

// ClamAV talks to a clamd daemon over TCP.
type ClamAV struct {
	Addr string // host:port, e.g. "clamav:3310"
	// Timeout bounds one scan, connect to verdict. Zero → 60s.
	Timeout time.Duration
	// MaxBytes is clamd's StreamMaxLength; larger inputs are refused here rather
	// than letting clamd cut the stream mid-way (which it reports as an error).
	MaxBytes int64
	// Dial overrides net.Dialer (tests).
	Dial func(ctx context.Context, network, addr string) (net.Conn, error)
}

func (c *ClamAV) Name() string { return "clamav" }

func (c *ClamAV) timeout() time.Duration {
	if c.Timeout > 0 {
		return c.Timeout
	}
	return 60 * time.Second
}

func (c *ClamAV) dial(ctx context.Context) (net.Conn, error) {
	d := c.Dial
	if d == nil {
		nd := net.Dialer{Timeout: 5 * time.Second}
		d = nd.DialContext
	}
	conn, err := d(ctx, "tcp", c.Addr)
	if err != nil {
		return nil, err
	}
	_ = conn.SetDeadline(time.Now().Add(c.timeout()))
	return conn, nil
}

// Ping sends PING and expects PONG.
func (c *ClamAV) Ping(ctx context.Context) error {
	conn, err := c.dial(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	if _, err := conn.Write([]byte("zPING\x00")); err != nil {
		return err
	}
	resp, err := readReply(conn)
	if err != nil {
		return err
	}
	if resp != "PONG" {
		return fmt.Errorf("clamd: unexpected ping reply %q", resp)
	}
	return nil
}

const chunk = 64 * 1024

// Scan streams data to clamd with INSTREAM.
func (c *ClamAV) Scan(ctx context.Context, data []byte) (Result, error) {
	fail := Result{Verdict: Unavailable, Scanner: "clamav"}
	if c.MaxBytes > 0 && int64(len(data)) > c.MaxBytes {
		return fail, fmt.Errorf("clamd: %d bytes exceeds StreamMaxLength", len(data))
	}
	conn, err := c.dial(ctx)
	if err != nil {
		return fail, err
	}
	defer conn.Close()
	// Honour ctx cancellation mid-scan.
	stop := context.AfterFunc(ctx, func() { _ = conn.SetDeadline(time.Unix(1, 0)) })
	defer stop()

	if _, err := conn.Write([]byte("zINSTREAM\x00")); err != nil {
		return fail, err
	}
	var hdr [4]byte
	for off := 0; off < len(data); off += chunk {
		end := min(off+chunk, len(data))
		binary.BigEndian.PutUint32(hdr[:], uint32(end-off))
		if _, err := conn.Write(hdr[:]); err != nil {
			return fail, err
		}
		if _, err := conn.Write(data[off:end]); err != nil {
			return fail, err
		}
	}
	binary.BigEndian.PutUint32(hdr[:], 0)
	if _, err := conn.Write(hdr[:]); err != nil {
		return fail, err
	}
	resp, err := readReply(conn)
	if err != nil {
		return fail, err
	}
	return parseReply(resp)
}

func readReply(r io.Reader) (string, error) {
	s, err := bufio.NewReader(io.LimitReader(r, 4096)).ReadString(0)
	if err != nil && !(errors.Is(err, io.EOF) && s != "") {
		return "", fmt.Errorf("clamd reply: %w", err)
	}
	return strings.TrimSpace(strings.TrimRight(s, "\x00\n")), nil
}

// parseReply maps clamd's reply to a verdict. Only an exact "stream: OK" is
// Clean — anything unrecognised (including "ERROR") is Unavailable, never Clean.
func parseReply(resp string) (Result, error) {
	switch {
	case resp == "stream: OK":
		return Result{Verdict: Clean, Scanner: "clamav"}, nil
	case strings.HasPrefix(resp, "stream: ") && strings.HasSuffix(resp, " FOUND"):
		sig := strings.TrimSuffix(strings.TrimPrefix(resp, "stream: "), " FOUND")
		return Result{Verdict: Infected, Signature: sig, Scanner: "clamav"}, nil
	}
	return Result{Verdict: Unavailable, Scanner: "clamav"}, fmt.Errorf("clamd: unexpected reply %q", truncate(resp, 80))
}

func truncate(s string, n int) string {
	if len(s) <= n {
		return s
	}
	return s[:n]
}
