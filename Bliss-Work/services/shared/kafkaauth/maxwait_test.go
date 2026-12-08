package kafkaauth

import (
	"bytes"
	"encoding/json"
	"log/slog"
	"strings"
	"sync"
	"testing"
	"time"
)

const def = 250 * time.Millisecond

func TestResolveMaxWait(t *testing.T) {
	cases := []struct {
		name, raw        string
		want             time.Duration
		source           string
		valid, defaulted bool
	}{
		{"unset keeps the caller's default", "", def, SourceDefault, true, true},
		{"plain value", "1000", time.Second, SourceEnv, true, false},
		{"explicitly set to the default is still env-sourced", "250", def, SourceEnv, true, false},
		{"lower bound accepted", "50", 50 * time.Millisecond, SourceEnv, true, false},
		{"upper bound accepted", "10000", 10 * time.Second, SourceEnv, true, false},
		{"below floor falls back (no busy loop)", "49", def, SourceDefault, false, true},
		{"zero falls back", "0", def, SourceDefault, false, true},
		{"negative falls back", "-5", def, SourceDefault, false, true},
		{"just above ceiling falls back (no stalled consumer)", "10001", def, SourceDefault, false, true},
		{"far above ceiling falls back", "60000", def, SourceDefault, false, true},
		{"int64-max ms (would wrap time.Duration) falls back", "9223372036854775807", def, SourceDefault, false, true},
		{"18446744073760 ms wraps Duration to ~50.4 ms (in range) so must be rejected", "18446744073760", def, SourceDefault, false, true},
		{"beyond int64 falls back (range error)", "99999999999999999999", def, SourceDefault, false, true},
		{"garbage falls back", "fast", def, SourceDefault, false, true},
		{"unit suffix is not accepted", "1s", def, SourceDefault, false, true},
		{"whitespace is not accepted", " 1000", def, SourceDefault, false, true},
		{"decimal is not accepted", "1000.5", def, SourceDefault, false, true},
		{"plus sign is parsed as a number", "+1000", time.Second, SourceEnv, true, false},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			got := resolveMaxWait(c.raw, def)
			if got.Value != c.want || got.Source != c.source || got.Valid != c.valid || got.DefaultSelected != c.defaulted {
				t.Fatalf("resolveMaxWait(%q) = %+v; want value=%v source=%s valid=%v defaultSelected=%v",
					c.raw, got, c.want, c.source, c.valid, c.defaulted)
			}
			if !c.valid && got.Reason == "" {
				t.Fatal("a rejected value must say why")
			}
			if c.valid && got.Reason != "" {
				t.Fatalf("a valid value has no reason, got %q", got.Reason)
			}
			if got.RawLen != len(c.raw) {
				t.Fatalf("RawLen = %d, want %d", got.RawLen, len(c.raw))
			}
		})
	}
}

func TestMaxWaitReadsEnv(t *testing.T) {
	t.Setenv(MaxWaitEnv, "750")
	if got := MaxWait(time.Second); got != 750*time.Millisecond {
		t.Fatalf("got %v", got)
	}
	t.Setenv(MaxWaitEnv, "")
	if got := MaxWait(time.Second); got != time.Second {
		t.Fatalf("got %v", got)
	}
	t.Setenv(MaxWaitEnv, "garbage")
	if got := MaxWait(time.Second); got != time.Second {
		t.Fatalf("got %v", got)
	}
}

func TestDefaultIsOneSecond(t *testing.T) {
	if DefaultMaxWait != 1000*time.Millisecond {
		t.Fatalf("DefaultMaxWait = %v; the measured default is 1000 ms", DefaultMaxWait)
	}
	if minMaxWaitMS != 50 || maxMaxWaitMS != 10_000 {
		t.Fatalf("validation range changed: %d..%d", minMaxWaitMS, maxMaxWaitMS)
	}
}

// capture runs fn with a JSON logger and returns the decoded lines.
func capture(t *testing.T, fn func(*slog.Logger)) []map[string]any {
	t.Helper()
	var buf bytes.Buffer
	fn(slog.New(slog.NewJSONHandler(&buf, &slog.HandlerOptions{Level: slog.LevelDebug})))
	var out []map[string]any
	for _, line := range strings.Split(strings.TrimSpace(buf.String()), "\n") {
		if line == "" {
			continue
		}
		m := map[string]any{}
		if err := json.Unmarshal([]byte(line), &m); err != nil {
			t.Fatalf("log line is not JSON: %q", line)
		}
		out = append(out, m)
	}
	return out
}

func TestStartupLog_DefaultSelected(t *testing.T) {
	t.Setenv(MaxWaitEnv, "")
	maxWaitLogOnce = sync.Once{}
	lines := capture(t, LogMaxWait)
	if len(lines) != 1 {
		t.Fatalf("want exactly one startup line, got %d", len(lines))
	}
	l := lines[0]
	if l["level"] != "INFO" || l["max_wait_ms"] != float64(1000) || l["source"] != SourceDefault ||
		l["default_selected"] != true || l["valid"] != true || l["default_ms"] != float64(1000) {
		t.Fatalf("unexpected line: %v", l)
	}
}

func TestStartupLog_EnvOverride(t *testing.T) {
	t.Setenv(MaxWaitEnv, "400")
	maxWaitLogOnce = sync.Once{}
	l := capture(t, LogMaxWait)[0]
	if l["level"] != "INFO" || l["max_wait_ms"] != float64(400) || l["source"] != SourceEnv ||
		l["default_selected"] != false || l["valid"] != true {
		t.Fatalf("unexpected line: %v", l)
	}
}

func TestStartupLog_RejectedValueWarnsAndNeverEchoesIt(t *testing.T) {
	const secretish = "hunter2-super-secret-token-value"
	t.Setenv(MaxWaitEnv, secretish) // a mistake: something sensitive pasted into the wrong variable
	maxWaitLogOnce = sync.Once{}
	var buf bytes.Buffer
	LogMaxWait(slog.New(slog.NewJSONHandler(&buf, nil)))
	raw := buf.String()
	if strings.Contains(raw, "hunter2") || strings.Contains(raw, secretish) {
		t.Fatalf("the rejected raw value was logged: %s", raw)
	}
	m := map[string]any{}
	if err := json.Unmarshal([]byte(strings.TrimSpace(raw)), &m); err != nil {
		t.Fatal(err)
	}
	if m["level"] != "WARN" || m["valid"] != false || m["default_selected"] != true ||
		m["max_wait_ms"] != float64(1000) || m["source"] != SourceDefault ||
		m["raw_len"] != float64(len(secretish)) || m["reason"] == nil {
		t.Fatalf("unexpected line: %v", m)
	}
}

func TestStartupLog_OnlyOnce(t *testing.T) {
	t.Setenv(MaxWaitEnv, "")
	maxWaitLogOnce = sync.Once{}
	lines := capture(t, func(lg *slog.Logger) {
		for i := 0; i < 5; i++ {
			LogMaxWait(lg) // e.g. wired in two places, or called per reader by mistake
		}
	})
	if len(lines) != 1 {
		t.Fatalf("logged %d times, want 1", len(lines))
	}
}

// What is logged must be what the readers use: both go through resolveMaxWait.
func TestLogAndReadersAgree(t *testing.T) {
	for _, raw := range []string{"", "400", "49", "x", "18446744073760"} {
		t.Setenv(MaxWaitEnv, raw)
		want := ResolveMaxWait(DefaultMaxWait).Value
		if got := MaxWait(DefaultMaxWait); got != want {
			t.Fatalf("raw=%q: reader value %v != resolved %v", raw, got, want)
		}
	}
}
