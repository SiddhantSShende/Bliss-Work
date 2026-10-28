package crypto

import (
	"errors"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

// A Vault outage must be distinguishable from a ciphertext Vault rejects, so a
// consumer retries the first for as long as it lasts and does not park the event.
func TestKMSTransitErrors_OutageIsUnavailableButBadCiphertextIsNot(t *testing.T) {
	status := http.StatusOK
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		w.WriteHeader(status)
	}))
	defer srv.Close()
	p, err := NewKMSKEKProvider("vault-transit", "k", srv.URL, "tok", 1)
	if err != nil {
		t.Fatal(err)
	}

	for _, tc := range []struct {
		code        int
		unavailable bool
	}{
		{http.StatusServiceUnavailable, true}, // sealed / standby
		{http.StatusInternalServerError, true},
		{http.StatusTooManyRequests, true},
		{http.StatusForbidden, true},   // token / policy
		{http.StatusBadRequest, false}, // Vault rejects this ciphertext itself
	} {
		status = tc.code
		_, err := p.Unwrap("org", []byte("vault:v1:x"), 1)
		if !errors.Is(err, ErrCrypto) {
			t.Fatalf("status %d: %v is not ErrCrypto", tc.code, err)
		}
		if got := errors.Is(err, ErrUnavailable); got != tc.unavailable {
			t.Errorf("status %d: ErrUnavailable = %v, want %v", tc.code, got, tc.unavailable)
		}
	}

	// Connection refused: the transport error stays in the chain, its text (which
	// carries the Vault URL) does not leak into the message.
	addr := srv.URL
	srv.Close()
	_, err = p.Unwrap("org", []byte("vault:v1:x"), 1)
	var ne net.Error
	if !errors.Is(err, ErrUnavailable) || !errors.Is(err, ErrCrypto) || !errors.As(err, &ne) {
		t.Fatalf("unreachable vault: %v; want ErrUnavailable+ErrCrypto with a net.Error in the chain", err)
	}
	if strings.Contains(err.Error(), strings.TrimPrefix(addr, "http://")) {
		t.Fatalf("error text leaks the vault address: %q", err)
	}
}

// Failures that are about the data stay permanent.
func TestPermanentCryptoErrorsAreNotUnavailable(t *testing.T) {
	for _, err := range []error{
		cryptoErrf("decrypt failed"),
		cryptoErrf("ciphertext too short"),
		cryptoErrf("no DEK for org %s version %d (crypto-shredded?)", "o", 1),
	} {
		if errors.Is(err, ErrUnavailable) {
			t.Errorf("%v classified unavailable", err)
		}
	}
}
