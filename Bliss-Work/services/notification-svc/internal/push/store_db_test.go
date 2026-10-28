package push

import (
	"context"
	"os"
	"testing"

	"github.com/google/uuid"
	"github.com/task-board/notification-svc/internal/db"
)

func testStore(t *testing.T) (*Store, context.Context) {
	t.Helper()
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
	return NewStore(pool), ctx
}

func dev(user, deviceID, token string) Device {
	return Device{OrgID: uuid.NewString(), UserID: user, DeviceID: deviceID, Token: token, Platform: "android", AppVersion: "0.1.0"}
}

func TestRegisterIsIdempotentAndSupportsManyDevicesPerUser(t *testing.T) {
	s, ctx := testStore(t)
	u := uuid.NewString()
	phone, tablet := "tok-"+uuid.NewString()+"-phone-xxxxxxxx", "tok-"+uuid.NewString()+"-tablet-xxxxxx"
	for range 3 { // the app registers on every launch
		if err := s.Register(ctx, dev(u, "device-phone-1", phone)); err != nil {
			t.Fatal(err)
		}
	}
	if err := s.Register(ctx, dev(u, "device-tablet-1", tablet)); err != nil {
		t.Fatal(err)
	}
	got, err := s.TokensFor(ctx, u)
	if err != nil || len(got) != 2 {
		t.Fatalf("tokens = %v err=%v, want the user's two devices (no duplicates)", got, err)
	}
}

func TestTokenRefreshReplacesTheOldTokenOfThatInstall(t *testing.T) {
	s, ctx := testStore(t)
	u := uuid.NewString()
	oldTok, newTok := "old-"+uuid.NewString()+"-xxxxxxxxxx", "new-"+uuid.NewString()+"-xxxxxxxxxx"
	_ = s.Register(ctx, dev(u, "device-phone-1", oldTok))
	if err := s.Register(ctx, dev(u, "device-phone-1", newTok)); err != nil {
		t.Fatal(err)
	}
	got, _ := s.TokensFor(ctx, u)
	if len(got) != 1 || got[0] != newTok {
		t.Fatalf("tokens = %v, want only the refreshed token (a stale one would waste sends and could double-notify)", got)
	}
}

func TestSignInAsAnotherUserMovesThePhoneToThem(t *testing.T) {
	s, ctx := testStore(t)
	alice, bob := uuid.NewString(), uuid.NewString()
	tok := "shared-phone-" + uuid.NewString() + "-xxxxxx"
	_ = s.Register(ctx, dev(alice, "device-phone-1", tok))
	if err := s.Register(ctx, dev(bob, "device-phone-1", tok)); err != nil {
		t.Fatal(err)
	}
	if got, _ := s.TokensFor(ctx, alice); len(got) != 0 {
		t.Fatalf("alice still receives pushes on bob's phone: %v", got)
	}
	if got, _ := s.TokensFor(ctx, bob); len(got) != 1 {
		t.Fatalf("bob tokens = %v, want his phone", got)
	}
}

func TestUnregisterOnlyRemovesTheCallersOwnDevice(t *testing.T) {
	s, ctx := testStore(t)
	alice, bob := uuid.NewString(), uuid.NewString()
	at, bt := "a-"+uuid.NewString()+"-xxxxxxxxxxxx", "b-"+uuid.NewString()+"-xxxxxxxxxxxx"
	_ = s.Register(ctx, dev(alice, "device-alice-1", at))
	_ = s.Register(ctx, dev(bob, "device-bob-1", bt))

	// Bob tries to remove Alice's device by token and by deviceId: must be a no-op.
	if n, err := s.Unregister(ctx, bob, "device-alice-1", at); err != nil || n != 0 {
		t.Fatalf("bob removed %d of alice's registrations (err=%v)", n, err)
	}
	if got, _ := s.TokensFor(ctx, alice); len(got) != 1 {
		t.Fatalf("alice lost her device: %v", got)
	}
	// Alice signs out.
	if n, err := s.Unregister(ctx, alice, "device-alice-1", ""); err != nil || n != 1 {
		t.Fatalf("alice unregister removed %d (err=%v), want 1", n, err)
	}
	if got, _ := s.TokensFor(ctx, alice); len(got) != 0 {
		t.Fatalf("alice still has tokens after sign-out: %v", got)
	}
	if got, _ := s.TokensFor(ctx, bob); len(got) != 1 {
		t.Fatalf("bob's device must be untouched: %v", got)
	}
}

func TestDeleteTokenRemovesADeadToken(t *testing.T) {
	s, ctx := testStore(t)
	u := uuid.NewString()
	tok := "dead-" + uuid.NewString() + "-xxxxxxxxxxxx"
	_ = s.Register(ctx, dev(u, "device-phone-1", tok))
	if err := s.DeleteToken(ctx, tok); err != nil {
		t.Fatal(err)
	}
	if got, _ := s.TokensFor(ctx, u); len(got) != 0 {
		t.Fatalf("dead token still listed: %v", got)
	}
}

func TestOnlyAndroidTokensAreReturned(t *testing.T) {
	s, ctx := testStore(t)
	u := uuid.NewString()
	d := dev(u, "device-ios-1111", "ios-"+uuid.NewString()+"-xxxxxxxxxxxx")
	d.Platform = "ios"
	_ = s.Register(ctx, d)
	if got, _ := s.TokensFor(ctx, u); len(got) != 0 {
		t.Fatalf("an iOS token was returned for an Android-only FCM payload: %v", got)
	}
}
