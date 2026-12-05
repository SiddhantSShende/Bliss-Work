package wsticket

import (
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"net"
	"strings"
)

// ticketBytes of entropy (256 bits). The encoded form is always 43 chars.
const (
	ticketBytes   = 32
	ticketEncoded = 43
)

var b64 = base64.RawURLEncoding // unpadded base64url, the only encoding used on the wire

// NewTicket returns 32 bytes from the OS CSPRNG, base64url (unpadded). It
// contains no identity, tenant or claim.
func NewTicket() (string, error) {
	var raw [ticketBytes]byte
	if _, err := rand.Read(raw[:]); err != nil {
		return "", err
	}
	return b64.EncodeToString(raw[:]), nil
}

// ValidTicket reports whether s is a canonical 43-char base64url encoding of
// 32 bytes. Anything else is rejected before Redis is touched.
func ValidTicket(s string) bool {
	if len(s) != ticketEncoded {
		return false
	}
	raw, err := b64.Strict().DecodeString(s)
	return err == nil && len(raw) == ticketBytes
}

func sha256Hex(s string) string {
	sum := sha256.Sum256([]byte(s))
	return hex.EncodeToString(sum[:])
}

// TicketHash is the lowercase hex SHA-256 of the 43 ASCII characters the client
// holds. It — never the ticket — appears in Redis keys and in the AAD.
func TicketHash(ticket string) string { return sha256Hex(ticket) }

// SIDHash keys the revoked-session marker (never the raw session id).
func SIDHash(sid string) string { return sha256Hex(sid) }

// NormalizeOrigin canonicalises an Origin for binding. The three desktop
// literals the gateway's policy already allows (null, file://*, app://*) are one
// class, "desktop". Web origins are scheme://host[:port], lowercase, default
// port stripped. ok=false for anything else (including a bare empty string).
func NormalizeOrigin(origin string) (norm string, ok bool) {
	o := strings.TrimSpace(origin)
	if o == "" {
		return "", false
	}
	lo := strings.ToLower(o)
	if lo == "null" || strings.HasPrefix(lo, "file://") || strings.HasPrefix(lo, "app://") {
		return "desktop", true
	}
	scheme, rest, found := strings.Cut(lo, "://")
	if !found || (scheme != "http" && scheme != "https") {
		return "", false
	}
	if rest == "" || strings.ContainsAny(rest, "/?#@ ") {
		return "", false // userinfo, path, query, fragment are never part of an Origin
	}
	host, port := rest, ""
	if strings.HasPrefix(rest, "[") { // IPv6 literal: [::1] or [::1]:8080
		end := strings.Index(rest, "]")
		if end < 0 {
			return "", false
		}
		host = rest[:end+1]
		if tail := rest[end+1:]; tail != "" {
			if !strings.HasPrefix(tail, ":") {
				return "", false
			}
			port = tail[1:]
		}
	} else if i := strings.LastIndex(rest, ":"); i >= 0 {
		host, port = rest[:i], rest[i+1:]
	}
	if host == "" || host == "[]" {
		return "", false
	}
	for _, c := range port {
		if c < '0' || c > '9' {
			return "", false
		}
	}
	if (scheme == "http" && port == "80") || (scheme == "https" && port == "443") {
		port = ""
	}
	if port != "" {
		return scheme + "://" + host + ":" + port, true
	}
	return scheme + "://" + host, true
}

// OriginClass is the bounded metrics label for an Origin: it never carries a
// host name. Mobile and web both present a web origin, so they are one class.
func OriginClass(origin string) string {
	n, ok := NormalizeOrigin(origin)
	switch {
	case !ok:
		return "unknown"
	case n == "desktop":
		return "desktop"
	default:
		return "web_or_mobile"
	}
}

// ClientIP derives the caller's address for rate limiting with the platform's
// TRUSTED_PROXY_HOPS convention (messaging-svc ratelimit_clientip.go): index
// from the RIGHT of X-Forwarded-For, fall back to the socket peer when there are
// fewer entries than hops (fail-safe: narrows the bucket, never widens it).
// hops == 0 ignores the header entirely.
func ClientIP(remoteAddr, xForwardedFor string, hops int) string {
	if hops > 0 && xForwardedFor != "" {
		parts := make([]string, 0, 4)
		for _, p := range strings.Split(xForwardedFor, ",") {
			if p = strings.TrimSpace(p); p != "" {
				parts = append(parts, p)
			}
		}
		if len(parts) >= hops {
			if ip := parts[len(parts)-hops]; ip != "" {
				return ip
			}
		}
	}
	host, _, err := net.SplitHostPort(remoteAddr)
	if err != nil {
		return remoteAddr
	}
	return host
}
