package wsticket

import (
	"context"
	"errors"
	"log/slog"
	"net/http"
	"time"

	"github.com/task-board/shared-authzver"
	"github.com/task-board/ws-gateway/internal/auth"
	"github.com/task-board/ws-gateway/internal/metrics"
)

// opBudget bounds one mint/consume end to end (Redis + JWKS).
const opBudget = 5 * time.Second

// Verifier is the slice of auth.Verifier the service needs. The access JWT is
// verified EXACTLY as the legacy handshake verifies it (signature, issuer, exp,
// authz-version and org-suspension guard) — with method GET, so minting and
// connecting reach identical authorization outcomes.
type Verifier interface {
	VerifyFor(ctx context.Context, token, method string) (*auth.Claims, error)
}

// Service mints and consumes tickets. A nil *Service (or one without keys) is
// "disabled".
type Service struct {
	cfg           Config
	store         Store
	verifier      Verifier
	originAllowed func(string) bool
	log           *slog.Logger
	now           func() time.Time
	newTicket     func() (string, error)
}

// NewService builds the service. originAllowed is the gateway's existing Origin
// policy (isAllowedOrigin) — the same one /ws applies.
func NewService(cfg Config, st Store, v Verifier, originAllowed func(string) bool, log *slog.Logger) *Service {
	return &Service{
		cfg: cfg, store: st, verifier: v, originAllowed: originAllowed, log: log,
		now: time.Now, newTicket: NewTicket,
	}
}

// Enabled reports whether tickets are available (keys configured).
func (s *Service) Enabled() bool { return s != nil && s.cfg.Keys != nil }

// Config returns the validated configuration.
func (s *Service) Config() Config { return s.cfg }

// MintInput is what the HTTP layer extracts from the request.
type MintInput struct {
	Bearer   string // from the Authorization header only, never a URL
	Origin   string // raw Origin header
	ClientIP string // already derived with TRUSTED_PROXY_HOPS
}

// MintOutput is the 200 body.
type MintOutput struct {
	Ticket    string
	ExpiresIn int
}

// MintFailure is a refused mint. Slug is the generic JSON error body value;
// Result is the bounded metrics label.
type MintFailure struct {
	Status     int
	Slug       string
	Result     string
	RetryAfter time.Duration
}

func mintFail(status int, slug, result string) *MintFailure {
	metrics.WSTicketMinted.WithLabelValues(result).Inc()
	return &MintFailure{Status: status, Slug: slug, Result: result}
}

func (s *Service) redisFail(op string) *MintFailure {
	metrics.WSTicketRedisErrors.WithLabelValues(op).Inc()
	return mintFail(http.StatusServiceUnavailable, "unavailable", "redis_error")
}

func retrySeconds(d time.Duration) time.Duration {
	if d < time.Second {
		return time.Second
	}
	return d
}

func authMintFailure(err error) *MintFailure {
	switch {
	case errors.Is(err, authzver.ErrUnavailable):
		return mintFail(http.StatusServiceUnavailable, "unavailable", "redis_error")
	case errors.Is(err, authzver.ErrOrgSuspended):
		return mintFail(http.StatusForbidden, "forbidden", "forbidden")
	}
	return mintFail(http.StatusUnauthorized, "unauthorized", "unauthorized")
}

// Mint implements POST /ws-ticket (design §1.1, check order fixed).
func (s *Service) Mint(ctx context.Context, in MintInput) (*MintOutput, *MintFailure) {
	if !s.Enabled() {
		return nil, mintFail(http.StatusNotFound, "not_found", "disabled")
	}
	ctx, cancel := context.WithTimeout(ctx, opBudget)
	defer cancel()

	// 1. Origin: required, and the SAME policy /ws applies.
	if _, ok := NormalizeOrigin(in.Origin); !ok || !s.originAllowed(in.Origin) || len(in.Origin) > maxOriginLen {
		return nil, mintFail(http.StatusForbidden, "forbidden", "forbidden")
	}

	// 2. Per-IP limit BEFORE any JWT work: unauthenticated floods stop here.
	count, retry, err := s.store.CountIP(ctx, sha256Hex(in.ClientIP), rateWindow)
	if err != nil {
		return nil, s.redisFail("mint")
	}
	if count > int64(s.cfg.RateIPPerMin) {
		metrics.WSTicketRateLimited.WithLabelValues("ip").Inc()
		f := mintFail(http.StatusTooManyRequests, "rate_limited", "rate_limited")
		f.RetryAfter = retrySeconds(retry)
		return nil, f
	}

	// 3. Verify the access JWT (GET semantics, like the handshake).
	if in.Bearer == "" || len(in.Bearer) > maxJWTLen {
		return nil, mintFail(http.StatusUnauthorized, "unauthorized", "unauthorized")
	}
	claims, err := s.verifier.VerifyFor(ctx, in.Bearer, http.MethodGet)
	if err != nil {
		return nil, authMintFailure(err)
	}
	if len(claims.UserID) > maxIdentLen || len(claims.OrgID) > maxIdentLen || len(claims.SessionID) > maxIdentLen {
		return nil, mintFail(http.StatusUnauthorized, "unauthorized", "unauthorized")
	}

	// 4. Revoked session marker (only revocations this fleet has observed).
	if claims.SessionID != "" {
		revoked, err := s.store.IsRevoked(ctx, SIDHash(claims.SessionID))
		if err != nil {
			return nil, s.redisFail("revoke_check")
		}
		if revoked {
			return nil, mintFail(http.StatusUnauthorized, "unauthorized", "unauthorized")
		}
	}

	// 5. Ticket + atomic per-user limit/cap reservation.
	ticket, err := s.newTicket()
	if err != nil {
		return nil, mintFail(http.StatusInternalServerError, "internal", "internal")
	}
	th := TicketHash(ticket)
	userHash := sha256Hex(claims.UserID)
	now := s.now()
	res, retry, err := s.store.Reserve(ctx, ReserveParams{
		UserHash: userHash, Member: th, Now: now, Window: rateWindow,
		Limit: s.cfg.RateUserPerMin, MaxOutstanding: s.cfg.MaxOutstanding,
		ExpireAt: now.Add(s.cfg.TTL), TTL: s.cfg.TTL,
	})
	if err != nil {
		return nil, s.redisFail("mint")
	}
	if res != ReserveOK {
		scope := "user"
		if res == ReserveCapReached {
			scope = "outstanding"
		}
		metrics.WSTicketRateLimited.WithLabelValues(scope).Inc()
		f := mintFail(http.StatusTooManyRequests, "rate_limited", "rate_limited")
		f.RetryAfter = retrySeconds(retry)
		return nil, f
	}

	// 6. Seal and store. Any failure after the reservation compensates it.
	release := func() {
		if err := s.store.Release(ctx, userHash, th); err != nil {
			metrics.WSTicketRedisErrors.WithLabelValues("cleanup").Inc()
		}
	}
	env, err := s.cfg.Keys.Seal(ticket, Record{
		V: recordVersion, Purpose: recordPurpose, JWT: in.Bearer,
		Sub: claims.UserID, Org: claims.OrgID, SID: claims.SessionID,
		Origin: in.Origin, IAT: now.Unix(),
	})
	if err != nil {
		release()
		return nil, mintFail(http.StatusInternalServerError, "internal", "internal")
	}
	stored, err := s.store.Put(ctx, th, env, s.cfg.TTL)
	if err != nil {
		release()
		return nil, s.redisFail("mint")
	}
	if !stored { // a 256-bit collision: treat as an internal error, never reuse
		release()
		return nil, mintFail(http.StatusInternalServerError, "internal", "internal")
	}
	metrics.WSTicketMinted.WithLabelValues("ok").Inc()
	return &MintOutput{Ticket: ticket, ExpiresIn: int(s.cfg.TTL / time.Second)}, nil
}

// ConsumeFailure is a refused upgrade. The HTTP layer answers with the gateway's
// existing generic status text; Result is the bounded metrics label.
type ConsumeFailure struct {
	Status int
	Result string
}

func (s *Service) consumeFail(status int, result string) *ConsumeFailure {
	metrics.WSTicketConsumed.WithLabelValues(result).Inc()
	if s != nil && s.log != nil {
		// Outcome slug only: never the ticket, the envelope, a JWT or a URL.
		s.log.Warn("ws ticket rejected", "outcome", result)
	}
	return &ConsumeFailure{Status: status, Result: result}
}

// Consume authenticates a `GET /ws?ticket=` handshake (design §6, order fixed).
// The caller has already applied the Origin policy (step 1). On success it
// returns the verified claims exactly as the legacy path would.
func (s *Service) Consume(ctx context.Context, ticket, upgradeOrigin string) (*auth.Claims, *ConsumeFailure) {
	if !s.Enabled() {
		return nil, s.consumeFail(http.StatusUnauthorized, "invalid")
	}
	ctx, cancel := context.WithTimeout(ctx, opBudget)
	defer cancel()

	// 2. Syntax before Redis.
	if !ValidTicket(ticket) {
		return nil, s.consumeFail(http.StatusUnauthorized, "invalid")
	}
	th := TicketHash(ticket)

	// 3. Atomic single use. The ticket stays consumed whatever happens next.
	envelope, found, err := s.store.Take(ctx, th)
	if err != nil {
		metrics.WSTicketRedisErrors.WithLabelValues("consume").Inc()
		return nil, s.consumeFail(http.StatusServiceUnavailable, "redis_error")
	}
	if !found {
		return nil, s.consumeFail(http.StatusUnauthorized, "expired_or_used")
	}

	// 4–5. Authenticate + decrypt; version/purpose/shape; age bound.
	rec, err := s.cfg.Keys.Open(ticket, envelope)
	if err != nil {
		return nil, s.consumeFail(http.StatusUnauthorized, "invalid")
	}
	age := s.now().Unix() - rec.IAT
	if age < -int64(maxIATAgeSlack/time.Second) || age > int64(MaxTTLSeconds)+int64(maxIATAgeSlack/time.Second) {
		return nil, s.consumeFail(http.StatusUnauthorized, "invalid")
	}

	// 6. Bound Origin (normalised) must equal the upgrade Origin.
	bound, ok1 := NormalizeOrigin(rec.Origin)
	got, ok2 := NormalizeOrigin(upgradeOrigin)
	if !ok1 || !ok2 || bound != got {
		return nil, s.consumeFail(http.StatusUnauthorized, "origin")
	}

	// 7. Re-verify the stored JWT exactly like the legacy handshake.
	claims, err := s.verifier.VerifyFor(ctx, rec.JWT, http.MethodGet)
	if err != nil {
		switch {
		case errors.Is(err, authzver.ErrUnavailable):
			metrics.WSTicketRedisErrors.WithLabelValues("consume").Inc()
			return nil, s.consumeFail(http.StatusServiceUnavailable, "redis_error")
		case errors.Is(err, authzver.ErrOrgSuspended):
			return nil, s.consumeFail(http.StatusForbidden, "jwt_invalid")
		}
		return nil, s.consumeFail(http.StatusUnauthorized, "jwt_invalid")
	}

	// 8. Revoked-session marker.
	if claims.SessionID != "" {
		revoked, err := s.store.IsRevoked(ctx, SIDHash(claims.SessionID))
		if err != nil {
			metrics.WSTicketRedisErrors.WithLabelValues("revoke_check").Inc()
			return nil, s.consumeFail(http.StatusServiceUnavailable, "redis_error")
		}
		if revoked {
			return nil, s.consumeFail(http.StatusUnauthorized, "jwt_invalid")
		}
	}

	// 9. Record identity must equal the verified identity.
	if rec.Sub != claims.UserID || rec.Org != claims.OrgID || rec.SID != claims.SessionID {
		return nil, s.consumeFail(http.StatusUnauthorized, "jwt_invalid")
	}

	// 10. Best-effort: the outstanding cap should reflect live tickets only.
	if err := s.store.Release(ctx, sha256Hex(rec.Sub), th); err != nil {
		metrics.WSTicketRedisErrors.WithLabelValues("cleanup").Inc()
	}
	metrics.WSTicketConsumed.WithLabelValues("ok").Inc()
	return claims, nil
}

// MarkSessionRevoked records that a session was revoked, so mint and consume
// refuse it for the next 15 minutes. Called by the session-revoke consumer.
func (s *Service) MarkSessionRevoked(ctx context.Context, sessionID string) error {
	if !s.Enabled() || sessionID == "" {
		return nil
	}
	if err := s.store.MarkRevoked(ctx, SIDHash(sessionID)); err != nil {
		metrics.WSTicketRedisErrors.WithLabelValues("revoke_mark").Inc()
		return err
	}
	return nil
}
