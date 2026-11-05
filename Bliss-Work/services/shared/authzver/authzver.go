// Package authzver rejects access tokens that are older than the holder's last
// authorization change. It is the Go twin of services/shared/authz_version
// (read that module's docstring for the full contract; the two MUST agree).
//
// auth-svc keeps a monotonically increasing authorization version per user,
// stamps it into the token (`av` claim) and publishes the current value to
// Redis (`authz:v:{userId}`) plus a sentinel (`authz:ready`) that it refreshes
// only after republishing every recent change. The decision:
//
//	av older than Redis, or av missing          -> ErrStale (401)
//	Redis unreachable or sentinel missing:
//	    token holds org_admin, or method unsafe -> ErrUnavailable (503)  FAIL CLOSED
//	    otherwise (member GET/HEAD/OPTIONS)     -> allowed, counted "degraded_allow"
//
// super_admin tokens belong to no users row and carry no version.
package authzver

import (
	"context"
	"errors"
	"fmt"
	"net/http"
	"os"
	"strconv"
	"strings"
	"sync/atomic"
	"time"

	"github.com/prometheus/client_golang/prometheus"
	"github.com/redis/go-redis/v9"
)

const (
	KeyPrefix   = "authz:v:"
	SentinelKey = "authz:ready"
	Channel     = "authz:changed"
)

var (
	// ErrStale: the token predates the holder's latest authorization change (HTTP 401).
	ErrStale = errors.New("stale_authorization")
	// ErrUnavailable: freshness cannot be established and the request is privileged (HTTP 503).
	ErrUnavailable = errors.New("authorization_unavailable")
)

var checks = prometheus.NewCounterVec(
	prometheus.CounterOpts{Name: "authz_check_total", Help: "Authorization-version checks by outcome"},
	[]string{"service", "result"},
)

func init() {
	if err := prometheus.Register(checks); err != nil {
		var are prometheus.AlreadyRegisteredError
		if errors.As(err, &are) {
			checks = are.ExistingCollector.(*prometheus.CounterVec)
		}
	}
}

// Claims is the part of a verified token the check needs.
type Claims struct {
	Sub   string
	AV    int64 // 0 when the claim is absent or not a positive integer
	Roles []string
}

// Guard performs the check against Redis.
type Guard struct {
	rdb      redis.Cmdable
	service  string
	failFast time.Duration
	downTill atomic.Int64 // unix nanos
	now      func() time.Time
}

// New wraps a Redis client. A nil client disables the guard (non-production only; see FromEnv).
func New(rdb redis.Cmdable, service string) *Guard {
	return &Guard{rdb: rdb, service: service, failFast: time.Second, now: time.Now}
}

// FromEnv builds a guard from AUTHZ_REDIS_URL (else REDIS_URL) and TB_ENV. An
// unset URL is an error in production: a service that cannot see revocations
// must not run.
func FromEnv(service string) (*Guard, error) {
	url := os.Getenv("AUTHZ_REDIS_URL")
	if url == "" {
		url = os.Getenv("REDIS_URL")
	}
	if url == "" {
		if env := strings.ToLower(strings.TrimSpace(os.Getenv("TB_ENV"))); env == "production" || env == "prod" {
			return nil, errors.New("AUTHZ_REDIS_URL (or REDIS_URL) must be set in production: authorization revocation needs Redis")
		}
		return New(nil, service), nil
	}
	opt, err := redis.ParseURL(url)
	if err != nil {
		return nil, fmt.Errorf("authz redis url: %w", err)
	}
	opt.ReadTimeout, opt.DialTimeout = 250*time.Millisecond, 250*time.Millisecond
	opt.MaxRetries = 0
	return New(redis.NewClient(opt), service), nil
}

// Enabled reports whether a Redis client is configured.
func (g *Guard) Enabled() bool { return g != nil && g.rdb != nil }

func (g *Guard) count(result string) { checks.WithLabelValues(g.service, result).Inc() }

// Privileged reports whether the roles carry administrative power.
func Privileged(roles []string) bool {
	for _, r := range roles {
		if r == "org_admin" {
			return true
		}
	}
	return false
}

func safe(method string) bool {
	switch strings.ToUpper(method) {
	case http.MethodGet, http.MethodHead, http.MethodOptions:
		return true
	}
	return false
}

// Check returns nil, ErrStale or ErrUnavailable.
func (g *Guard) Check(ctx context.Context, c Claims, method string) error {
	for _, r := range c.Roles {
		if r == "super_admin" {
			return nil
		}
	}
	if !g.Enabled() {
		return nil
	}
	if c.AV < 1 || c.Sub == "" {
		g.count("missing_av")
		return ErrStale
	}
	strict := Privileged(c.Roles) || !safe(method)

	if g.now().UnixNano() < g.downTill.Load() {
		return g.degraded(strict, "redis_unreachable")
	}
	res, err := g.rdb.MGet(ctx, SentinelKey, KeyPrefix+c.Sub).Result()
	if err != nil || len(res) != 2 {
		g.downTill.Store(g.now().Add(g.failFast).UnixNano())
		return g.degraded(strict, "redis_unreachable")
	}
	if res[0] == nil {
		return g.degraded(strict, "sentinel_missing")
	}
	if res[1] != nil {
		s, _ := res[1].(string)
		cur, perr := strconv.ParseInt(s, 10, 64)
		if perr != nil {
			return g.degraded(strict, "corrupt_version")
		}
		if c.AV < cur {
			g.count("stale")
			return ErrStale
		}
	}
	g.count("ok")
	return nil
}

func (g *Guard) degraded(strict bool, reason string) error {
	if strict {
		g.count("fail_closed_" + reason)
		return ErrUnavailable
	}
	g.count("degraded_allow_" + reason)
	return nil
}

// StatusCode maps an error from Check to its HTTP status (0 for nil).
func StatusCode(err error) int {
	switch {
	case err == nil:
		return 0
	case errors.Is(err, ErrUnavailable):
		return http.StatusServiceUnavailable
	default:
		return http.StatusUnauthorized
	}
}

// Watch subscribes to the authz:changed channel and calls handle(userID,
// version) for every announcement until ctx ends. go-redis re-subscribes after a
// reconnect on its own; announcements missed in the gap are covered by the
// caller's periodic Check (ws-gateway re-checks every ping tick), so this is a
// latency optimisation, never the only enforcement. A guard without a plain
// *redis.Client (disabled, or a test double) watches nothing.
func (g *Guard) Watch(ctx context.Context, handle func(userID string, version int64)) {
	client, ok := g.rdbClient()
	if !ok {
		return
	}
	ps := client.Subscribe(ctx, Channel)
	defer ps.Close()
	ch := ps.Channel()
	for {
		select {
		case <-ctx.Done():
			return
		case msg, open := <-ch:
			if !open {
				return
			}
			user, ver, ok := ParseAnnouncement(msg.Payload)
			if ok {
				handle(user, ver)
			}
		}
	}
}

func (g *Guard) rdbClient() (*redis.Client, bool) {
	if !g.Enabled() {
		return nil, false
	}
	c, ok := g.rdb.(*redis.Client)
	return c, ok
}

// ParseAnnouncement splits "<userId>:<version>". The user id is a UUID (no colon).
func ParseAnnouncement(payload string) (string, int64, bool) {
	i := strings.LastIndexByte(payload, ':')
	if i <= 0 {
		return "", 0, false
	}
	v, err := strconv.ParseInt(payload[i+1:], 10, 64)
	if err != nil || v < 1 {
		return "", 0, false
	}
	return payload[:i], v, true
}
