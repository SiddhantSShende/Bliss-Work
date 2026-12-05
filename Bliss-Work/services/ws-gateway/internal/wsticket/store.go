package wsticket

import (
	"context"
	"errors"
	"fmt"
	"strconv"
	"time"

	"github.com/redis/go-redis/v9"
)

// Redis key layout (WS_TICKET_FINAL_DESIGN.md §3). Only hashes ever appear.
func ticketKey(ticketHash string) string { return "wsticket:" + ticketHash }
func revokedKey(sidHash string) string   { return "wsrevoked:" + sidHash }

// The per-user keys share one hash tag so a single script is slot-local in
// Redis Cluster.
func userRateKey(userHash string) string { return "wsticket:rl:u:{" + userHash + "}" }
func userOutKey(userHash string) string  { return "wsticket:out:{" + userHash + "}" }
func ipRateKey(ipHash string) string     { return "wsticket:rl:ip:{" + ipHash + "}" }

// ReserveResult is the outcome of the per-user rate + outstanding-cap script.
type ReserveResult int

const (
	ReserveOK ReserveResult = iota
	ReserveRateLimited
	ReserveCapReached
)

// ReserveParams are the inputs of the atomic per-user check-and-reserve.
type ReserveParams struct {
	UserHash       string
	Member         string // the ticket hash; one member per live ticket
	Now            time.Time
	Window         time.Duration
	Limit          int
	MaxOutstanding int
	ExpireAt       time.Time
	TTL            time.Duration
}

// Store is the Redis surface the ticket service needs. RedisStore is the real
// implementation; tests use an in-memory fake. Every method that mutates is
// atomic for its key group (see the scripts below).
type Store interface {
	// CountIP increments the per-IP fixed-window counter and returns the new
	// count and the time until the window resets.
	CountIP(ctx context.Context, ipHash string, window time.Duration) (count int64, retry time.Duration, err error)
	// Reserve atomically applies the per-user rate limit and outstanding cap and,
	// when both pass, records the ticket as outstanding.
	Reserve(ctx context.Context, p ReserveParams) (ReserveResult, time.Duration, error)
	// Put stores the envelope under the ticket key with a TTL, only if absent.
	Put(ctx context.Context, ticketHash, envelope string, ttl time.Duration) (bool, error)
	// Release removes an outstanding reservation (compensation / after consume).
	Release(ctx context.Context, userHash, member string) error
	// Take atomically reads and deletes the envelope (GETDEL). found=false when absent.
	Take(ctx context.Context, ticketHash string) (envelope string, found bool, err error)
	IsRevoked(ctx context.Context, sidHash string) (bool, error)
	MarkRevoked(ctx context.Context, sidHash string) error
}

// scriptReserve: KEYS[1]=rate counter, KEYS[2]=outstanding zset (same slot).
// ARGV: 1 now_ms, 2 window_ms, 3 user_limit, 4 max_outstanding,
//
//	5 expire_at_ms, 6 member, 7 ttl_ms.
//
// Returns {code, retry_ms}: 0 ok, 1 rate limited, 2 outstanding cap reached.
const scriptReserve = `
local c = redis.call('INCR', KEYS[1])
if c == 1 then redis.call('PEXPIRE', KEYS[1], ARGV[2]) end
if c > tonumber(ARGV[3]) then
  local p = redis.call('PTTL', KEYS[1]); if p < 1000 then p = 1000 end
  return {1, p}
end
redis.call('ZREMRANGEBYSCORE', KEYS[2], '-inf', ARGV[1])
if redis.call('ZCARD', KEYS[2]) >= tonumber(ARGV[4]) then
  local o = redis.call('ZRANGE', KEYS[2], 0, 0, 'WITHSCORES')
  local r = 1000
  if o[2] then r = tonumber(o[2]) - tonumber(ARGV[1]); if r < 1000 then r = 1000 end end
  return {2, r}
end
redis.call('ZADD', KEYS[2], ARGV[5], ARGV[6])
redis.call('PEXPIRE', KEYS[2], tonumber(ARGV[7]) * 2)
return {0, 0}
`

// scriptCountIP: KEYS[1]=ip counter; ARGV 1 window_ms. Returns {count, pttl_ms}.
const scriptCountIP = `
local c = redis.call('INCR', KEYS[1])
if c == 1 then redis.call('PEXPIRE', KEYS[1], ARGV[1]) end
local p = redis.call('PTTL', KEYS[1])
return {c, p}
`

// RedisStore implements Store over go-redis (standalone or cluster client).
type RedisStore struct {
	rdb       redis.UniversalClient
	reserve   *redis.Script
	countIP   *redis.Script
	revokedTT time.Duration
}

// NewRedisStore wraps an existing client (the gateway's own store client).
func NewRedisStore(rdb redis.UniversalClient) *RedisStore {
	return &RedisStore{
		rdb:       rdb,
		reserve:   redis.NewScript(scriptReserve),
		countIP:   redis.NewScript(scriptCountIP),
		revokedTT: revokedMarkerTTL,
	}
}

func pair(v interface{}) (int64, int64, error) {
	arr, ok := v.([]interface{})
	if !ok || len(arr) != 2 {
		return 0, 0, errors.New("unexpected script reply")
	}
	a, ok1 := arr[0].(int64)
	b, ok2 := arr[1].(int64)
	if !ok1 || !ok2 {
		return 0, 0, errors.New("unexpected script reply types")
	}
	return a, b, nil
}

func (s *RedisStore) CountIP(ctx context.Context, ipHash string, window time.Duration) (int64, time.Duration, error) {
	res, err := s.countIP.Run(ctx, s.rdb, []string{ipRateKey(ipHash)}, window.Milliseconds()).Result()
	if err != nil {
		return 0, 0, err
	}
	count, pttl, err := pair(res)
	if err != nil {
		return 0, 0, err
	}
	if pttl < 1000 {
		pttl = 1000
	}
	return count, time.Duration(pttl) * time.Millisecond, nil
}

func (s *RedisStore) Reserve(ctx context.Context, p ReserveParams) (ReserveResult, time.Duration, error) {
	res, err := s.reserve.Run(ctx, s.rdb,
		[]string{userRateKey(p.UserHash), userOutKey(p.UserHash)},
		p.Now.UnixMilli(), p.Window.Milliseconds(), p.Limit, p.MaxOutstanding,
		p.ExpireAt.UnixMilli(), p.Member, p.TTL.Milliseconds(),
	).Result()
	if err != nil {
		return 0, 0, err
	}
	code, retryMs, err := pair(res)
	if err != nil {
		return 0, 0, err
	}
	switch code {
	case 0:
		return ReserveOK, 0, nil
	case 1:
		return ReserveRateLimited, time.Duration(retryMs) * time.Millisecond, nil
	case 2:
		return ReserveCapReached, time.Duration(retryMs) * time.Millisecond, nil
	}
	return 0, 0, fmt.Errorf("unexpected reserve code %s", strconv.FormatInt(code, 10))
}

func (s *RedisStore) Put(ctx context.Context, ticketHash, envelope string, ttl time.Duration) (bool, error) {
	return s.rdb.SetNX(ctx, ticketKey(ticketHash), envelope, ttl).Result()
}

func (s *RedisStore) Release(ctx context.Context, userHash, member string) error {
	return s.rdb.ZRem(ctx, userOutKey(userHash), member).Err()
}

// Take is a single GETDEL: exactly one concurrent caller receives the value.
// Requires Redis >= 6.2 (7.4 is pinned in docker-compose.prod.yml).
func (s *RedisStore) Take(ctx context.Context, ticketHash string) (string, bool, error) {
	v, err := s.rdb.GetDel(ctx, ticketKey(ticketHash)).Result()
	if errors.Is(err, redis.Nil) {
		return "", false, nil
	}
	if err != nil {
		return "", false, err
	}
	return v, true, nil
}

func (s *RedisStore) IsRevoked(ctx context.Context, sidHash string) (bool, error) {
	n, err := s.rdb.Exists(ctx, revokedKey(sidHash)).Result()
	return n > 0, err
}

func (s *RedisStore) MarkRevoked(ctx context.Context, sidHash string) error {
	return s.rdb.Set(ctx, revokedKey(sidHash), "1", s.revokedTT).Err()
}
