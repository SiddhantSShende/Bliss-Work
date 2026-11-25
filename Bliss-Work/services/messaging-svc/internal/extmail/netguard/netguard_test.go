package netguard

import (
	"context"
	"errors"
	"net"
	"net/netip"
	"testing"
)

type fakeResolver map[string][]netip.Addr

func (f fakeResolver) LookupNetIP(_ context.Context, _, host string) ([]netip.Addr, error) {
	if a, ok := f[host]; ok {
		return a, nil
	}
	return nil, &net.DNSError{Err: "no such host", Name: host, IsNotFound: true}
}

func TestCheckIPBlocksReservedRanges(t *testing.T) {
	blocked := []string{
		"127.0.0.1", "10.1.2.3", "172.16.0.1", "172.31.255.255", "192.168.1.1",
		"169.254.169.254", "100.64.0.1", "0.0.0.0", "224.0.0.1", "255.255.255.255",
		"::1", "::", "fe80::1", "fc00::1", "fd12:3456::1", "ff02::1",
		"::ffff:10.0.0.1", "::ffff:127.0.0.1", "::ffff:169.254.169.254",
		"64:ff9b::a00:1", "2001:db8::1",
	}
	for _, s := range blocked {
		if err := CheckIP(netip.MustParseAddr(s)); !errors.Is(err, ErrBlocked) {
			t.Errorf("%s: want ErrBlocked, got %v", s, err)
		}
	}
	for _, s := range []string{"8.8.8.8", "142.250.80.5", "2607:f8b0:4004:c1b::6c", "52.96.0.1"} {
		if err := CheckIP(netip.MustParseAddr(s)); err != nil {
			t.Errorf("%s: want allowed, got %v", s, err)
		}
	}
}

func TestValidateHostPort(t *testing.T) {
	p := Policy{}
	bad := []struct {
		h string
		p int
	}{
		{"", 993}, {"imap.example.com", 5432}, {"imap.example.com", 6379}, {"imap.example.com", 9092},
		{"imap.example.com", 22}, {"evil.com/x", 993}, {"a b.com", 993}, {"user@host.com", 993},
		{"host.com\r\nEHLO", 993}, {"127.0.0.1", 993}, {"169.254.169.254", 143}, {"[::1]", 993},
	}
	for _, c := range bad {
		if err := p.ValidateHostPort(c.h, c.p); !errors.Is(err, ErrBlocked) {
			t.Errorf("%q:%d: want ErrBlocked, got %v", c.h, c.p, err)
		}
	}
	for _, port := range []int{143, 993, 465, 587} {
		if err := p.ValidateHostPort("imap.example.com", port); err != nil {
			t.Errorf("port %d: %v", port, err)
		}
	}
}

func TestDialRefusesMixedAndRebindingAnswers(t *testing.T) {
	r := fakeResolver{
		"mixed.example.com":    {netip.MustParseAddr("8.8.8.8"), netip.MustParseAddr("10.0.0.5")},
		"internal.example.com": {netip.MustParseAddr("10.0.0.5")},
		"meta.example.com":     {netip.MustParseAddr("169.254.169.254")},
		"mapped.example.com":   {netip.MustParseAddr("::ffff:127.0.0.1")},
	}
	p := Policy{Resolver: r}
	for h := range r {
		if _, err := p.Dial(context.Background(), h, 993); !errors.Is(err, ErrBlocked) {
			t.Errorf("%s: want ErrBlocked, got %v", h, err)
		}
	}
}

func TestDialAllowPrivateReachesLoopbackListener(t *testing.T) {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	go func() {
		c, _ := ln.Accept()
		if c != nil {
			c.Close()
		}
	}()
	port := ln.Addr().(*net.TCPAddr).Port

	// Default policy: both the port and the address are refused.
	if _, err := (Policy{}).Dial(context.Background(), "127.0.0.1", port); !errors.Is(err, ErrBlocked) {
		t.Fatalf("default policy must refuse loopback: %v", err)
	}
	// Test policy opts in explicitly.
	c, err := (Policy{AllowPrivate: true, Ports: []int{port}}).Dial(context.Background(), "127.0.0.1", port)
	if err != nil {
		t.Fatal(err)
	}
	c.Close()
}

func TestTunnelPrefixesAndResolvedBlocksAreMarked(t *testing.T) {
	for _, s := range []string{"2002:0a00:0001::1", "2001:0:4136:e378:8000:63bf:3fff:fdd2", "64:ff9b:1::a00:1"} {
		if err := CheckIP(netip.MustParseAddr(s)); !errors.Is(err, ErrBlocked) {
			t.Errorf("%s: %v", s, err)
		}
	}
	r := fakeResolver{"internal.example.com": {netip.MustParseAddr("10.0.0.5")}}
	_, err := Policy{Resolver: r}.Dial(context.Background(), "internal.example.com", 993)
	if !errors.Is(err, ErrBlocked) || !errors.Is(err, ErrResolvedReserved) {
		t.Fatalf("name resolving to a private address must be marked so callers can hide it: %v", err)
	}
	// A literal is the caller's own input, so it is reported as such.
	_, err = Policy{}.Dial(context.Background(), "10.0.0.5", 993)
	if !errors.Is(err, ErrBlocked) || errors.Is(err, ErrResolvedReserved) {
		t.Fatalf("%v", err)
	}
}
