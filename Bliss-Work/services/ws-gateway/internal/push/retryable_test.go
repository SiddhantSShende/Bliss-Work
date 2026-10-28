package push

import (
	"context"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"testing"
)

func TestRetryable(t *testing.T) {
	for _, tc := range []struct {
		name string
		err  error
		want bool
	}{
		{"nil", nil, false},
		{"503", &StatusError{Status: 503}, true},
		{"500", &StatusError{Status: 500}, true},
		{"429", &StatusError{Status: 429}, true},
		{"wrapped 502", fmt.Errorf("x: %w", &StatusError{Status: 502}), true},
		{"401 rejected credential", &StatusError{Status: 401}, false},
		{"403", &StatusError{Status: 403}, false},
		{"413 oversize", &StatusError{Status: 413}, false},
		{"transport failure", errors.New("dial tcp: connection refused"), true},
		{"deadline", context.DeadlineExceeded, true},
		{"cancelled", context.Canceled, false},
		{"local marshal error", fmt.Errorf("push: marshal: %w", permanentError{io.ErrUnexpectedEOF}), false},
	} {
		if got := Retryable(tc.err); got != tc.want {
			t.Errorf("%s: Retryable = %v, want %v", tc.name, got, tc.want)
		}
	}
}

// The error text is unchanged from before StatusError existed, so nothing that
// logs or matches it notices.
func TestStatusError_KeepsItsMessage(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) { w.WriteHeader(503) }))
	defer srv.Close()
	c := NewClient("tok", CallerDeliverySvc)
	_, err := c.Push(context.Background(), srv.URL, []Delivery{{UserID: "u", Payload: []byte(`{}`)}})
	var se *StatusError
	if !errors.As(err, &se) || se.Status != 503 {
		t.Fatalf("err = %v, want a *StatusError 503", err)
	}
	if want := fmt.Sprintf("push to %s: status 503", srv.URL); err.Error() != want {
		t.Fatalf("message %q, want %q", err.Error(), want)
	}
	if !Retryable(err) {
		t.Fatal("a 503 from a real response must be retryable")
	}
}
