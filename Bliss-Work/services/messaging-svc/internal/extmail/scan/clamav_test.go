package scan

import (
	"archive/zip"
	"bytes"
	"context"
	"net"
	"os"
	"strings"
	"testing"
	"time"
)

// Against a REAL clamd. Opt-in: CLAMAV_TEST_ADDR=127.0.0.1:53310 (see
// docs/external-mail/DEPLOYMENT.md (Test plan and evidence)). The EICAR string is the industry-standard
// harmless test file every AV engine detects by design.
const eicar = `X5O!P%@AP[4\PZX54(P^)7CC)7}$EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*`

func realClam(t *testing.T) *ClamAV {
	addr := os.Getenv("CLAMAV_TEST_ADDR")
	if addr == "" {
		t.Skip("CLAMAV_TEST_ADDR not set")
	}
	c := &ClamAV{Addr: addr, Timeout: 30 * time.Second, MaxBytes: 25 << 20}
	if err := c.Ping(context.Background()); err != nil {
		t.Fatalf("clamd at %s not ready: %v", addr, err)
	}
	return c
}

func TestRealClamdCleanAndEICAR(t *testing.T) {
	c := realClam(t)
	r, err := c.Scan(context.Background(), []byte("hello, this is a perfectly ordinary document\n"))
	if err != nil || r.Verdict != Clean {
		t.Fatalf("clean: %+v %v", r, err)
	}
	r, err = c.Scan(context.Background(), []byte(eicar))
	if err != nil || r.Verdict != Infected || !strings.Contains(strings.ToLower(r.Signature), "eicar") {
		t.Fatalf("eicar: %+v %v", r, err)
	}
}

// A multi-chunk stream (> 3 × 64 KiB) containing EICAR inside a ZIP: proves the
// INSTREAM chunking is correct across boundaries AND that archives are opened.
func TestRealClamdFindsEICARInsideALargeArchive(t *testing.T) {
	c := realClam(t)
	var buf bytes.Buffer
	zw := zip.NewWriter(&buf)
	pad, _ := zw.CreateHeader(&zip.FileHeader{Name: "pad.bin", Method: zip.Store})
	junk := make([]byte, 3*chunk+17)
	for i := range junk {
		junk[i] = byte(i*7 + i>>8) // incompressible-ish, deterministic
	}
	_, _ = pad.Write(junk)
	bad, _ := zw.Create("harmless.txt")
	_, _ = bad.Write([]byte(eicar))
	_ = zw.Close()
	if buf.Len() < 3*chunk {
		t.Fatalf("test archive too small to span chunks: %d", buf.Len())
	}
	r, err := c.Scan(context.Background(), buf.Bytes())
	if err != nil || r.Verdict != Infected {
		t.Fatalf("eicar in zip: %+v %v", r, err)
	}
	// The same archive without the payload is clean.
	var ok bytes.Buffer
	zw = zip.NewWriter(&ok)
	pad, _ = zw.CreateHeader(&zip.FileHeader{Name: "pad.bin", Method: zip.Store})
	_, _ = pad.Write(junk)
	_ = zw.Close()
	if r, err := c.Scan(context.Background(), ok.Bytes()); err != nil || r.Verdict != Clean {
		t.Fatalf("clean zip: %+v %v", r, err)
	}
}

func TestRealClamdOversizeIsRefusedNotCalledClean(t *testing.T) {
	c := realClam(t)
	c.MaxBytes = 100
	r, err := c.Scan(context.Background(), make([]byte, 1000))
	if err == nil || r.Verdict == Clean {
		t.Fatalf("%+v %v", r, err)
	}
}

func TestUnreachableScannerFailsClosed(t *testing.T) {
	ln, _ := net.Listen("tcp", "127.0.0.1:0")
	addr := ln.Addr().String()
	ln.Close() // nothing listens here now
	c := &ClamAV{Addr: addr, Timeout: time.Second}
	r, err := c.Scan(context.Background(), []byte("x"))
	if err == nil || r.Verdict != Unavailable {
		t.Fatalf("%+v %v", r, err)
	}
	if err := c.Ping(context.Background()); err == nil {
		t.Fatal("Ping must fail")
	}
}

func TestHungScannerTimesOutAndFailsClosed(t *testing.T) {
	ln, _ := net.Listen("tcp", "127.0.0.1:0")
	defer ln.Close()
	go func() {
		for {
			conn, err := ln.Accept()
			if err != nil {
				return
			}
			_ = conn // accept and say nothing, forever
		}
	}()
	c := &ClamAV{Addr: ln.Addr().String(), Timeout: 300 * time.Millisecond}
	start := time.Now()
	r, err := c.Scan(context.Background(), []byte("x"))
	if err == nil || r.Verdict != Unavailable {
		t.Fatalf("%+v %v", r, err)
	}
	if time.Since(start) > 3*time.Second {
		t.Fatalf("scan did not honour its timeout: %v", time.Since(start))
	}
}

func TestContextCancelStopsScan(t *testing.T) {
	ln, _ := net.Listen("tcp", "127.0.0.1:0")
	defer ln.Close()
	go func() {
		for {
			if c, err := ln.Accept(); err != nil {
				return
			} else {
				_ = c
			}
		}
	}()
	ctx, cancel := context.WithCancel(context.Background())
	c := &ClamAV{Addr: ln.Addr().String(), Timeout: 30 * time.Second}
	go func() { time.Sleep(200 * time.Millisecond); cancel() }()
	start := time.Now()
	r, err := c.Scan(ctx, []byte("x"))
	if err == nil || r.Verdict == Clean || time.Since(start) > 5*time.Second {
		t.Fatalf("%+v %v after %v", r, err, time.Since(start))
	}
}
