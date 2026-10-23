package kafka

import (
	"context"
	"errors"
	"fmt"
	"net"
	"net/http"
	"net/http/httptest"
	"testing"

	"github.com/task-board/messaging-svc/internal/crypto"
)

// Failures from the crypto layer, produced by the real Vault Transit client
// against a fake Vault, then wrapped the way the store wraps them.
func TestIsInfrastructureError_CryptoLayer(t *testing.T) {
	status := http.StatusOK
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) { w.WriteHeader(status) }))
	p, err := crypto.NewKMSKEKProvider("vault-transit", "k", srv.URL, "tok", 1)
	if err != nil {
		t.Fatal(err)
	}
	call := func(code int) error {
		status = code
		_, err := p.Unwrap("org", []byte("vault:v1:x"), 1)
		return fmt.Errorf("task assignment mail: %w", err)
	}

	cases := []struct {
		name string
		err  error
		want bool
	}{
		{"vault 503 (sealed/standby)", call(http.StatusServiceUnavailable), true},
		{"vault 403 (token/policy)", call(http.StatusForbidden), true},
		{"vault rejects the ciphertext (400): about the event", call(http.StatusBadRequest), false},
		{"bad ciphertext", fmt.Errorf("x: %w", crypto.ErrCrypto), false},
		{"wrapped net error", fmt.Errorf("x: %w", &net.OpError{Op: "dial", Err: errors.New("refused")}), true},
		{"wrapped deadline", fmt.Errorf("x: %w", context.DeadlineExceeded), true},
	}
	srv.Close() // unreachable vault, last
	cases = append(cases, struct {
		name string
		err  error
		want bool
	}{"vault unreachable", func() error {
		_, err := p.Unwrap("org", []byte("vault:v1:x"), 1)
		return fmt.Errorf("x: %w", err)
	}(), true})

	for _, tc := range cases {
		if got := isInfrastructureError(tc.err); got != tc.want {
			t.Errorf("%s: isInfrastructureError = %v, want %v (%v)", tc.name, got, tc.want, tc.err)
		}
	}
}
