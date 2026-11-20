package api

import (
	"context"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/go-chi/chi/v5"

	"github.com/task-board/messaging-svc/internal/media"
)

// A suspended organization's already-issued signed links must stop working at once.
// store is deliberately nil: if a handler got past the suspension check it would
// dereference it and panic, which is exactly the failure this test exists to catch.
func suspendedServer(t *testing.T, suspendedOrg string) (*Server, *media.Signer) {
	t.Helper()
	sg, err := media.NewSigner(strings.Repeat("k", 48))
	if err != nil {
		t.Fatal(err)
	}
	return &Server{
		signer:       sg,
		orgSuspended: func(_ context.Context, org string) bool { return org == suspendedOrg },
	}, sg
}

func serve(t *testing.T, h http.HandlerFunc, route, url string) *httptest.ResponseRecorder {
	t.Helper()
	r := chi.NewRouter()
	r.Get(route, h)
	rec := httptest.NewRecorder()
	r.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, url, nil))
	return rec
}

func TestSuspendedOrgsSignedLinksAreRefusedBeforeAnyStoreAccess(t *testing.T) {
	s, sg := suspendedServer(t, "org-susp")
	exp := time.Now().Add(time.Hour)
	att := sg.Sign(media.Grant{AttachmentID: "a1", OrgID: "org-susp", UserID: "u1", Exp: exp, Kind: media.KindAttachment})
	rec := sg.Sign(media.Grant{AttachmentID: "r1", OrgID: "org-susp", UserID: "u1", Exp: exp, Kind: media.KindRecording})

	for name, tc := range map[string]struct {
		h          http.HandlerFunc
		route, url string
	}{
		"download":  {s.downloadMedia, "/media/{id}", "/media/a1?t=" + att},
		"preview":   {s.previewMedia, "/media/{id}/preview", "/media/a1/preview?t=" + att},
		"recording": {s.downloadRecording, "/recordings/{id}", "/recordings/r1?t=" + rec},
	} {
		w := serve(t, tc.h, tc.route, tc.url)
		if w.Code != http.StatusForbidden || !strings.Contains(w.Body.String(), "organization suspended") {
			t.Errorf("%s: %d %s", name, w.Code, w.Body.String())
		}
	}
}

func TestDenyIfOrgSuspendedIsOffWhenNoCheckerAndSpecificToTheOrg(t *testing.T) {
	var s Server // no checker wired: never suspended
	w := httptest.NewRecorder()
	if s.denyIfOrgSuspended(w, httptest.NewRequest("GET", "/", nil), "o") {
		t.Fatal("nil checker must not deny")
	}
	s2, _ := suspendedServer(t, "org-susp")
	if s2.denyIfOrgSuspended(httptest.NewRecorder(), httptest.NewRequest("GET", "/", nil), "other-org") {
		t.Fatal("another organization must not be denied")
	}
	if !s2.denyIfOrgSuspended(httptest.NewRecorder(), httptest.NewRequest("GET", "/", nil), "org-susp") {
		t.Fatal("the suspended organization must be denied")
	}
}
