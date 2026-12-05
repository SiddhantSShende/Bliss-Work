// NOT RUN — NON-PRODUCTION HOST REQUIRED (written source-only on the production VM).
package wsticket

import (
	"encoding/base64"
	"strings"
	"testing"
	"time"
)

func TestNewTicket_FormatAndUniqueness(t *testing.T) {
	seen := map[string]bool{}
	for i := 0; i < 1000; i++ {
		tk, err := NewTicket()
		if err != nil {
			t.Fatal(err)
		}
		if len(tk) != 43 || !ValidTicket(tk) {
			t.Fatalf("bad ticket %q", tk)
		}
		if strings.ContainsAny(tk, "=+/") {
			t.Fatalf("ticket must be unpadded base64url: %q", tk)
		}
		if seen[tk] {
			t.Fatal("duplicate ticket")
		}
		seen[tk] = true
	}
}

func TestValidTicket(t *testing.T) {
	good, _ := NewTicket()
	// The 43rd character of a canonical 32-byte encoding has its low 2 bits
	// zero, so 'B' (value 1) there is always non-canonical and must be refused.
	nonCanonical := good[:42] + "B"
	cases := map[string]string{
		"empty":                  "",
		"short":                  good[:42],
		"long":                   good + "A",
		"padding":                good[:42] + "=",
		"space":                  good[:42] + " ",
		"standard-alphabet char": good[:42] + "+",
		"non-canonical trailing": nonCanonical,
		"31 bytes":               base64.RawURLEncoding.EncodeToString(make([]byte, 31)),
		"33 bytes":               base64.RawURLEncoding.EncodeToString(make([]byte, 33)),
	}
	for name, s := range cases {
		if ValidTicket(s) {
			t.Errorf("%s: accepted %q", name, s)
		}
	}
	if !ValidTicket(good) {
		t.Fatal("generated ticket must validate")
	}
}

func TestNormalizeOrigin(t *testing.T) {
	ok := map[string]string{
		"https://app.blissworknetwork.com":     "https://app.blissworknetwork.com",
		"HTTPS://App.BlissWorkNetwork.com":     "https://app.blissworknetwork.com",
		"https://app.blissworknetwork.com:443": "https://app.blissworknetwork.com",
		"http://localhost:5173":                "http://localhost:5173",
		"http://localhost:80":                  "http://localhost",
		"http://[::1]:8080":                    "http://[::1]:8080",
		"http://[::1]":                         "http://[::1]",
		"null":                                 "desktop",
		"file://":                              "desktop",
		"file:///C:/app/index.html":            "desktop",
		"app://bliss":                          "desktop",
		"APP://x":                              "desktop",
	}
	for in, want := range ok {
		got, valid := NormalizeOrigin(in)
		if !valid || got != want {
			t.Errorf("NormalizeOrigin(%q) = %q,%v want %q", in, got, valid, want)
		}
	}
	for _, in := range []string{"", " ", "ftp://x", "https://", "https://u:p@h", "https://h/path", "https://h?q=1", "https://h#f", "https://h:abc", "http://[::1", "justtext", "chrome-extension://abc"} {
		if got, valid := NormalizeOrigin(in); valid {
			t.Errorf("NormalizeOrigin(%q) accepted as %q", in, got)
		}
	}
}

func TestOriginClass(t *testing.T) {
	for in, want := range map[string]string{
		"null": "desktop", "file://": "desktop", "https://app.blissworknetwork.com": "web_or_mobile", "": "unknown", "junk": "unknown",
	} {
		if got := OriginClass(in); got != want {
			t.Errorf("OriginClass(%q) = %q want %q", in, got, want)
		}
	}
}

func TestClientIP(t *testing.T) {
	cases := []struct {
		name, remote, xff string
		hops              int
		want              string
	}{
		{"peer only, hops 0 ignores header", "10.0.0.9:1234", "1.1.1.1", 0, "10.0.0.9"},
		{"one hop takes rightmost", "10.0.0.9:1234", "9.9.9.9, 1.1.1.1", 1, "1.1.1.1"},
		{"two hops takes second from right", "10.0.0.9:1234", "1.1.1.1, 192.168.30.2", 2, "1.1.1.1"},
		{"client-supplied leftmost never trusted", "10.0.0.9:1234", "6.6.6.6, 1.1.1.1", 1, "1.1.1.1"},
		{"fewer entries than hops falls back to peer", "10.0.0.9:1234", "1.1.1.1", 2, "10.0.0.9"},
		{"no header falls back to peer", "10.0.0.9:1234", "", 1, "10.0.0.9"},
		{"remote without port", "10.0.0.9", "", 1, "10.0.0.9"},
		{"empty entries ignored", "10.0.0.9:1", " , 1.1.1.1 ,", 1, "1.1.1.1"},
	}
	for _, c := range cases {
		if got := ClientIP(c.remote, c.xff, c.hops); got != c.want {
			t.Errorf("%s: got %q want %q", c.name, got, c.want)
		}
	}
}

func TestLoadConfig(t *testing.T) {
	env := func(m map[string]string) func(string) string { return func(k string) string { return m[k] } }
	k32 := base64.StdEncoding.EncodeToString(make([]byte, 32))

	cfg, err := LoadConfig(env(nil))
	if err != nil || cfg.Keys != nil || cfg.TTL != 30*time.Second || cfg.RateUserPerMin != 10 || cfg.RateIPPerMin != 60 ||
		cfg.MaxOutstanding != 5 || !cfg.AllowQueryToken || cfg.TrustedProxyHops != 1 {
		t.Fatalf("defaults wrong: %+v %v", cfg, err)
	}
	cfg, err = LoadConfig(env(map[string]string{
		"WS_TICKET_KEYS": "k1:" + k32, "WS_TICKET_TTL_SECONDS": "60", "WS_TICKET_RATE_USER_PER_MIN": "3",
		"WS_ALLOW_QUERY_TOKEN": "false", "TRUSTED_PROXY_HOPS": "2", "WS_TICKET_MAX_OUTSTANDING": "2",
	}))
	if err != nil || cfg.Keys == nil || cfg.TTL != 60*time.Second || cfg.RateUserPerMin != 3 || cfg.AllowQueryToken || cfg.TrustedProxyHops != 2 || cfg.MaxOutstanding != 2 {
		t.Fatalf("overrides wrong: %+v %v", cfg, err)
	}
	for name, m := range map[string]map[string]string{
		"ttl over hard max": {"WS_TICKET_TTL_SECONDS": "61"},
		"ttl zero":          {"WS_TICKET_TTL_SECONDS": "0"},
		"ttl text":          {"WS_TICKET_TTL_SECONDS": "thirty"},
		"bad bool":          {"WS_ALLOW_QUERY_TOKEN": "maybe"},
		"bad keys":          {"WS_TICKET_KEYS": "k1:short"},
		"outstanding huge":  {"WS_TICKET_MAX_OUTSTANDING": "51"},
		"negative hops":     {"TRUSTED_PROXY_HOPS": "-1"},
		"user rate zero":    {"WS_TICKET_RATE_USER_PER_MIN": "0"},
	} {
		if _, err := LoadConfig(env(m)); err == nil {
			t.Errorf("%s: want startup error", name)
		}
	}
}
