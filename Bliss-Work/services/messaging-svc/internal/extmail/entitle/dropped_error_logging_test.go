package entitle

import (
	"bytes"
	"context"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/task-board/messaging-svc/internal/extmail/exttest"
)

// The revalidator records auth-svc's answer as org state. When that write fails the pass carries on
// (the last known state stays), but the failure must be logged, including the "org gone" branch.
func TestRevalidatorLogsAFailedOrgStateWrite(t *testing.T) {
	for _, tc := range []struct {
		name   string
		status int
		body   string
		want   []string
	}{
		{"org gone", http.StatusNotFound, `{}`, []string{"entitlement: record failed", "org=org-rv", "state=org_gone"}},
		{"ok answer", http.StatusOK, `{"plan":"enterprise","suspended":false,"subscriptionType":"PAID","access":true}`, []string{"entitlement: record failed", "org=org-rv"}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
				w.WriteHeader(tc.status)
				_, _ = w.Write([]byte(tc.body))
			}))
			t.Cleanup(srv.Close)
			st := exttest.OpenStore(t)
			st.Close()
			var buf bytes.Buffer
			r := &Revalidator{Store: st, Auth: &AuthClient{BaseURL: srv.URL, Token: "tok"}, Log: slog.New(slog.NewTextHandler(&buf, nil))}
			r.org(context.Background(), "org-rv") // must return, not panic
			for _, w := range tc.want {
				if !strings.Contains(buf.String(), w) {
					t.Fatalf("log must contain %q, got:\n%s", w, buf.String())
				}
			}
		})
	}
}
