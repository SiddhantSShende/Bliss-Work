package smtpc

import (
	"bufio"
	"crypto/tls"
	"net"
	"strings"
	"testing"

	"github.com/task-board/messaging-svc/internal/extmail/smtptest"
	"github.com/task-board/messaging-svc/internal/extmail/testtls"
)

// scriptedServer is a minimal implicit-TLS SMTP server that accepts one message and
// then misbehaves at the very end: it gives the final reply `final`, and answers QUIT
// with `quit` ("" = hang up without any reply). go-smtp cannot be told to do this, and
// these two moments are exactly where a duplicate send used to be born.
func scriptedServer(t *testing.T, final, quit string) *smtptest.Server {
	t.Helper()
	cert, roots := testtls.SelfSigned(t)
	ln, err := tls.Listen("tcp", "127.0.0.1:0", &tls.Config{Certificates: []tls.Certificate{cert}, MinVersion: tls.VersionTLS12})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = ln.Close() })
	go func() {
		conn, err := ln.Accept()
		if err != nil {
			return
		}
		defer conn.Close()
		r, w := bufio.NewReader(conn), func(s string) { _, _ = conn.Write([]byte(s + "\r\n")) }
		w("220 localhost ready")
		for {
			line, err := r.ReadString('\n')
			if err != nil {
				return
			}
			switch cmd := strings.ToUpper(strings.TrimSpace(line)); {
			case strings.HasPrefix(cmd, "EHLO"):
				w("250-localhost")
				w("250 AUTH PLAIN")
			case strings.HasPrefix(cmd, "AUTH"):
				w("235 ok")
			case strings.HasPrefix(cmd, "MAIL"), strings.HasPrefix(cmd, "RCPT"):
				w("250 ok")
			case cmd == "DATA":
				w("354 go")
				for {
					l, err := r.ReadString('\n')
					if err != nil {
						return
					}
					if l == ".\r\n" {
						break
					}
				}
				w(final)
			case cmd == "QUIT":
				if quit != "" {
					w(quit)
				}
				return
			default:
				w("500 no")
			}
		}
	}()
	return &smtptest.Server{Host: "localhost", Port: ln.Addr().(*net.TCPAddr).Port, User: "alice@example.com", Pass: "s3cret-pass", Roots: roots}
}

// The server has accepted the message. Whatever happens to QUIT afterwards must not
// read as a failure: the sender would classify it as retryable and send the message again.
func TestAcceptedMessageIsASuccessEvenIfQuitFails(t *testing.T) {
	for name, quit := range map[string]string{
		"hang up without 221": "",
		"unexpected reply":    "500 what",
	} {
		t.Run(name, func(t *testing.T) {
			s := scriptedServer(t, "250 2.0.0 queued as abc", quit)
			rec, err := sendRaw(t, cfgFor(s, SecurityTLS), Hooks{})
			if err != nil {
				t.Fatalf("an ACCEPTED message was reported as failed (%v): the sender would retry and duplicate it", err)
			}
			if rec.Code != 250 || !strings.Contains(rec.Text, "queued as abc") {
				t.Fatalf("the acceptance was not recorded: %+v", rec)
			}
		})
	}
}

// RFC 5321: any 2xx to the end-of-data is acceptance. A server answering 251 has taken the message.
func TestAnyFinal2xxCountsAsAcceptance(t *testing.T) {
	s := scriptedServer(t, "251 2.0.0 accepted", "221 bye")
	rec, err := sendRaw(t, cfgFor(s, SecurityTLS), Hooks{})
	if err != nil {
		t.Fatalf("a 251 final reply was treated as a failure (%v)", err)
	}
	if rec.Code != 251 {
		t.Fatalf("code %d", rec.Code)
	}
}

// And a definitive refusal is still a refusal.
func TestFinal5xxIsStillPermanentFailure(t *testing.T) {
	s := scriptedServer(t, "554 5.7.1 rejected", "221 bye")
	if _, err := sendRaw(t, cfgFor(s, SecurityTLS), Hooks{}); err == nil || !strings.Contains(err.Error(), "554") {
		t.Fatalf("want a permanent failure, got %v", err)
	}
}
