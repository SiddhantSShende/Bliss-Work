package wsticket

import (
	"bytes"
	"crypto/aes"
	"crypto/cipher"
	"crypto/rand"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"regexp"
	"strings"
)

// ErrInvalid is the ONLY error Open returns. Callers (and clients) never learn
// whether the envelope was malformed, tampered, under an unknown key, or for a
// different ticket: all are one generic failure.
var ErrInvalid = errors.New("invalid ticket record")

const (
	envelopeTag    = "v1"
	recordVersion  = 1
	recordPurpose  = "ws"
	maxEnvelopeLen = 16 * 1024
	nonceLen       = 12 // AES-GCM standard nonce
	gcmTagLen      = 16
	maxJWTLen      = 8192
	maxIdentLen    = 128
	maxOriginLen   = 256
	keyLen         = 32 // AES-256
)

var kidRe = regexp.MustCompile(`^[A-Za-z0-9_-]{1,16}$`)

// Record is the plaintext sealed into the Redis value. Field ORDER matters only
// for byte-exact encryption known-answer tests; decryption ignores it.
type Record struct {
	V       int    `json:"v"`
	Purpose string `json:"purpose"`
	JWT     string `json:"jwt"`
	Sub     string `json:"sub"`
	Org     string `json:"org"`
	SID     string `json:"sid"`
	Origin  string `json:"origin"`
	IAT     int64  `json:"iat"`
}

// Validate enforces the record invariants shared with the Rust gateway.
func (r *Record) Validate() error {
	switch {
	case r.V != recordVersion, r.Purpose != recordPurpose:
		return ErrInvalid
	case r.JWT == "" || len(r.JWT) > maxJWTLen:
		return ErrInvalid
	case r.Sub == "" || len(r.Sub) > maxIdentLen, r.Org == "" || len(r.Org) > maxIdentLen, len(r.SID) > maxIdentLen:
		return ErrInvalid
	case r.Origin == "" || len(r.Origin) > maxOriginLen:
		return ErrInvalid
	}
	return nil
}

// Keyring holds the AES-256 keys by key id. The first configured key encrypts;
// every key decrypts (rotation: add as second everywhere, promote to first,
// remove the old one after the tickets it sealed have expired).
type Keyring struct {
	active string
	keys   map[string][]byte
}

// ParseKeys parses WS_TICKET_KEYS: comma-separated `kid:base64(32 bytes)`,
// standard padded base64. Empty (after trimming) returns (nil, nil) = feature
// disabled. Any malformed entry is an error — never a silent disable. Errors
// name the entry position and the reason, never key bytes.
func ParseKeys(s string) (*Keyring, error) {
	s = strings.TrimSpace(s)
	if s == "" {
		return nil, nil
	}
	kr := &Keyring{keys: map[string][]byte{}}
	for i, entry := range strings.Split(s, ",") {
		entry = strings.TrimSpace(entry)
		kid, b64key, ok := strings.Cut(entry, ":")
		if !ok || !kidRe.MatchString(kid) {
			return nil, fmt.Errorf("entry %d: want kid:base64key with kid matching [A-Za-z0-9_-]{1,16}", i+1)
		}
		if _, dup := kr.keys[kid]; dup {
			return nil, fmt.Errorf("entry %d: duplicate key id", i+1)
		}
		raw, err := base64.StdEncoding.DecodeString(b64key)
		if err != nil {
			return nil, fmt.Errorf("entry %d: key is not valid standard base64", i+1)
		}
		if len(raw) != keyLen {
			return nil, fmt.Errorf("entry %d: key must decode to exactly %d bytes", i+1, keyLen)
		}
		kr.keys[kid] = raw
		if i == 0 {
			kr.active = kid
		}
	}
	return kr, nil
}

// ActiveKID is the key id new records are sealed under.
func (k *Keyring) ActiveKID() string { return k.active }

func aadFor(kid, ticketHash string) []byte {
	return []byte("wsticket|" + envelopeTag + "|" + kid + "|" + ticketHash)
}

func gcmFor(key []byte) (cipher.AEAD, error) {
	block, err := aes.NewCipher(key)
	if err != nil {
		return nil, err
	}
	return cipher.NewGCM(block) // 12-byte nonce, 16-byte tag
}

func marshalRecord(r Record) ([]byte, error) {
	var buf bytes.Buffer
	enc := json.NewEncoder(&buf)
	enc.SetEscapeHTML(false) // byte-compatible with Rust serde_json
	if err := enc.Encode(r); err != nil {
		return nil, err
	}
	return bytes.TrimRight(buf.Bytes(), "\n"), nil
}

// Seal encrypts rec for `ticket` under the active key with a fresh random nonce.
func (k *Keyring) Seal(ticket string, rec Record) (string, error) {
	nonce := make([]byte, nonceLen)
	if _, err := rand.Read(nonce); err != nil {
		return "", err
	}
	return k.sealWithNonce(ticket, rec, nonce)
}

// sealWithNonce is Seal with an explicit nonce. Unexported and used ONLY by the
// known-answer test: a nonce must never be chosen by callers in production.
func (k *Keyring) sealWithNonce(ticket string, rec Record, nonce []byte) (string, error) {
	if err := rec.Validate(); err != nil {
		return "", err
	}
	if len(nonce) != nonceLen {
		return "", errors.New("bad nonce length")
	}
	pt, err := marshalRecord(rec)
	if err != nil {
		return "", err
	}
	aead, err := gcmFor(k.keys[k.active])
	if err != nil {
		return "", err
	}
	ct := aead.Seal(nil, nonce, pt, aadFor(k.active, TicketHash(ticket)))
	return envelopeTag + "." + k.active + "." + b64.EncodeToString(nonce) + "." + b64.EncodeToString(ct), nil
}

// Open authenticates and decrypts an envelope for `ticket`. Every failure —
// shape, kid, base64, tag, AAD (wrong ticket/key id), JSON, validation — returns
// ErrInvalid and nothing else.
func (k *Keyring) Open(ticket, envelope string) (*Record, error) {
	if len(envelope) == 0 || len(envelope) > maxEnvelopeLen {
		return nil, ErrInvalid
	}
	parts := strings.Split(envelope, ".")
	if len(parts) != 4 || parts[0] != envelopeTag {
		return nil, ErrInvalid
	}
	key, ok := k.keys[parts[1]]
	if !ok {
		return nil, ErrInvalid
	}
	nonce, err := b64.Strict().DecodeString(parts[2])
	if err != nil || len(nonce) != nonceLen {
		return nil, ErrInvalid
	}
	ct, err := b64.Strict().DecodeString(parts[3])
	if err != nil || len(ct) < gcmTagLen+1 {
		return nil, ErrInvalid
	}
	aead, err := gcmFor(key)
	if err != nil {
		return nil, ErrInvalid
	}
	pt, err := aead.Open(nil, nonce, ct, aadFor(parts[1], TicketHash(ticket)))
	if err != nil {
		return nil, ErrInvalid
	}
	var rec Record
	if err := json.Unmarshal(pt, &rec); err != nil {
		return nil, ErrInvalid
	}
	if err := rec.Validate(); err != nil {
		return nil, ErrInvalid
	}
	return &rec, nil
}
