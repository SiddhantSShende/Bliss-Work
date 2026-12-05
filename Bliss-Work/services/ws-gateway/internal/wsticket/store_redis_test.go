// NOT RUN — NON-PRODUCTION HOST REQUIRED (written source-only on the production VM).
//
// Real-Redis tests: the properties the in-memory fake cannot prove — atomic
// GETDEL consumption, the outstanding cap under concurrent issuance, the rate
// window and TTLs. They need a DISPOSABLE Redis >= 6.2 (set
// WS_GATEWAY_TEST_REDIS_URL, same convention as internal/server tests;
// default redis://127.0.0.1:16379/0). They skip when Redis is unreachable —
// a skip is NOT a pass: record it as blocked.
package wsticket

import (
	"context"
	"os"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/redis/go-redis/v9"
)

func testRedis(t *testing.T) *RedisStore {
	t.Helper()
	url := os.Getenv("WS_GATEWAY_TEST_REDIS_URL")
	if url == "" {
		url = "redis://127.0.0.1:16379/0"
	}
	opt, err := redis.ParseURL(url)
	if err != nil {
		t.Fatalf("parse redis url: %v", err)
	}
	rdb := redis.NewClient(opt)
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()
	if err := rdb.Ping(ctx).Err(); err != nil {
		t.Skipf("test redis unreachable at %s: %v", url, err)
	}
	t.Cleanup(func() { _ = rdb.Close() })
	return NewRedisStore(rdb)
}

func uniq(t *testing.T) string {
	t.Helper()
	s, err := NewTicket()
	if err != nil {
		t.Fatal(err)
	}
	return sha256Hex(s)
}

func TestRedis_TakeIsAtomicSingleConsumer(t *testing.T) {
	st := testRedis(t)
	ctx := context.Background()
	h := uniq(t)
	if ok, err := st.Put(ctx, h, "envelope", 30*time.Second); err != nil || !ok {
		t.Fatalf("put: %v %v", ok, err)
	}
	var winners atomic.Int64
	var wg sync.WaitGroup
	for i := 0; i < 100; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			if v, found, err := st.Take(ctx, h); err == nil && found && v == "envelope" {
				winners.Add(1)
			}
		}()
	}
	wg.Wait()
	if winners.Load() != 1 {
		t.Fatalf("exactly one of 100 concurrent Take calls may succeed, got %d", winners.Load())
	}
	if _, found, _ := st.Take(ctx, h); found {
		t.Fatal("ticket must be gone after consumption")
	}
}

func TestRedis_PutIsNXAndHasTTL(t *testing.T) {
	st := testRedis(t)
	ctx := context.Background()
	h := uniq(t)
	if ok, _ := st.Put(ctx, h, "a", 30*time.Second); !ok {
		t.Fatal("first put must store")
	}
	if ok, _ := st.Put(ctx, h, "b", 30*time.Second); ok {
		t.Fatal("second put on the same key must not overwrite")
	}
	ttl := st.rdb.PTTL(ctx, ticketKey(h)).Val()
	if ttl <= 0 || ttl > 30*time.Second {
		t.Fatalf("TTL must be set and <= 30s, got %v", ttl)
	}
	_ = st.rdb.Del(ctx, ticketKey(h))
}

func TestRedis_ReserveCapHoldsUnderConcurrentIssuance(t *testing.T) {
	st := testRedis(t)
	ctx := context.Background()
	user := uniq(t)
	now := time.Now()
	var ok, capped atomic.Int64
	var wg sync.WaitGroup
	for i := 0; i < 50; i++ {
		wg.Add(1)
		go func(i int) {
			defer wg.Done()
			res, _, err := st.Reserve(ctx, ReserveParams{
				UserHash: user, Member: uniq(t), Now: now, Window: time.Minute,
				Limit: 1000, MaxOutstanding: 5, ExpireAt: now.Add(30 * time.Second), TTL: 30 * time.Second,
			})
			if err != nil {
				t.Errorf("reserve: %v", err)
				return
			}
			switch res {
			case ReserveOK:
				ok.Add(1)
			case ReserveCapReached:
				capped.Add(1)
			}
		}(i)
	}
	wg.Wait()
	if ok.Load() != 5 || capped.Load() != 45 {
		t.Fatalf("cap must hold exactly: ok=%d capped=%d (want 5/45)", ok.Load(), capped.Load())
	}
	_ = st.rdb.Del(ctx, userRateKey(user), userOutKey(user))
}

func TestRedis_ReserveRateLimitWindowAndRetryAfter(t *testing.T) {
	st := testRedis(t)
	ctx := context.Background()
	user := uniq(t)
	now := time.Now()
	p := func() ReserveParams {
		return ReserveParams{UserHash: user, Member: uniq(t), Now: now, Window: time.Minute, Limit: 3, MaxOutstanding: 50, ExpireAt: now.Add(30 * time.Second), TTL: 30 * time.Second}
	}
	for i := 0; i < 3; i++ {
		if res, _, err := st.Reserve(ctx, p()); err != nil || res != ReserveOK {
			t.Fatalf("reserve %d: %v %v", i, res, err)
		}
	}
	res, retry, err := st.Reserve(ctx, p())
	if err != nil || res != ReserveRateLimited || retry < time.Second || retry > time.Minute {
		t.Fatalf("4th: res=%v retry=%v err=%v", res, retry, err)
	}
	if ttl := st.rdb.PTTL(ctx, userRateKey(user)).Val(); ttl <= 0 || ttl > time.Minute {
		t.Fatalf("rate counter must expire within the window, got %v", ttl)
	}
	_ = st.rdb.Del(ctx, userRateKey(user), userOutKey(user))
}

func TestRedis_ReservePrunesExpiredReservations(t *testing.T) {
	st := testRedis(t)
	ctx := context.Background()
	user := uniq(t)
	now := time.Now()
	for i := 0; i < 2; i++ { // two reservations that expire in the past relative to the next call
		if res, _, err := st.Reserve(ctx, ReserveParams{UserHash: user, Member: uniq(t), Now: now, Window: time.Minute, Limit: 100, MaxOutstanding: 2, ExpireAt: now.Add(time.Second), TTL: time.Second}); err != nil || res != ReserveOK {
			t.Fatalf("setup: %v %v", res, err)
		}
	}
	later := now.Add(2 * time.Second)
	res, _, err := st.Reserve(ctx, ReserveParams{UserHash: user, Member: uniq(t), Now: later, Window: time.Minute, Limit: 100, MaxOutstanding: 2, ExpireAt: later.Add(30 * time.Second), TTL: 30 * time.Second})
	if err != nil || res != ReserveOK {
		t.Fatalf("expired reservations must not count against the cap: %v %v", res, err)
	}
	_ = st.rdb.Del(ctx, userRateKey(user), userOutKey(user))
}

func TestRedis_ReleaseFreesASlot(t *testing.T) {
	st := testRedis(t)
	ctx := context.Background()
	user := uniq(t)
	now := time.Now()
	member := uniq(t)
	mk := func(m string) ReserveParams {
		return ReserveParams{UserHash: user, Member: m, Now: now, Window: time.Minute, Limit: 100, MaxOutstanding: 1, ExpireAt: now.Add(30 * time.Second), TTL: 30 * time.Second}
	}
	if res, _, _ := st.Reserve(ctx, mk(member)); res != ReserveOK {
		t.Fatal("first reserve")
	}
	if res, _, _ := st.Reserve(ctx, mk(uniq(t))); res != ReserveCapReached {
		t.Fatal("second must hit the cap")
	}
	if err := st.Release(ctx, user, member); err != nil {
		t.Fatal(err)
	}
	if res, _, _ := st.Reserve(ctx, mk(uniq(t))); res != ReserveOK {
		t.Fatal("after Release a slot must be free")
	}
	_ = st.rdb.Del(ctx, userRateKey(user), userOutKey(user))
}

func TestRedis_CountIPWindow(t *testing.T) {
	st := testRedis(t)
	ctx := context.Background()
	ip := uniq(t)
	for want := int64(1); want <= 3; want++ {
		got, retry, err := st.CountIP(ctx, ip, time.Minute)
		if err != nil || got != want || retry < time.Second || retry > time.Minute {
			t.Fatalf("count %d: got=%d retry=%v err=%v", want, got, retry, err)
		}
	}
	_ = st.rdb.Del(ctx, ipRateKey(ip))
}

func TestRedis_RevokedMarker(t *testing.T) {
	st := testRedis(t)
	ctx := context.Background()
	h := SIDHash("sid-" + uniq(t))
	if r, err := st.IsRevoked(ctx, h); err != nil || r {
		t.Fatalf("fresh: %v %v", r, err)
	}
	if err := st.MarkRevoked(ctx, h); err != nil {
		t.Fatal(err)
	}
	if r, _ := st.IsRevoked(ctx, h); !r {
		t.Fatal("marker not visible")
	}
	if ttl := st.rdb.PTTL(ctx, revokedKey(h)).Val(); ttl <= 5*time.Minute || ttl > revokedMarkerTTL {
		t.Fatalf("marker TTL must exceed the access-token TTL and be bounded, got %v", ttl)
	}
	_ = st.rdb.Del(ctx, revokedKey(h))
}
