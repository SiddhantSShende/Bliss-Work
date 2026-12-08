// DEFERRED FEATURE — BLISSWORK EXTERNAL MAIL V2
//
// Intentionally retained for future Google/Microsoft SSO email integration.
// External Mail is temporarily disabled.
// DO NOT DELETE as dead code.
// DO NOT REMOVE associated services, interfaces, models, routes,
// migrations, or frontend components.
// Reactivation requires approved External Mail V2 implementation.
// See docs/architecture/DEFERRED_EXTERNAL_MAIL_V2.md.

// Package limitconn bounds what a REMOTE, HOSTILE mail server can make us read.
//
// A tenant chooses the host they connect a mailbox to, so the server on the other
// end is an adversary, not a partner. Per-read deadlines (re-armed on every Read)
// do not stop a server that sends one byte every 59 seconds, and neither IMAP nor
// SMTP client libraries cap the size of a line or a literal they buffer. This
// wrapper gives every operation a byte budget AND an absolute deadline; exceeding
// either fails the read, which tears the connection down.
package limitconn

import (
	"errors"
	"net"
	"sync/atomic"
	"time"
)

// ErrBudget is returned when an operation read more than it was allowed to.
var ErrBudget = errors.New("remote server exceeded the read budget")

// Conn is a net.Conn with a per-operation read budget and deadline.
type Conn struct {
	net.Conn
	idle, write time.Duration
	remaining   atomic.Int64
	deadline    atomic.Int64 // unix nanos; 0 = none
}

// New wraps c. idle is the longest a single Read may wait; write the same for Write.
func New(c net.Conn, idle, write time.Duration) *Conn {
	x := &Conn{Conn: c, idle: idle, write: write}
	x.remaining.Store(1 << 62)
	return x
}

// Begin starts a new operation: at most maxBytes may be read and it must finish
// within maxTime. Safe to call from the goroutine that issues commands while a
// decoder goroutine is reading.
func (c *Conn) Begin(maxBytes int64, maxTime time.Duration) {
	c.remaining.Store(maxBytes)
	c.deadline.Store(time.Now().Add(maxTime).UnixNano())
}

func (c *Conn) Read(b []byte) (int, error) {
	rem := c.remaining.Load()
	if rem <= 0 {
		return 0, ErrBudget
	}
	d := time.Now().Add(c.idle)
	if abs := c.deadline.Load(); abs != 0 {
		if t := time.Unix(0, abs); t.Before(d) {
			d = t
		}
	}
	if c.idle > 0 || c.deadline.Load() != 0 {
		if err := c.Conn.SetReadDeadline(d); err != nil {
			return 0, err
		}
	}
	if int64(len(b)) > rem {
		b = b[:rem]
	}
	n, err := c.Conn.Read(b)
	c.remaining.Add(-int64(n))
	return n, err
}

func (c *Conn) Write(b []byte) (int, error) {
	if c.write > 0 {
		if err := c.Conn.SetWriteDeadline(time.Now().Add(c.write)); err != nil {
			return 0, err
		}
	}
	return c.Conn.Write(b)
}
