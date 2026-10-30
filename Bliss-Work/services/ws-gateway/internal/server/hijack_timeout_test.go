package server

import (
	"context"
	"net"
	"net/http"
	"testing"
	"time"

	"github.com/coder/websocket"
)

// TestHijackSurvivesServerWriteTimeout proves, with a real connection rather
// than by re-stating the stdlib/library source reading, that a websocket
// connection accepted (hijacked) off an http.Server survives well past that
// server's configured ReadTimeout/WriteTimeout.
//
// Go's net/http unconditionally clears both read and write deadlines on the
// underlying net.Conn when a handler hijacks it (conn.hijackLocked in
// net/http/server.go calls rwc.SetDeadline(time.Time{})), and
// github.com/coder/websocket never relies on that connection's deadlines
// afterward — Read/Write each install their own context.WithTimeout per call
// (see internal write.go/read.go and this package's writeloop.go). So the
// server's blanket ReadTimeout/WriteTimeout, even set absurdly short here,
// must not kill an open websocket connection.
//
// This test builds a minimal server with the same websocket.Accept call used
// in handleWS, rather than the full handleWS (which requires real auth/JWT
// wiring) — it exercises the same accept/hijack path, just without the
// origin/auth checks that precede it in production.
func TestHijackSurvivesServerWriteTimeout(t *testing.T) {
	const shortTimeout = 250 * time.Millisecond

	mux := http.NewServeMux()
	mux.HandleFunc("/ws", func(w http.ResponseWriter, r *http.Request) {
		c, err := websocket.Accept(w, r, nil)
		if err != nil {
			t.Errorf("accept failed: %v", err)
			return
		}
		defer c.CloseNow()

		for {
			typ, data, err := c.Read(r.Context())
			if err != nil {
				return
			}
			if err := c.Write(r.Context(), typ, data); err != nil {
				return
			}
		}
	})

	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatalf("listen: %v", err)
	}

	srv := &http.Server{
		Handler:      mux,
		ReadTimeout:  shortTimeout,
		WriteTimeout: shortTimeout,
		IdleTimeout:  shortTimeout,
	}
	go srv.Serve(ln)
	defer srv.Close()

	url := "ws://" + ln.Addr().String() + "/ws"

	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()

	conn, _, err := websocket.Dial(ctx, url, nil)
	if err != nil {
		t.Fatalf("dial: %v", err)
	}
	defer conn.CloseNow()

	// Sleep well past (5x) the server's WriteTimeout/ReadTimeout before using
	// the connection. If hijack had NOT cleared the deadlines (or if the
	// websocket library relied on them), the underlying conn would already
	// be dead by now and the round trip below would fail.
	time.Sleep(5 * shortTimeout)

	wctx, wcancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer wcancel()
	if err := conn.Write(wctx, websocket.MessageText, []byte("still alive")); err != nil {
		t.Fatalf("write after timeout window failed (connection was killed): %v", err)
	}

	rctx, rcancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer rcancel()
	typ, data, err := conn.Read(rctx)
	if err != nil {
		t.Fatalf("read after timeout window failed (connection was killed): %v", err)
	}
	if typ != websocket.MessageText || string(data) != "still alive" {
		t.Fatalf("got %v %q, want text %q", typ, data, "still alive")
	}

	conn.Close(websocket.StatusNormalClosure, "")
}
