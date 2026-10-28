package httpapi

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"encoding/json"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"testing"
	"time"

	"github.com/google/uuid"
	"github.com/lestrrat-go/jwx/v2/jwa"
	"github.com/lestrrat-go/jwx/v2/jwk"
	"github.com/lestrrat-go/jwx/v2/jwt"
	"github.com/task-board/notification-svc/internal/auth"
	"github.com/task-board/notification-svc/internal/db"
)

// The registration response must tell the app whether this deployment can really send a push: a stored
// token proves nothing about delivery, and an app that believes push works stops announcing messages
// itself while backgrounded. Real router, real JWT verification, real Postgres.
func TestRegisterDeviceReportsWhetherPushCanBeSent(t *testing.T) {
	dsn := os.Getenv("NOTIFICATION_TEST_DATABASE_URL")
	if dsn == "" {
		t.Skip("NOTIFICATION_TEST_DATABASE_URL not set")
	}
	ctx := context.Background()
	pool, err := db.Connect(ctx, dsn)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(pool.Close)
	if err := db.Migrate(ctx, pool); err != nil {
		t.Fatal(err)
	}

	pub, priv, _ := ed25519.GenerateKey(rand.Reader)
	pubKey, _ := jwk.FromRaw(pub)
	_ = pubKey.Set(jwk.KeyIDKey, "k1")
	_ = pubKey.Set(jwk.AlgorithmKey, jwa.EdDSA)
	set := jwk.NewSet()
	_ = set.AddKey(pubKey)
	jwks := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) { _ = json.NewEncoder(w).Encode(set) }))
	t.Cleanup(jwks.Close)
	verifier, err := auth.NewVerifier(ctx, jwks.URL, testIssuer)
	if err != nil {
		t.Fatal(err)
	}
	signKey, _ := jwk.FromRaw(priv)
	_ = signKey.Set(jwk.KeyIDKey, "k1")

	server := New(pool, verifier, "", slog.New(slog.NewTextHandler(io.Discard, nil)))
	api := httptest.NewServer(server.Router())
	t.Cleanup(api.Close)

	userID, orgID := uuid.NewString(), uuid.NewString()
	tok, _ := jwt.NewBuilder().Issuer(testIssuer).Subject(userID).Expiration(time.Now().Add(time.Hour)).Claim("org_id", orgID).Build()
	signed, err := jwt.Sign(tok, jwt.WithKey(jwa.EdDSA, signKey))
	if err != nil {
		t.Fatal(err)
	}
	register := func() (int, map[string]any) {
		body, _ := json.Marshal(map[string]string{"deviceId": "device-" + userID[:8], "token": strings.Repeat("t", 64), "platform": "android"})
		req, _ := http.NewRequest(http.MethodPost, api.URL+"/api/v1/devices", bytes.NewReader(body))
		req.Header.Set("Authorization", "Bearer "+string(signed))
		resp, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		defer resp.Body.Close()
		var out map[string]any
		_ = json.NewDecoder(resp.Body).Decode(&out)
		return resp.StatusCode, out
	}

	// No FCM service account configured (the default): the token is stored, but nothing can be sent.
	code, out := register()
	if code != http.StatusOK || out["pushEnabled"] != false {
		t.Fatalf("push not configured: got %d %v, want 200 {pushEnabled:false}", code, out)
	}
	server.SetPushEnabled(true)
	code, out = register()
	if code != http.StatusOK || out["pushEnabled"] != true {
		t.Fatalf("push configured: got %d %v, want 200 {pushEnabled:true}", code, out)
	}
}
