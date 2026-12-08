// DEFERRED FEATURE — BLISSWORK EXTERNAL MAIL V2
//
// Intentionally retained for future Google/Microsoft SSO email integration.
// External Mail is temporarily disabled.
// DO NOT DELETE as dead code.
// DO NOT REMOVE associated services, interfaces, models, routes,
// migrations, or frontend components.
// Reactivation requires approved External Mail V2 implementation.
// See docs/architecture/DEFERRED_EXTERNAL_MAIL_V2.md.

// Package netguard dials tenant-supplied mail hosts without letting a tenant
// aim the service at its own network.
//
// Aerion is a desktop app: the user's own LAN is legitimately reachable from it.
// A multi-tenant server that dials a host:port a customer typed into a form is a
// different thing — it is a request-forgery primitive against the metadata
// endpoint, Postgres, Kafka, Redis, Vault and every other service on the
// compose network. So:
//
//   - the host is resolved HERE, every resolved address is checked, and the
//     connection goes to the checked IP literal — never back through the
//     resolver — which closes the DNS-rebinding window between check and use;
//   - only mail ports are allowed;
//   - loopback, private, link-local, CGNAT, multicast, unspecified and
//     IPv4-mapped/embedded forms of all of those are refused.
package netguard

import (
	"context"
	"errors"
	"fmt"
	"net"
	"net/netip"
	"strconv"
	"strings"
	"time"
)

// ErrBlocked is returned for any destination the policy forbids. It is a
// permanent error: retrying the same account configuration can never succeed.
var ErrBlocked = errors.New("destination not permitted")

// ErrResolvedReserved marks a block that was only discovered AFTER name
// resolution. Callers show the user a generic "unreachable" for it: telling a
// tenant "that name resolves to a private address" would let them enumerate
// internal service names.
var ErrResolvedReserved = errors.New("resolved to a reserved address")

// DefaultPorts are the mail submission/retrieval ports a tenant may use.
var DefaultPorts = []int{143, 993, 465, 587}

// Policy is the dial policy. The zero value is the production policy.
type Policy struct {
	// Ports overrides DefaultPorts when non-nil.
	Ports []int
	// AllowPrivate disables the address check. Tests and a local dev stack only;
	// it must never be set from tenant input.
	AllowPrivate bool
	// Resolver overrides net.DefaultResolver (tests).
	Resolver interface {
		LookupNetIP(ctx context.Context, network, host string) ([]netip.Addr, error)
	}
	// Timeout bounds the TCP connect (not the resolve). Zero means 15s.
	Timeout time.Duration
}

var blockedPrefixes = mustPrefixes(
	"0.0.0.0/8",       // "this network"
	"10.0.0.0/8",      // RFC 1918
	"100.64.0.0/10",   // CGNAT — also where some clouds put internal services
	"127.0.0.0/8",     // loopback
	"169.254.0.0/16",  // link-local, incl. the 169.254.169.254 metadata address
	"172.16.0.0/12",   // RFC 1918
	"192.0.0.0/24",    // IETF protocol assignments
	"192.0.2.0/24",    // TEST-NET-1
	"192.168.0.0/16",  // RFC 1918
	"198.18.0.0/15",   // benchmarking
	"198.51.100.0/24", // TEST-NET-2
	"203.0.113.0/24",  // TEST-NET-3
	"224.0.0.0/4",     // multicast
	"240.0.0.0/4",     // reserved + broadcast
	"::/128",          // unspecified
	"::1/128",         // loopback
	"64:ff9b::/96",    // NAT64 — embeds an arbitrary IPv4
	"64:ff9b:1::/48",  // local-use NAT64
	"2002::/16",       // 6to4 — embeds an arbitrary IPv4
	"2001::/32",       // Teredo — embeds an arbitrary IPv4
	"100::/64",        // discard-only
	"fc00::/7",        // unique local
	"fe80::/10",       // link-local
	"ff00::/8",        // multicast
	"2001:db8::/32",   // documentation
)

func mustPrefixes(cidrs ...string) []netip.Prefix {
	out := make([]netip.Prefix, 0, len(cidrs))
	for _, c := range cidrs {
		out = append(out, netip.MustParsePrefix(c))
	}
	return out
}

// CheckIP reports whether ip is a public unicast address a tenant may reach.
func CheckIP(ip netip.Addr) error {
	// Unmap first so ::ffff:10.0.0.1 is judged as 10.0.0.1.
	ip = ip.Unmap().WithZone("")
	if !ip.IsValid() {
		return fmt.Errorf("%w: invalid address", ErrBlocked)
	}
	for _, p := range blockedPrefixes {
		if p.Contains(ip) {
			return fmt.Errorf("%w: address in reserved range", ErrBlocked)
		}
	}
	if ip.IsLoopback() || ip.IsPrivate() || ip.IsLinkLocalUnicast() || ip.IsLinkLocalMulticast() ||
		ip.IsMulticast() || ip.IsUnspecified() || ip.IsInterfaceLocalMulticast() {
		return fmt.Errorf("%w: address in reserved range", ErrBlocked)
	}
	return nil
}

// ValidateHostPort checks the parts of a destination that need no DNS: a
// well-formed hostname (or IP literal) and an allowed port. Called when an
// account is saved so a bad configuration is rejected up front, and again by
// Dial because the DNS answer can change.
func (p Policy) ValidateHostPort(host string, port int) error {
	host = strings.TrimSpace(host)
	if host == "" || len(host) > 253 {
		return fmt.Errorf("%w: invalid host", ErrBlocked)
	}
	for _, r := range host {
		// Letters, digits, dot, hyphen, colon (IPv6) only. Rejects whitespace,
		// control bytes, '/', '@', '%' and everything else that lets a "host"
		// smuggle a second destination into a URL or a command.
		if !(r >= 'a' && r <= 'z' || r >= 'A' && r <= 'Z' || r >= '0' && r <= '9' || r == '.' || r == '-' || r == ':') {
			return fmt.Errorf("%w: invalid host", ErrBlocked)
		}
	}
	if !p.portAllowed(port) {
		return fmt.Errorf("%w: port %d is not a mail port", ErrBlocked, port)
	}
	if ip, err := netip.ParseAddr(host); err == nil && !p.AllowPrivate {
		return CheckIP(ip)
	}
	return nil
}

func (p Policy) portAllowed(port int) bool {
	ports := p.Ports
	if ports == nil {
		ports = DefaultPorts
	}
	for _, a := range ports {
		if a == port {
			return true
		}
	}
	return false
}

// Dial resolves host, verifies EVERY address, and connects to the first
// reachable one by IP literal. All addresses are checked — not just the one
// that gets used — so a name that mixes a public and a private record is
// refused outright rather than depending on resolver ordering.
func (p Policy) Dial(ctx context.Context, host string, port int) (net.Conn, error) {
	if err := p.ValidateHostPort(host, port); err != nil {
		return nil, err
	}
	addrs, err := p.resolve(ctx, host)
	if err != nil {
		return nil, fmt.Errorf("resolve %q: %w", host, err)
	}
	if len(addrs) == 0 {
		return nil, fmt.Errorf("resolve %q: no addresses", host)
	}
	if !p.AllowPrivate {
		for _, a := range addrs {
			if err := CheckIP(a); err != nil {
				if _, isLiteral := parseLiteral(host); isLiteral {
					return nil, err
				}
				return nil, fmt.Errorf("%w: %w", err, ErrResolvedReserved)
			}
		}
	}
	timeout := p.Timeout
	if timeout <= 0 {
		timeout = 15 * time.Second
	}
	d := net.Dialer{Timeout: timeout}
	var last error
	for _, a := range addrs {
		c, err := d.DialContext(ctx, "tcp", net.JoinHostPort(a.String(), strconv.Itoa(port)))
		if err == nil {
			return c, nil
		}
		last = err
		if ctx.Err() != nil {
			break
		}
	}
	return nil, fmt.Errorf("connect %s:%d: %w", host, port, last)
}

func parseLiteral(host string) (netip.Addr, bool) {
	a, err := netip.ParseAddr(host)
	return a, err == nil
}

func (p Policy) resolve(ctx context.Context, host string) ([]netip.Addr, error) {
	if ip, err := netip.ParseAddr(host); err == nil {
		return []netip.Addr{ip}, nil
	}
	r := p.Resolver
	if r == nil {
		r = net.DefaultResolver
	}
	return r.LookupNetIP(ctx, "ip", host)
}
