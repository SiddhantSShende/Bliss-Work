package scan

import (
	"context"
	"os"
	"os/exec"
	"path/filepath"
	"testing"
	"time"
)

// encryptedZip builds a real password-protected archive with the system `zip`.
func encryptedZip(t *testing.T) []byte {
	t.Helper()
	zipBin, err := exec.LookPath("zip")
	if err != nil {
		t.Skip("zip not installed")
	}
	dir := t.TempDir()
	if err := os.WriteFile(filepath.Join(dir, "secret.txt"), []byte("nothing to see here, honest\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	cmd := exec.Command(zipBin, "-q", "-P", "hunter2", "out.zip", "secret.txt")
	cmd.Dir = dir
	if out, err := cmd.CombinedOutput(); err != nil {
		t.Fatalf("zip: %v %s", err, out)
	}
	b, err := os.ReadFile(filepath.Join(dir, "out.zip"))
	if err != nil {
		t.Fatal(err)
	}
	return b
}

// clamd's default configuration calls an archive it could not open "OK". The
// shipped infra/clamav/clamd.conf (AlertEncrypted yes) must not.
// CLAMAV_HARDENED_ADDR points at a clamd started with that file; CLAMAV_TEST_ADDR at a stock one.
func TestEncryptedArchivesAreNotCalledCleanWithTheShippedConfig(t *testing.T) {
	addr := os.Getenv("CLAMAV_HARDENED_ADDR")
	if addr == "" {
		t.Skip("CLAMAV_HARDENED_ADDR not set")
	}
	data := encryptedZip(t)
	hard := &ClamAV{Addr: addr, Timeout: 30 * time.Second, MaxBytes: 25 << 20}
	if err := hard.Ping(context.Background()); err != nil {
		t.Fatalf("hardened clamd not ready: %v", err)
	}
	r, err := hard.Scan(context.Background(), data)
	if err != nil || r.Verdict != Infected {
		t.Fatalf("encrypted zip with the shipped config: %+v %v (must be quarantined, not clean)", r, err)
	}
	// Ordinary archives are still clean.
	if r, err := hard.Scan(context.Background(), []byte("PK\x05\x06"+string(make([]byte, 18)))); err != nil || r.Verdict == Infected {
		t.Logf("empty archive verdict %+v %v", r, err)
	}
	// For the record: the stock image does what the review said.
	if stock := os.Getenv("CLAMAV_TEST_ADDR"); stock != "" {
		s := &ClamAV{Addr: stock, Timeout: 30 * time.Second, MaxBytes: 25 << 20}
		if r, err := s.Scan(context.Background(), data); err == nil {
			t.Logf("stock clamd verdict for the same archive: %s", r.Verdict)
		}
	}
}
