package service

import (
	"context"
	"testing"
	"time"

	"github.com/task-board/messaging-svc/internal/extmail/imapc"
)

// imapOpen opens an independent IMAP session — "another client" / the provider's
// own view — to check what really happened on the server.
func imapOpen(t *testing.T, e *env) *imapc.Client {
	t.Helper()
	c, err := imapc.Dial(context.Background(), imapc.Config{Host: e.imap.Host, Port: e.imap.Port, Security: imapc.SecurityTLS,
		Username: e.imap.User, Password: e.imap.Pass, Policy: e.svc.Policy}.TestTLS(e.imap.Roots))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = c.Close() })
	return c
}

func timeZero() time.Time { return time.Time{} }
