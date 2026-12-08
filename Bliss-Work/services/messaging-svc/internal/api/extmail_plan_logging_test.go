package api

import (
	"bytes"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/task-board/messaging-svc/internal/auth"
	"github.com/task-board/messaging-svc/internal/config"
	"github.com/task-board/messaging-svc/internal/extmail/exttest"
)

// recordPlan stores the JWT plan claim as a hint. If that write fails the request must carry on
// (auth-svc stays authoritative) but the failure must be logged, and the throttle must still hold so a
// broken database does not turn into one log line per request.
func TestRecordPlanLogsAFailedHintWriteAndStaysThrottled(t *testing.T) {
	st := exttest.OpenStore(t)
	st.Close()
	var buf bytes.Buffer
	s := NewServer(st, nil, slog.New(slog.NewTextHandler(&buf, nil)), nil, nil, config.MediaConfig{}, config.MapsConfig{}, nil)
	r := httptest.NewRequest(http.MethodGet, "/api/v1/mail/ext/accounts", nil)
	c := &auth.Claims{UserID: "u-1", OrgID: "org-plan-log", Plan: "enterprise"}

	s.recordPlan(r, c)
	out := buf.String()
	for _, want := range []string{"level=WARN", "extmail: record jwt plan hint failed", "org=org-plan-log"} {
		if !strings.Contains(out, want) {
			t.Fatalf("log must contain %q, got:\n%s", want, out)
		}
	}
	buf.Reset()
	s.recordPlan(r, c) // within the one-minute throttle: no second write, no second line
	if buf.Len() != 0 {
		t.Fatalf("throttled call must not write or log, got:\n%s", buf.String())
	}
	buf.Reset()
	s.recordPlan(r, &auth.Claims{UserID: "u-1", OrgID: "org-no-plan"}) // no plan claim: nothing to record
	if buf.Len() != 0 {
		t.Fatalf("empty plan must be ignored, got:\n%s", buf.String())
	}
}
