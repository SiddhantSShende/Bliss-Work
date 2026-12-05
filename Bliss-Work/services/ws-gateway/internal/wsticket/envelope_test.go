// NOT RUN — NON-PRODUCTION HOST REQUIRED (written source-only on the production VM).
package wsticket

import (
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"os"
	"strings"
	"testing"
)

type vector struct {
	KeyHex               string `json:"key_hex"`
	Kid                  string `json:"kid"`
	Ticket               string `json:"ticket"`
	TicketSHA256Hex      string `json:"ticket_sha256_hex"`
	RedisKey             string `json:"redis_key"`
	NonceHex             string `json:"nonce_hex"`
	Plaintext            string `json:"plaintext"`
	AAD                  string `json:"aad"`
	CiphertextAndTagHex  string `json:"ciphertext_and_tag_hex"`
	Envelope             string `json:"envelope"`
}

func loadVector(t *testing.T) (vector, *Keyring) {
	t.Helper()
	raw, err := os.ReadFile("../../../../contracts/ws-ticket/vector.json")
	if err != nil {
		t.Fatalf("read shared vector: %v", err)
	}
	var v vector
	if err := json.Unmarshal(raw, &v); err != nil {
		t.Fatalf("parse vector: %v", err)
	}
	key, err := hex.DecodeString(v.KeyHex)
	if err != nil {
		t.Fatal(err)
	}
	kr, err := ParseKeys(v.Kid + ":" + base64.StdEncoding.EncodeToString(key))
	if err != nil {
		t.Fatalf("ParseKeys: %v", err)
	}
	return v, kr
}

// The vector was produced by Python's `cryptography` AESGCM — an implementation
// independent of crypto/cipher and of the Rust gateway's ring. Passing both
// halves means this implementation agrees byte-for-byte with that reference.
func TestKnownAnswerVector_DerivedValues(t *testing.T) {
	v, _ := loadVector(t)
	if got := TicketHash(v.Ticket); got != v.TicketSHA256Hex {
		t.Fatalf("TicketHash = %s, want %s", got, v.TicketSHA256Hex)
	}
	if got := ticketKey(v.TicketSHA256Hex); got != v.RedisKey {
		t.Fatalf("redis key = %s, want %s", got, v.RedisKey)
	}
	if got := string(aadFor(v.Kid, v.TicketSHA256Hex)); got != v.AAD {
		t.Fatalf("AAD = %q, want %q", got, v.AAD)
	}
	if !ValidTicket(v.Ticket) {
		t.Fatal("vector ticket must be a valid ticket")
	}
}

func TestKnownAnswerVector_Decrypt(t *testing.T) {
	v, kr := loadVector(t)
	rec, err := kr.Open(v.Ticket, v.Envelope)
	if err != nil {
		t.Fatalf("Open(vector): %v", err)
	}
	got, _ := marshalRecord(*rec)
	if string(got) != v.Plaintext {
		t.Fatalf("plaintext mismatch:\n got %s\nwant %s", got, v.Plaintext)
	}
}

func TestKnownAnswerVector_Encrypt(t *testing.T) {
	v, kr := loadVector(t)
	var rec Record
	if err := json.Unmarshal([]byte(v.Plaintext), &rec); err != nil {
		t.Fatal(err)
	}
	nonce, _ := hex.DecodeString(v.NonceHex)
	env, err := kr.sealWithNonce(v.Ticket, rec, nonce)
	if err != nil {
		t.Fatal(err)
	}
	if env != v.Envelope {
		t.Fatalf("envelope mismatch:\n got %s\nwant %s", env, v.Envelope)
	}
}

func TestSealOpenRoundTrip_FreshNonceEachTime(t *testing.T) {
	v, kr := loadVector(t)
	var rec Record
	_ = json.Unmarshal([]byte(v.Plaintext), &rec)
	a, _ := kr.Seal(v.Ticket, rec)
	b, _ := kr.Seal(v.Ticket, rec)
	if a == b {
		t.Fatal("two seals of the same record must differ (random nonce)")
	}
	for _, e := range []string{a, b} {
		if _, err := kr.Open(v.Ticket, e); err != nil {
			t.Fatalf("round trip: %v", err)
		}
	}
}

func flipB64(s string) string { // change one character, keeping it a valid base64url char
	if s[0] == 'A' {
		return "B" + s[1:]
	}
	return "A" + s[1:]
}

func TestOpen_RejectsTampering(t *testing.T) {
	v, kr := loadVector(t)
	p := strings.Split(v.Envelope, ".")
	other, _ := NewTicket()
	cases := map[string]struct {
		ticket, env string
	}{
		"ciphertext flipped":     {v.Ticket, strings.Join([]string{p[0], p[1], p[2], flipB64(p[3])}, ".")},
		"nonce flipped":          {v.Ticket, strings.Join([]string{p[0], p[1], flipB64(p[2]), p[3]}, ".")},
		"tag truncated":          {v.Ticket, strings.Join([]string{p[0], p[1], p[2], p[3][:len(p[3])-4]}, ".")},
		"unknown key id":         {v.Ticket, strings.Join([]string{p[0], "zz", p[2], p[3]}, ".")},
		"wrong version tag":      {v.Ticket, strings.Join([]string{"v2", p[1], p[2], p[3]}, ".")},
		"wrong ticket (AAD)":     {other, v.Envelope},
		"three parts":            {v.Ticket, strings.Join(p[:3], ".")},
		"five parts":             {v.Ticket, v.Envelope + ".x"},
		"empty":                  {v.Ticket, ""},
		"oversize":               {v.Ticket, strings.Repeat("a", maxEnvelopeLen+1)},
		"padded base64 (strict)": {v.Ticket, strings.Join([]string{p[0], p[1], p[2] + "=", p[3]}, ".")},
	}
	for name, c := range cases {
		if _, err := kr.Open(c.ticket, c.env); err != ErrInvalid {
			t.Errorf("%s: err = %v, want ErrInvalid", name, err)
		}
	}
}

func TestOpen_RejectsWrongKeyMaterial(t *testing.T) {
	v, _ := loadVector(t)
	other := make([]byte, 32)
	kr2, _ := ParseKeys(v.Kid + ":" + base64.StdEncoding.EncodeToString(other)) // same kid, different key
	if _, err := kr2.Open(v.Ticket, v.Envelope); err != ErrInvalid {
		t.Fatalf("different key under the same kid must fail authentication, got %v", err)
	}
}

func TestRecordValidation(t *testing.T) {
	v, kr := loadVector(t)
	var base Record
	_ = json.Unmarshal([]byte(v.Plaintext), &base)
	mut := map[string]func(r *Record){
		"version":      func(r *Record) { r.V = 2 },
		"purpose":      func(r *Record) { r.Purpose = "api" },
		"empty jwt":    func(r *Record) { r.JWT = "" },
		"empty sub":    func(r *Record) { r.Sub = "" },
		"empty org":    func(r *Record) { r.Org = "" },
		"empty origin": func(r *Record) { r.Origin = "" },
		"huge jwt":     func(r *Record) { r.JWT = strings.Repeat("a", maxJWTLen+1) },
		"huge sub":     func(r *Record) { r.Sub = strings.Repeat("a", maxIdentLen+1) },
	}
	for name, f := range mut {
		r := base
		f(&r)
		if _, err := kr.Seal(v.Ticket, r); err == nil {
			t.Errorf("%s: Seal accepted an invalid record", name)
		}
	}
	r := base
	r.SID = "" // sid may be empty (token minted before the claim existed)
	if _, err := kr.Seal(v.Ticket, r); err != nil {
		t.Errorf("empty sid must be allowed: %v", err)
	}
}

func TestParseKeys(t *testing.T) {
	k32 := base64.StdEncoding.EncodeToString(make([]byte, 32))
	k16 := base64.StdEncoding.EncodeToString(make([]byte, 16))
	if kr, err := ParseKeys(""); kr != nil || err != nil {
		t.Fatalf("empty = disabled, got %v %v", kr, err)
	}
	if kr, err := ParseKeys("  "); kr != nil || err != nil {
		t.Fatalf("blank = disabled, got %v %v", kr, err)
	}
	kr, err := ParseKeys("new:" + k32 + ",old:" + k32)
	if err != nil || kr.ActiveKID() != "new" {
		t.Fatalf("first entry must be active: %v %v", kr, err)
	}
	for name, in := range map[string]string{
		"no colon":      "k1" + k32,
		"bad kid chars": "k.1:" + k32,
		"long kid":      strings.Repeat("a", 17) + ":" + k32,
		"empty kid":     ":" + k32,
		"dup kid":       "a:" + k32 + ",a:" + k32,
		"short key":     "a:" + k16,
		"bad base64":    "a:!!!!",
		"empty entry":   "a:" + k32 + ",",
	} {
		if _, err := ParseKeys(in); err == nil {
			t.Errorf("%s: want error", name)
		} else if strings.Contains(err.Error(), k32) {
			t.Errorf("%s: error leaks key material", name)
		}
	}
}

// Rotation: a ticket sealed under the old key still opens after the new key is
// promoted to first, as long as the old key remains in the list.
func TestRotation_OldKeyStillDecrypts(t *testing.T) {
	v, krOld := loadVector(t)
	var rec Record
	_ = json.Unmarshal([]byte(v.Plaintext), &rec)
	env, _ := krOld.Seal(v.Ticket, rec)

	newKey := base64.StdEncoding.EncodeToString([]byte(strings.Repeat("N", 32)))
	oldKey := base64.StdEncoding.EncodeToString(mustHex(t, v.KeyHex))
	krRotated, err := ParseKeys("k2:" + newKey + "," + v.Kid + ":" + oldKey)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := krRotated.Open(v.Ticket, env); err != nil {
		t.Fatalf("old-key ticket must still open during rotation: %v", err)
	}
	env2, _ := krRotated.Seal(v.Ticket, rec)
	if !strings.HasPrefix(env2, "v1.k2.") {
		t.Fatalf("new records must use the new active key, got %s", env2[:8])
	}
	krRetired, _ := ParseKeys("k2:" + newKey) // old key removed
	if _, err := krRetired.Open(v.Ticket, env); err != ErrInvalid {
		t.Fatalf("after retiring the old key its tickets must fail, got %v", err)
	}
}

func mustHex(t *testing.T, s string) []byte {
	t.Helper()
	b, err := hex.DecodeString(s)
	if err != nil {
		t.Fatal(err)
	}
	return b
}
