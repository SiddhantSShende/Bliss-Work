package api

import (
	"net/http"
	"net/http/httptest"
	"testing"

	"github.com/go-chi/chi/v5"
)

// The Seen By reads validate their input before they touch the store. A Server
// with no store is enough to prove it: a request that got past validation would
// dereference the nil store and panic, so a clean 400 means it never did.
func seenRouter() http.Handler {
	s := &Server{}
	r := chi.NewRouter()
	r.Get("/channels/{id}/receipts/summary", s.listChannelSeenCounts)
	r.Get("/channels/{id}/messages/{messageId}/seen-by", s.listChannelMessageSeenBy)
	return r
}

const (
	okChannel = "0191a2b3-c4d5-7e6f-8a9b-0c1d2e3f4a5b"
	okMessage = "0191a2b3-c4d5-7e6f-8a9b-0c1d2e3f4a5c"
)

func TestSeenByRejectsBadInputBeforeTheStore(t *testing.T) {
	for _, tc := range []struct{ name, path string }{
		{"bad channel id (counts)", "/channels/nope/receipts/summary?messageIds=" + okMessage},
		{"bad channel id (seen-by)", "/channels/nope/messages/" + okMessage + "/seen-by?status=seen"},
		{"bad message id", "/channels/" + okChannel + "/messages/nope/seen-by?status=seen"},
		{"missing status", "/channels/" + okChannel + "/messages/" + okMessage + "/seen-by"},
		{"unknown status", "/channels/" + okChannel + "/messages/" + okMessage + "/seen-by?status=everyone"},
		{"empty status", "/channels/" + okChannel + "/messages/" + okMessage + "/seen-by?status="},
	} {
		t.Run(tc.name, func(t *testing.T) {
			rec := httptest.NewRecorder()
			seenRouter().ServeHTTP(rec, httptest.NewRequest(http.MethodGet, tc.path, nil))
			if rec.Code != http.StatusBadRequest {
				t.Fatalf("%s: status %d, want 400", tc.path, rec.Code)
			}
		})
	}
}
