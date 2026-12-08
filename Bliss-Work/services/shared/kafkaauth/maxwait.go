package kafkaauth

import (
	"log/slog"
	"os"
	"strconv"
	"sync"
	"time"
)

// Consumer long-poll tuning.
//
// kafka-go's Reader runs one fetch goroutine per assigned partition, and each
// of them issues a Fetch that the broker parks for up to MaxWait when the
// partition has nothing new. An idle consumer therefore costs roughly
//
//	assigned partitions ÷ MaxWait   fetch requests per second
//
// per process, forever. ws-gateway holds 72 partitions at 250 ms (≈288 req/s)
// and sat at ~80 KB/s each way against a broker that had single-digit events
// in every topic. The broker answers a Fetch the instant data exists
// (MinBytes is 1), so MaxWait is an idle-polling cost knob and not a delivery
// latency floor: a message produced while a Fetch is parked is returned
// immediately, without waiting for the timer.
//
// Every deployment is different (partition counts, broker shape), so the value
// is an operator setting. Names are KAFKA_CONSUMER_MAX_WAIT_MS (all consumers
// in the process) — a per-service override can be added the same way if one is
// ever needed.

// MaxWaitEnv is the environment variable that overrides a consumer's MaxWait.
const MaxWaitEnv = "KAFKA_CONSUMER_MAX_WAIT_MS"

// DefaultMaxWait is the value every consumer uses when the variable is unset
// or unusable. One constant for every service, so they cannot drift apart; the
// value was chosen from measurement (docs/performance-remediation/).
const DefaultMaxWait = time.Second

// Bounds. Below the floor the setting only burns broker CPU; above the ceiling
// shutdown and consumer-group rebalances stall behind a parked Fetch, so an
// out-of-range value is rejected, not clamped silently.
const (
	minMaxWaitMS int64 = 50
	maxMaxWaitMS int64 = 10_000
)

// Source says where the effective value came from.
const (
	SourceDefault = "default"
	SourceEnv     = "env:" + MaxWaitEnv
)

// MaxWaitSetting is the resolved long-poll setting and how it was reached.
// It carries no copy of the raw environment value: only its length, so a
// mistake (a secret pasted into the wrong variable) cannot be logged.
type MaxWaitSetting struct {
	Value  time.Duration // effective MaxWait; always inside the valid range
	Source string        // SourceDefault or SourceEnv
	// DefaultSelected is true when Value is the default, whether because the variable is unset or because
	// it was rejected.
	DefaultSelected bool
	// Valid is false only when the variable was set to something unusable (Value is then the default).
	Valid  bool
	Reason string // why it was rejected; empty when Valid
	RawLen int    // length of the raw variable, 0 when unset
}

// ResolveMaxWait is the single place the setting is parsed. Both MaxWait (used
// by the readers) and the startup log use it, so what is logged is what runs.
//
// The value is whole milliseconds in [50, 10000]. Anything else (non-numeric,
// out of range, unit suffix, whitespace) is rejected and the default is used —
// a typo must never become a busy loop or a stalled consumer.
func ResolveMaxWait(def time.Duration) MaxWaitSetting {
	return resolveMaxWait(os.Getenv(MaxWaitEnv), def)
}

func resolveMaxWait(raw string, def time.Duration) MaxWaitSetting {
	if raw == "" {
		return MaxWaitSetting{Value: def, Source: SourceDefault, DefaultSelected: true, Valid: true}
	}
	rejected := func(reason string) MaxWaitSetting {
		return MaxWaitSetting{Value: def, Source: SourceDefault, DefaultSelected: true, Valid: false, Reason: reason, RawLen: len(raw)}
	}
	ms, err := strconv.ParseInt(raw, 10, 64)
	if err != nil {
		return rejected("not a whole number of milliseconds")
	}
	// Compare in milliseconds BEFORE converting: time.Duration(ms)*time.Millisecond
	// wraps for ms > ~9.2e12 and a wrapped value can land inside the valid range.
	if ms < minMaxWaitMS || ms > maxMaxWaitMS {
		return rejected("outside the allowed range 50..10000 ms")
	}
	v := time.Duration(ms) * time.Millisecond
	return MaxWaitSetting{Value: v, Source: SourceEnv, DefaultSelected: false, Valid: true, RawLen: len(raw)}
}

// MaxWait returns the long-poll duration a consumer should use.
func MaxWait(def time.Duration) time.Duration { return ResolveMaxWait(def).Value }

var maxWaitLogOnce sync.Once

// LogMaxWait writes ONE startup line stating the effective MaxWait, where it
// came from, whether the variable was valid and whether the default was
// selected. Call it from main after the logger exists; later calls are no-ops,
// so wiring it in two places cannot double-log. A rejected value is logged at
// WARN (the service still starts, on the default).
func LogMaxWait(log *slog.Logger) {
	maxWaitLogOnce.Do(func() { logMaxWait(log, ResolveMaxWait(DefaultMaxWait)) })
}

func logMaxWait(log *slog.Logger, s MaxWaitSetting) {
	attrs := []any{
		"max_wait_ms", s.Value.Milliseconds(),
		"source", s.Source,
		"default_selected", s.DefaultSelected,
		"valid", s.Valid,
		"default_ms", DefaultMaxWait.Milliseconds(),
		"min_ms", minMaxWaitMS,
		"max_ms", maxMaxWaitMS,
	}
	if !s.Valid {
		log.Warn("kafka consumer MaxWait: "+MaxWaitEnv+" rejected, using default",
			append(attrs, "reason", s.Reason, "raw_len", s.RawLen)...)
		return
	}
	log.Info("kafka consumer MaxWait", attrs...)
}
