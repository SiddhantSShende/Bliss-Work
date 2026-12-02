package jwtauth

// JWKS cold-start recovery.
//
// jwk.Cache.Get serves whatever the cache last stored; it never fetches on its
// own. If the warm-up in NewVerifier fails (every container starting at once
// after a host reboot, or a rolling auth-svc restart), the cache holds nil and
// Get answers "cached object is not a Set (was <nil>)" until the next
// SCHEDULED refresh. On prod that was ~15 minutes during which every token was
// refused although auth-svc had been serving the JWKS for seconds.
//
// keySet closes that gap: when Get cannot produce a usable set it forces ONE
// synchronous Refresh, rate limited so a flood of bad tokens cannot turn into a
// flood of JWKS fetches. It never weakens verification: the set still has to
// come from the configured JWKS URL, and an unusable set is still an error.
//
// services/ws-gateway/internal/auth/jwks.go is the same logic (that gateway
// keeps its own Verifier by design); keep the two in step.

import (
	"context"
	"errors"
	"sync"
	"time"

	"github.com/lestrrat-go/jwx/v2/jwk"
)

const (
	// jwksRetryInterval is the minimum gap between forced refreshes.
	jwksRetryInterval = 2 * time.Second
	// jwksFetchTimeout bounds one forced refresh so a request waiting on it is
	// not held for the HTTP client's own (longer) default.
	jwksFetchTimeout = 3 * time.Second
)

type jwksRecoverer struct {
	mu          sync.Mutex
	lastAttempt time.Time
	now         func() time.Time
}

// keySet returns a usable, non-empty key set or an error.
func (v *Verifier) keySet(ctx context.Context) (jwk.Set, error) {
	set, err := v.cache.Get(ctx, v.jwksURL)
	if err == nil && set != nil && set.Len() > 0 {
		return set, nil
	}
	if err == nil {
		err = errors.New("jwks: empty key set")
	}
	return v.keys.refresh(ctx, v.cache, v.jwksURL, err)
}

func (r *jwksRecoverer) refresh(ctx context.Context, cache *jwk.Cache, url string, cause error) (jwk.Set, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	now := time.Now
	if r.now != nil {
		now = r.now
	}
	// A caller that queued behind the lock may find the set healthy already.
	if set, err := cache.Get(ctx, url); err == nil && set != nil && set.Len() > 0 {
		return set, nil
	}
	if !r.lastAttempt.IsZero() && now().Sub(r.lastAttempt) < jwksRetryInterval {
		return nil, cause
	}
	r.lastAttempt = now()
	fctx, cancel := context.WithTimeout(ctx, jwksFetchTimeout)
	defer cancel()
	set, err := cache.Refresh(fctx, url)
	if err != nil {
		return nil, err
	}
	if set == nil || set.Len() == 0 {
		return nil, errors.New("jwks: empty key set")
	}
	return set, nil
}
