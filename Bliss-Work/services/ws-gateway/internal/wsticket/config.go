// Package wsticket implements opaque, single-use WebSocket tickets: the
// replacement for sending the access JWT in `/ws?token=`. See
// BLISSWORK_REMEDIATION/WS_TICKET_FINAL_DESIGN.md — this package and
// rust-services/ws-gateway's equivalent MUST implement that document
// identically (key names, envelope bytes, AAD, error contract).
//
// STATUS: written source-only on the production VM. NEVER COMPILED, NEVER RUN.
package wsticket

import (
	"fmt"
	"strconv"
	"strings"
	"time"
)

// DefaultTTLSeconds is the ticket lifetime unless WS_TICKET_TTL_SECONDS says otherwise.
const DefaultTTLSeconds = 30

// MaxTTLSeconds is the hard maximum; configuration above it is a startup failure.
const MaxTTLSeconds = 60

// DefaultRateUser is ticket requests per minute per user.
const DefaultRateUser = 10

// DefaultRateIP is ticket requests per minute per client IP.
const DefaultRateIP = 60

// DefaultMaxOutstand is the number of live (unconsumed, unexpired) tickets per user.
const DefaultMaxOutstand = 5

// MaxMaxOutstanding bounds WS_TICKET_MAX_OUTSTANDING.
const MaxMaxOutstanding = 50

// DefaultTrustedHops matches messaging-svc/auth-svc (the Caddy edge).
const DefaultTrustedHops = 1

const rateWindow = time.Minute

// revokedMarkerTTL must exceed the access-token TTL (300 s) plus skew.
const revokedMarkerTTL = 15 * time.Minute

// maxIATAgeSlack is the tolerance on a record's age beyond the hard-max TTL.
const maxIATAgeSlack = 5 * time.Second

// Config is the validated ticket configuration. Keys == nil means the feature is
// disabled (WS_TICKET_KEYS unset): /ws-ticket answers 404.
type Config struct {
	Keys             *Keyring
	TTL              time.Duration
	RateUserPerMin   int
	RateIPPerMin     int
	MaxOutstanding   int
	AllowQueryToken  bool // WS_ALLOW_QUERY_TOKEN; governs ONLY the ?token= URL form
	TrustedProxyHops int  // TRUSTED_PROXY_HOPS, same semantics as messaging-svc/auth-svc
}

// LoadConfig reads and validates the environment. Any invalid value is an
// error (the caller must refuse to start): a typo must never silently disable
// or weaken the feature. Errors never contain key material.
func LoadConfig(getenv func(string) string) (Config, error) {
	cfg := Config{
		TTL:              DefaultTTLSeconds * time.Second,
		RateUserPerMin:   DefaultRateUser,
		RateIPPerMin:     DefaultRateIP,
		MaxOutstanding:   DefaultMaxOutstand,
		AllowQueryToken:  true,
		TrustedProxyHops: DefaultTrustedHops,
	}

	keys, err := ParseKeys(getenv("WS_TICKET_KEYS"))
	if err != nil {
		return Config{}, fmt.Errorf("WS_TICKET_KEYS: %w", err)
	}
	cfg.Keys = keys

	intVar := func(name string, def, lo, hi int) (int, error) {
		raw := strings.TrimSpace(getenv(name))
		if raw == "" {
			return def, nil
		}
		n, err := strconv.Atoi(raw)
		if err != nil {
			return 0, fmt.Errorf("%s: not an integer", name)
		}
		if n < lo || n > hi {
			return 0, fmt.Errorf("%s: must be between %d and %d", name, lo, hi)
		}
		return n, nil
	}

	ttl, err := intVar("WS_TICKET_TTL_SECONDS", DefaultTTLSeconds, 1, MaxTTLSeconds)
	if err != nil {
		return Config{}, err
	}
	cfg.TTL = time.Duration(ttl) * time.Second

	if cfg.RateUserPerMin, err = intVar("WS_TICKET_RATE_USER_PER_MIN", DefaultRateUser, 1, 1_000_000); err != nil {
		return Config{}, err
	}
	if cfg.RateIPPerMin, err = intVar("WS_TICKET_RATE_IP_PER_MIN", DefaultRateIP, 1, 1_000_000); err != nil {
		return Config{}, err
	}
	if cfg.MaxOutstanding, err = intVar("WS_TICKET_MAX_OUTSTANDING", DefaultMaxOutstand, 1, MaxMaxOutstanding); err != nil {
		return Config{}, err
	}
	if cfg.TrustedProxyHops, err = intVar("TRUSTED_PROXY_HOPS", DefaultTrustedHops, 0, 16); err != nil {
		return Config{}, err
	}

	if raw := strings.TrimSpace(getenv("WS_ALLOW_QUERY_TOKEN")); raw != "" {
		b, perr := strconv.ParseBool(raw)
		if perr != nil {
			return Config{}, fmt.Errorf("WS_ALLOW_QUERY_TOKEN: not a boolean")
		}
		cfg.AllowQueryToken = b
	}
	return cfg, nil
}
