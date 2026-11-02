// Package crypto implements application-layer at-rest column encryption
// (server-readable, transparent) for messaging-svc.
//
// The service holds the keys and decrypts in-process, so search / previews /
// notifications / offline-email all keep working — this is NOT client-side E2E.
// It is a faithful Go port of services/auth-svc/app/crypto.py so a row written
// by either service uses an interchangeable ciphertext format.
//
// Design (see the security plan):
//   - AES-256-GCM with a random 96-bit nonce per encryption; AAD = org_id (a row
//     copied into another org won't decrypt).
//   - Envelope encryption: a per-ORG 32-byte Data Encryption Key (DEK), wrapped by
//     a Key Encryption Key (KEK) and stored (wrapped) in the per-service org_keys
//     table. Per-org DEKs enable crypto-shredding (delete the row -> unreadable).
//   - Self-describing ciphertext: 0x01 || key_version(uint16 BE) || nonce(12) ||
//     AES-GCM(ct||tag). Embedding key_version makes DEK rotation lazy.
//   - KEK provider is pluggable: DEV derives the KEK from a passphrase via Argon2id
//     (honoring "use Argon2" as the KDF); PROD wraps DEKs through a KMS. The
//     vault-transit backend is IMPLEMENTED — the master key never leaves Vault —
//     while aws-kms and gcp-kms fail closed at construction. This said "(stub)"
//     long after Vault was wired, which reads as "at-rest key wrapping is fake in
//     production" to anyone auditing it.
package crypto

import (
	"bytes"
	"context"
	"crypto/aes"
	"crypto/cipher"
	"crypto/rand"
	"encoding/base64"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"net/http"
	"strings"
	"sync"
	"time"

	"golang.org/x/crypto/argon2"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"
)

const (
	fmtV1     = 0x01
	nonceLen  = 12
	headerLen = 3 // format byte (1) + key_version uint16 BE (2)
)

// Argon2id KDF parameters for the DEV master KEK. Pinned (and mirrored in the
// Python services) so a passphrase deterministically yields the same KEK across
// restarts and languages. DEV/TEST only — prod wraps DEKs via KMS/Vault.
const (
	kdfTimeCost  = 3
	kdfMemoryKiB = 64 * 1024 // 64 MiB
	kdfParallel  = 4
	kdfKeyLen    = 32
	dekLen       = 32
	firstVersion = 1
)

// ErrCrypto is returned on any decrypt/unwrap failure. We fail closed: never
// return plaintext when the integrity/authenticity check fails.
var ErrCrypto = errors.New("crypto error")

func cryptoErrf(format string, a ...any) error {
	return fmt.Errorf("%w: "+format, append([]any{ErrCrypto}, a...)...)
}

// ErrUnavailable marks a crypto failure that is about reaching the key service
// (Vault Transit unreachable, timing out, sealed, rejecting our credentials), not
// about the data being decrypted. It also satisfies ErrCrypto. Callers that must
// tell "retry when the service is back" from "this ciphertext/key can never be
// used" — a consumer deciding whether to park an event — test for this with
// errors.Is. Bad ciphertext, a missing org key and similar stay plain ErrCrypto.
var ErrUnavailable = errors.New("key service unavailable")

// unavailableError keeps the transport error in the chain (so errors.Is/As see a
// net.Error or context.DeadlineExceeded) while its TEXT stays the fixed, secret-
// and address-free message cryptoErrf always produced: the cause's own text
// carries the Vault URL.
type unavailableError struct {
	msg   string
	cause error
}

func (e *unavailableError) Error() string { return e.msg }
func (e *unavailableError) Unwrap() []error {
	if e.cause == nil {
		return []error{ErrCrypto, ErrUnavailable}
	}
	return []error{ErrCrypto, ErrUnavailable, e.cause}
}

func unavailablef(cause error, format string, a ...any) error {
	return &unavailableError{msg: ErrCrypto.Error() + ": " + fmt.Sprintf(format, a...), cause: cause}
}

// vaultStatusUnavailable reports an HTTP status that is the service (or our
// access to it) being wrong rather than this one ciphertext: server errors and
// 429 (overloaded, sealed, standby), and 401/403/404 (token, policy or key-path
// misconfiguration, which affects every request and is fixed by an operator). A
// 400 is Vault rejecting the ciphertext itself and stays permanent.
func vaultStatusUnavailable(code int) bool {
	return code >= 500 || code == http.StatusTooManyRequests ||
		code == http.StatusUnauthorized || code == http.StatusForbidden || code == http.StatusNotFound
}

// Querier is the subset of pgx used by the Cryptor. Both *pgxpool.Pool and
// pgx.Tx satisfy it, so a read can pass the pool while a write passes its tx —
// letting the org_keys row be created atomically inside the insert's tx.
type Querier interface {
	Exec(ctx context.Context, sql string, args ...any) (pgconn.CommandTag, error)
	QueryRow(ctx context.Context, sql string, args ...any) pgx.Row
}

// ── KEK providers ────────────────────────────────────────────────────────────

// KEKProvider wraps/unwraps a per-org DEK. version lets the KEK itself rotate.
type KEKProvider interface {
	Wrap(orgID string, dek []byte) (wrapped []byte, version int, err error)
	Unwrap(orgID string, wrapped []byte, version int) ([]byte, error)
}

// DevKEKProvider is the local/dev KEK: a single master key derived from a
// passphrase via Argon2id. The wrapped DEK is nonce(12) || AES-256-GCM(dek)
// under the master KEK, with AAD = org_id. NOT for production.
type DevKEKProvider struct {
	kek     []byte
	version int
}

// NewDevKEKProvider derives the master KEK from the passphrase + salt.
func NewDevKEKProvider(passphrase string, salt []byte, version int) (*DevKEKProvider, error) {
	if passphrase == "" || len(salt) < 16 {
		return nil, cryptoErrf("DATA_MASTER_PASSPHRASE/SALT not configured")
	}
	if version <= 0 {
		version = firstVersion
	}
	kek := argon2.IDKey([]byte(passphrase), salt, kdfTimeCost, kdfMemoryKiB, kdfParallel, kdfKeyLen)
	return &DevKEKProvider{kek: kek, version: version}, nil
}

// Wrap encrypts dek under the master KEK (AAD = org_id).
func (p *DevKEKProvider) Wrap(orgID string, dek []byte) ([]byte, int, error) {
	gcm, err := newGCM(p.kek)
	if err != nil {
		return nil, 0, err
	}
	nonce := make([]byte, nonceLen)
	if _, err := rand.Read(nonce); err != nil {
		return nil, 0, err
	}
	ct := gcm.Seal(nil, nonce, dek, []byte(orgID))
	return append(nonce, ct...), p.version, nil
}

// Unwrap decrypts a wrapped DEK. Fails closed on any tampering/key mismatch.
func (p *DevKEKProvider) Unwrap(orgID string, wrapped []byte, version int) ([]byte, error) {
	if len(wrapped) < nonceLen {
		return nil, cryptoErrf("wrapped DEK too short")
	}
	gcm, err := newGCM(p.kek)
	if err != nil {
		return nil, err
	}
	nonce, ct := wrapped[:nonceLen], wrapped[nonceLen:]
	dek, err := gcm.Open(nil, nonce, ct, []byte(orgID))
	if err != nil {
		return nil, cryptoErrf("DEK unwrap failed")
	}
	return dek, nil
}

// KMSKEKProvider wraps DEKs via an external KMS. backend "vault-transit" is
// WIRED (HashiCorp Vault Transit — the master key never leaves Vault); aws-kms /
// gcp-kms fail closed until implemented. The wrapped DEK we store is Vault's
// self-describing "vault:vN:..." ciphertext, so a Vault-side KEK rotation is
// transparent on decrypt. The HTTP call is blocking, but the per-org DEK cache
// means it runs only on a cache miss / rotation, not per query.
type KMSKEKProvider struct {
	backend string
	keyID   string
	addr    string
	token   string
	version int
	client  *http.Client
}

// NewKMSKEKProvider validates config and wires the Vault Transit backend.
func NewKMSKEKProvider(backend, keyID, vaultAddr, vaultToken string, version int) (*KMSKEKProvider, error) {
	if keyID == "" {
		return nil, cryptoErrf("DATA_KMS_KEY_ID must be set when DATA_KEK_PROVIDER=kms")
	}
	if backend != "vault-transit" {
		return nil, cryptoErrf("KMS backend %q not wired — use vault-transit (or implement aws-kms/gcp-kms)", backend)
	}
	if vaultAddr == "" || vaultToken == "" {
		return nil, cryptoErrf("VAULT_ADDR and VAULT_TOKEN are required for vault-transit")
	}
	if version <= 0 {
		version = firstVersion
	}
	return &KMSKEKProvider{
		backend: backend,
		keyID:   keyID,
		addr:    strings.TrimRight(vaultAddr, "/"),
		token:   vaultToken,
		version: version,
		client:  &http.Client{Timeout: 5 * time.Second},
	}, nil
}

func (p *KMSKEKProvider) transit(op string, payload map[string]string) (map[string]any, error) {
	body, _ := json.Marshal(payload)
	// The KEKProvider interface carries no context, so the cancellation bound
	// is p.client's 5s timeout. Saying that explicitly beats http.NewRequest,
	// which leaves a reader unsure whether the omission was deliberate.
	req, err := http.NewRequestWithContext(
		context.Background(), http.MethodPost, p.addr+"/v1/transit/"+op+"/"+p.keyID, bytes.NewReader(body),
	)
	if err != nil {
		return nil, cryptoErrf("vault request build failed")
	}
	req.Header.Set("X-Vault-Token", p.token)
	req.Header.Set("Content-Type", "application/json")
	resp, err := p.client.Do(req)
	if err != nil {
		return nil, unavailablef(err, "vault transit/%s failed", op)
	}
	defer resp.Body.Close()
	if resp.StatusCode/100 != 2 {
		if vaultStatusUnavailable(resp.StatusCode) {
			return nil, unavailablef(nil, "vault transit/%s status %d", op, resp.StatusCode)
		}
		return nil, cryptoErrf("vault transit/%s status %d", op, resp.StatusCode)
	}
	var out struct {
		Data map[string]any `json:"data"`
	}
	if err := json.NewDecoder(resp.Body).Decode(&out); err != nil {
		// A 2xx whose body cannot be read is a connection cut mid-response.
		return nil, unavailablef(err, "vault transit/%s decode failed", op)
	}
	return out.Data, nil
}

// Wrap encrypts the DEK via Vault Transit; returns Vault's ciphertext string bytes.
func (p *KMSKEKProvider) Wrap(orgID string, dek []byte) ([]byte, int, error) {
	data, err := p.transit("encrypt", map[string]string{"plaintext": base64.StdEncoding.EncodeToString(dek)})
	if err != nil {
		return nil, 0, err
	}
	ct, _ := data["ciphertext"].(string)
	if ct == "" {
		return nil, 0, cryptoErrf("vault encrypt: no ciphertext")
	}
	return []byte(ct), p.version, nil
}

// Unwrap decrypts a Vault Transit ciphertext back to the DEK. Fails closed.
func (p *KMSKEKProvider) Unwrap(orgID string, wrapped []byte, version int) ([]byte, error) {
	data, err := p.transit("decrypt", map[string]string{"ciphertext": string(wrapped)})
	if err != nil {
		return nil, err
	}
	b64, _ := data["plaintext"].(string)
	dek, err := base64.StdEncoding.DecodeString(b64)
	if err != nil {
		return nil, cryptoErrf("vault decrypt: bad plaintext")
	}
	return dek, nil
}

// ── Cryptor ──────────────────────────────────────────────────────────────────

type dekEntry struct {
	dek     []byte
	expires time.Time
}

type currentEntry struct {
	dek     []byte
	version int
	expires time.Time
}

// Cryptor is a transparent column encryptor. Its methods take the active DB
// Querier (pool for reads, tx for writes) so the per-org DEK can be
// loaded/created from org_keys (cached after first use).
type Cryptor struct {
	kek KEKProvider
	ttl time.Duration

	mu      sync.RWMutex
	current map[string]currentEntry // org -> current (newest) DEK
	byVer   map[dekKey]dekEntry     // (org, version) -> DEK
	locks   map[string]*sync.Mutex  // per-org single-flight lock
	locksMu sync.Mutex

	// commitKey creates an org's first DEK durably; see KeyCommitter.
	commitKey KeyCommitter
}

// KeyCommitter runs fn in a transaction of its own, scoped to orgID, and commits
// it before returning. It must NOT share the caller's transaction or connection:
// the first DEK is cached process-wide the moment it exists, so it has to be
// committed by then. A key created inside a write that later rolls back would
// leave the cache holding a key no database has, and everything encrypted under
// it in the meantime becomes unreadable once the cache expires.
type KeyCommitter func(ctx context.Context, orgID string, fn func(Querier) error) error

// SetKeyCommitter installs the committer used to create an org's first DEK. Call
// it once, before the Cryptor is shared between goroutines. Without one the
// Cryptor can still decrypt and encrypt for orgs that already have a key, but
// creating a first key fails rather than falling back to an unsafe path.
func (c *Cryptor) SetKeyCommitter(k KeyCommitter) { c.commitKey = k }

type dekKey struct {
	org     string
	version int
}

// New constructs a Cryptor with the given KEK provider and DEK cache TTL.
func New(kek KEKProvider, cacheTTL time.Duration) *Cryptor {
	if cacheTTL <= 0 {
		cacheTTL = 300 * time.Second
	}
	return &Cryptor{
		kek:     kek,
		ttl:     cacheTTL,
		current: make(map[string]currentEntry),
		byVer:   make(map[dekKey]dekEntry),
		locks:   make(map[string]*sync.Mutex),
	}
}

// Encrypt returns the self-describing ciphertext for plaintext under the org's
// current DEK. q must be the same tx as the surrounding write and carry the
// org's RLS context, so the org_keys lookup is authorised. The org's first key is
// the exception to sharing that tx: it is committed separately (see KeyCommitter).
func (c *Cryptor) Encrypt(ctx context.Context, q Querier, orgID, plaintext string) ([]byte, error) {
	dek, version, err := c.currentDEK(ctx, q, orgID)
	if err != nil {
		return nil, err
	}
	gcm, err := newGCM(dek)
	if err != nil {
		return nil, err
	}
	nonce := make([]byte, nonceLen)
	if _, err := rand.Read(nonce); err != nil {
		return nil, err
	}
	ct := gcm.Seal(nil, nonce, []byte(plaintext), []byte(orgID))

	// The header stores the key version in two bytes. A larger version would
	// wrap silently and stamp the WRONG version into the ciphertext, so every
	// later decrypt would reach for a key that never encrypted it. Refuse
	// instead — this is unreachable today (versions are small integers from
	// config) and cheap to keep unreachable.
	if version < 0 || version > math.MaxUint16 {
		return nil, cryptoErrf("key version %d does not fit the ciphertext header", version)
	}
	out := make([]byte, 0, headerLen+nonceLen+len(ct))
	out = append(out, fmtV1)
	out = binary.BigEndian.AppendUint16(out, uint16(version))
	out = append(out, nonce...)
	out = append(out, ct...)
	return out, nil
}

// Decrypt reverses Encrypt. The key_version is read from the blob header so a
// row written under an older (rotated) DEK still decrypts. Fails closed.
func (c *Cryptor) Decrypt(ctx context.Context, q Querier, orgID string, blob []byte) (string, error) {
	if len(blob) < headerLen+nonceLen {
		return "", cryptoErrf("ciphertext too short")
	}
	if blob[0] != fmtV1 {
		return "", cryptoErrf("unknown ciphertext format %d", blob[0])
	}
	version := int(binary.BigEndian.Uint16(blob[1:headerLen]))
	nonce := blob[headerLen : headerLen+nonceLen]
	ct := blob[headerLen+nonceLen:]

	dek, err := c.dekForVersion(ctx, q, orgID, version)
	if err != nil {
		return "", err
	}
	gcm, err := newGCM(dek)
	if err != nil {
		return "", err
	}
	pt, err := gcm.Open(nil, nonce, ct, []byte(orgID))
	if err != nil {
		return "", cryptoErrf("decrypt failed")
	}
	return string(pt), nil
}

// ── Batch decrypt (no connection held across the CPU-bound part) ────────────
//
// Decrypt takes a Querier because dekForVersion needs one on a cache miss —
// which is fine for a single call, but ListChannels/ListConversations decrypt
// several ciphertexts per row across a full result set, and doing that inside
// the same tx/connection that ran the SELECT holds a pooled connection for the
// AES-GCM work too, not just the query. Under load that starves the pool
// (MaxConns is deliberately capped — see store.go's own comment on the
// platform-wide connection budget) well before Go's own CPU is the limit.
//
// The fix mirrors services/task-svc/app/... 's peek_version/warm_dek_versions/
// decrypt_batch_cached split (Phase 5 of that service): read each blob's
// key_version without decrypting, warm every version's DEK while the
// connection is still open, then decrypt the whole batch with no connection
// at all. Go has no event-loop-blocking concern Python has (each request
// already runs on its own goroutine, scheduled across every core), so unlike
// that Python fix this needs no extra thread-pool hop — just running the
// decrypt loop after the tx commits is enough to stop it holding a connection.

// PeekVersion reads the key_version embedded in a ciphertext's header without
// decrypting it. ok is false for a nil/empty blob (nothing to warm for it).
func (c *Cryptor) PeekVersion(blob []byte) (version int, ok bool) {
	if len(blob) < headerLen+nonceLen {
		return 0, false
	}
	return int(binary.BigEndian.Uint16(blob[1:headerLen])), true
}

// WarmVersions ensures every version in `versions` is in the in-process DEK
// cache, fetching+unwrapping whichever aren't. Call this BEFORE releasing q —
// DecryptCached never touches the database and requires every version it
// sees to already be warm.
func (c *Cryptor) WarmVersions(ctx context.Context, q Querier, orgID string, versions map[int]struct{}) error {
	for v := range versions {
		if _, err := c.dekForVersion(ctx, q, orgID, v); err != nil {
			return err
		}
	}
	return nil
}

// DecryptCached is Decrypt without a Querier: every DEK version `blob`
// references must already be warm (see WarmVersions), or this fails closed
// with ErrCrypto rather than reaching for the database — the entire point of
// splitting it out from Decrypt is to run with no open connection at all.
// Same format, key selection, AAD and error behaviour as Decrypt.
func (c *Cryptor) DecryptCached(orgID string, blob []byte) (string, error) {
	if len(blob) < headerLen+nonceLen {
		return "", cryptoErrf("ciphertext too short")
	}
	if blob[0] != fmtV1 {
		return "", cryptoErrf("unknown ciphertext format %d", blob[0])
	}
	version := int(binary.BigEndian.Uint16(blob[1:headerLen]))
	nonce := blob[headerLen : headerLen+nonceLen]
	ct := blob[headerLen+nonceLen:]

	now := time.Now()
	c.mu.RLock()
	hit, ok := c.byVer[dekKey{orgID, version}]
	c.mu.RUnlock()
	if !ok || !hit.expires.After(now) {
		return "", cryptoErrf(
			"DecryptCached: DEK for org %s version %d is not warm — call WarmVersions first while a connection is still open",
			orgID, version)
	}

	gcm, err := newGCM(hit.dek)
	if err != nil {
		return "", err
	}
	pt, err := gcm.Open(nil, nonce, ct, []byte(orgID))
	if err != nil {
		return "", cryptoErrf("decrypt failed")
	}
	return string(pt), nil
}

// ── DEK management (org_keys) ────────────────────────────────────────────────

func (c *Cryptor) orgLock(orgID string) *sync.Mutex {
	c.locksMu.Lock()
	defer c.locksMu.Unlock()
	lk := c.locks[orgID]
	if lk == nil {
		lk = &sync.Mutex{}
		c.locks[orgID] = lk
	}
	return lk
}

// orgDEKLockKey is the pg_advisory_xact_lock key shared by generateDEK and
// RotateDEK — see RotateDEK's doc comment for why both need it.
func orgDEKLockKey(orgID string) string { return "org_dek_rotate:" + orgID }

// currentDEK returns the org's newest (non-retired) DEK, generating one on
// first use. Single-flight per org so a cold cache can't stampede org_keys.
func (c *Cryptor) currentDEK(ctx context.Context, q Querier, orgID string) ([]byte, int, error) {
	lookupStart := time.Now()
	now := lookupStart
	c.mu.RLock()
	cur, ok := c.current[orgID]
	c.mu.RUnlock()
	if ok && cur.expires.After(now) {
		recordCacheLookup(true, lookupStart)
		return cur.dek, cur.version, nil
	}

	lk := c.orgLock(orgID)
	lk.Lock()
	defer lk.Unlock()

	// Re-check under the per-org lock (another goroutine may have filled it).
	// Still a "hit" for this metric: no org_keys read or Unwrap happens here.
	c.mu.RLock()
	cur, ok = c.current[orgID]
	c.mu.RUnlock()
	if ok && cur.expires.After(time.Now()) {
		recordCacheLookup(true, lookupStart)
		return cur.dek, cur.version, nil
	}
	// From here on this is a genuine miss: deferred so the duration covers
	// the org_keys read + Unwrap regardless of which return below fires.
	defer recordCacheLookup(false, lookupStart)

	var (
		version int
		wrapped []byte
		dek     []byte
		err     error
	)
	row := q.QueryRow(ctx,
		`SELECT key_version, wrapped_dek FROM org_keys
		 WHERE org_id = $1 AND retired_at IS NULL
		 ORDER BY key_version DESC LIMIT 1`, orgID)
	if scanErr := row.Scan(&version, &wrapped); scanErr != nil {
		if errors.Is(scanErr, pgx.ErrNoRows) {
			dek, version, err = c.createFirstDEK(ctx, orgID)
			if err != nil {
				return nil, 0, err
			}
		} else {
			return nil, 0, scanErr
		}
	} else {
		dek, err = c.kek.Unwrap(orgID, wrapped, version)
		if err != nil {
			return nil, 0, err
		}
	}

	c.store(orgID, version, dek)
	return dek, version, nil
}

// dekForVersion fetches a specific (org, version) DEK, used on decrypt so a
// rotated-away version still resolves while its row remains in org_keys.
func (c *Cryptor) dekForVersion(ctx context.Context, q Querier, orgID string, version int) ([]byte, error) {
	lookupStart := time.Now()
	c.mu.RLock()
	hit, ok := c.byVer[dekKey{orgID, version}]
	c.mu.RUnlock()
	if ok && hit.expires.After(lookupStart) {
		recordCacheLookup(true, lookupStart)
		return hit.dek, nil
	}
	// Genuine miss from here: deferred so the duration covers the org_keys
	// read + Unwrap regardless of which return below fires.
	defer recordCacheLookup(false, lookupStart)

	var wrapped []byte
	row := q.QueryRow(ctx,
		`SELECT wrapped_dek FROM org_keys WHERE org_id = $1 AND key_version = $2`,
		orgID, version)
	if err := row.Scan(&wrapped); err != nil {
		if errors.Is(err, pgx.ErrNoRows) {
			return nil, cryptoErrf("no DEK for org %s version %d (crypto-shredded?)", orgID, version)
		}
		return nil, err
	}
	dek, err := c.kek.Unwrap(orgID, wrapped, version)
	if err != nil {
		return nil, err
	}

	c.mu.Lock()
	c.byVer[dekKey{orgID, version}] = dekEntry{dek: dek, expires: time.Now().Add(c.ttl)}
	c.mu.Unlock()
	return dek, nil
}

// createFirstDEK creates the org's first DEK and commits it before returning, so
// the caller may cache it. See KeyCommitter for why it cannot ride the caller's
// transaction.
func (c *Cryptor) createFirstDEK(ctx context.Context, orgID string) ([]byte, int, error) {
	if c.commitKey == nil {
		return nil, 0, cryptoErrf("no key committer configured; cannot create the first DEK for org %s", orgID)
	}
	var (
		dek     []byte
		version int
	)
	err := c.commitKey(ctx, orgID, func(q Querier) (err error) {
		dek, version, err = c.generateDEK(ctx, q, orgID)
		return err
	})
	if err != nil {
		return nil, 0, err
	}
	return dek, version, nil
}

// generateDEK creates the org's first DEK lazily, wraps it, and inserts the
// org_keys row inside q's tx (ON CONFLICT DO NOTHING for races). It re-reads to
// win any concurrent insert; if our own INSERT is still in-flight in the same
// tx, the SELECT inside that tx sees it.
//
// Takes the SAME pg_advisory_xact_lock key RotateDEK uses (see that method's
// doc comment). Without it, this path (an org's first-ever key, reached from
// currentDEK) and RotateDEK's own bootstrap case (an explicit rotate of an
// org that has never had a key) can run on two different replicas at the same
// moment: both see "no key yet" and both try to write key_version=1. This
// path's ON CONFLICT DO NOTHING makes IT safe either way, but RotateDEK's
// INSERT is a plain INSERT (deliberately — a real rotation must error, not
// silently no-op, if its computed version already exists), so an unlocked
// race between the two would surface there as an unhandled unique-constraint
// violation. Taking the lock here serializes the two across replicas; within
// ONE replica they are already mutually exclusive because currentDEK and
// RotateDEK share this org's single sync.Mutex (see orgLock) before either
// reaches here.
func (c *Cryptor) generateDEK(ctx context.Context, q Querier, orgID string) ([]byte, int, error) {
	if _, err := q.Exec(ctx,
		`SELECT pg_advisory_xact_lock(hashtextextended($1, 0))`, orgDEKLockKey(orgID)); err != nil {
		return nil, 0, err
	}
	dek := make([]byte, dekLen)
	if _, err := rand.Read(dek); err != nil {
		return nil, 0, err
	}
	version := firstVersion
	wrapped, _, err := c.kek.Wrap(orgID, dek)
	if err != nil {
		return nil, 0, err
	}
	if _, err := q.Exec(ctx,
		`INSERT INTO org_keys (org_id, key_version, wrapped_dek)
		 VALUES ($1, $2, $3) ON CONFLICT (org_id, key_version) DO NOTHING`,
		orgID, version, wrapped); err != nil {
		return nil, 0, err
	}

	// Re-read to win any race: another tx may hold the canonical row.
	var canonical []byte
	row := q.QueryRow(ctx,
		`SELECT wrapped_dek FROM org_keys WHERE org_id = $1 AND key_version = $2`,
		orgID, version)
	if scanErr := row.Scan(&canonical); scanErr != nil {
		if errors.Is(scanErr, pgx.ErrNoRows) {
			return dek, version, nil // our INSERT is in-flight in this same tx
		}
		return nil, 0, scanErr
	}
	unwrapped, err := c.kek.Unwrap(orgID, canonical, version)
	if err != nil {
		return nil, 0, err
	}
	return unwrapped, version, nil
}

func (c *Cryptor) store(orgID string, version int, dek []byte) {
	exp := time.Now().Add(c.ttl)
	c.mu.Lock()
	c.current[orgID] = currentEntry{dek: dek, version: version, expires: exp}
	c.byVer[dekKey{orgID, version}] = dekEntry{dek: dek, expires: exp}
	c.mu.Unlock()
}

// RotateDEK rotates the org's DEK: creates a new generation and retires the
// current one. Rotation is LAZY — existing ciphertext keeps decrypting via its
// embedded key_version (old DEK rows are retained, just marked retired); only NEW
// writes use the new DEK. q must be a tx with app.org_id set (org_keys is RLS).
// Returns (oldVersion, newVersion).
//
// orgLock(orgID) is a per-process sync.Mutex. It avoids redundant work when two
// goroutines on the SAME pod race, but two replicas each hold their own
// instance of it, so it does nothing to stop pod A and pod B from both reading
// "current version 3" and both computing newVersion = 4, then colliding on
// org_keys' (org_id, key_version) primary key. The correctness boundary is
// pg_advisory_xact_lock: a transaction-scoped, Postgres-side lock keyed by
// org_id, the same idiom already used in internal/store (attachments.go's
// per-blob lock, store.go's migration lock). It is held for the lifetime of
// THIS transaction — released automatically on commit, rollback, or connection
// loss — and is cross-process/cross-replica because it lives in Postgres, not
// in either pod. Acquiring it BEFORE re-reading the current/max version closes
// the race: whichever transaction gets the lock first sees the true latest
// state, and the loser blocks until the winner's transaction has ended, then
// re-reads and proceeds from the winner's result rather than its own stale
// snapshot. generateDEK (an org's first-ever key) takes this same lock key —
// see its doc comment — so an explicit rotate of a brand-new, keyless org
// cannot race that path across replicas either.
//
// This method does NOT touch the in-process DEK cache — q's transaction is
// owned by the CALLER, who alone knows whether it actually commits. Caching
// the new generation here, before that commit, let a caller whose transaction
// later rolled back leave the cache pointing at a key_version that was never
// durably written (see InvalidateCurrentDEK). The caller must call
// InvalidateCurrentDEK(orgID) itself, and only after its transaction commits.
func (c *Cryptor) RotateDEK(ctx context.Context, q Querier, orgID string) (int, int, error) {
	lk := c.orgLock(orgID)
	lk.Lock()
	defer lk.Unlock()

	if _, err := q.Exec(ctx,
		`SELECT pg_advisory_xact_lock(hashtextextended($1, 0))`, orgDEKLockKey(orgID)); err != nil {
		return 0, 0, err
	}

	var oldVersion int
	if err := q.QueryRow(ctx,
		`SELECT key_version FROM org_keys WHERE org_id = $1 AND retired_at IS NULL
		 ORDER BY key_version DESC LIMIT 1`, orgID).Scan(&oldVersion); err != nil && !errors.Is(err, pgx.ErrNoRows) {
		return 0, 0, err
	}
	var maxV int
	if err := q.QueryRow(ctx,
		`SELECT COALESCE(MAX(key_version), 0) FROM org_keys WHERE org_id = $1`, orgID).Scan(&maxV); err != nil {
		return 0, 0, err
	}
	newVersion := maxV + 1
	newDEK := make([]byte, dekLen)
	if _, err := rand.Read(newDEK); err != nil {
		return 0, 0, err
	}
	wrapped, _, err := c.kek.Wrap(orgID, newDEK)
	if err != nil {
		return 0, 0, err
	}
	if _, err := q.Exec(ctx,
		`INSERT INTO org_keys (org_id, key_version, wrapped_dek) VALUES ($1, $2, $3)`,
		orgID, newVersion, wrapped); err != nil {
		return 0, 0, err
	}
	if oldVersion > 0 {
		if _, err := q.Exec(ctx,
			`UPDATE org_keys SET retired_at = now()
			 WHERE org_id = $1 AND key_version = $2 AND retired_at IS NULL`,
			orgID, oldVersion); err != nil {
			return 0, 0, err
		}
	}
	// Cache publication is deliberately NOT done here — see the doc comment
	// above. The caller invalidates via InvalidateCurrentDEK once q's
	// transaction has actually committed.
	return oldVersion, newVersion, nil
}

// InvalidateCurrentDEK drops the cached "current DEK" pointer for orgID, so
// the next Encrypt re-reads org_keys instead of using a pointer that predates
// a rotation. Call this ONLY after the transaction that performed the
// rotation (RotateDEK) has actually committed — see RotateDEK's doc comment.
// Does not need to warm byVer for the new version: dekForVersion falls back to
// the database on a cache miss exactly as it would here.
func (c *Cryptor) InvalidateCurrentDEK(orgID string) {
	c.mu.Lock()
	delete(c.current, orgID)
	c.mu.Unlock()
}

// PurgeOrgDEKs drops every cached plaintext DEK for orgID — the "current"
// pointer AND every per-version entry in byVer — so a crypto-shredded org's
// keys stop being usable from this process's memory immediately, rather than
// lingering for up to DEKCacheTTLSecond after org_keys has been deleted.
// Call this from the org-deletion consumer after org_keys rows are gone.
func (c *Cryptor) PurgeOrgDEKs(orgID string) {
	c.mu.Lock()
	delete(c.current, orgID)
	for k := range c.byVer {
		if k.org == orgID {
			delete(c.byVer, k)
		}
	}
	c.mu.Unlock()
}

// ── construction from config ─────────────────────────────────────────────────

// Settings is the minimal config the Cryptor needs, decoupled from the config
// package so crypto stays import-light. cmd/server adapts config.DataConfig.
type Settings struct {
	KEKProvider       string
	MasterPassphrase  string
	MasterSalt        string
	KEKVersion        int
	DEKCacheTTLSecond float64
	KMSBackend        string
	KMSKeyID          string
	VaultAddr         string
	VaultToken        string
}

// Build constructs the Cryptor from settings (called once at startup). It
// fails closed: a misconfigured KMS provider returns an error rather than
// silently falling back to the dev KEK.
func Build(s Settings) (*Cryptor, error) {
	var (
		kek KEKProvider
		err error
	)
	if s.KEKProvider == "kms" {
		kek, err = NewKMSKEKProvider(s.KMSBackend, s.KMSKeyID, s.VaultAddr, s.VaultToken, s.KEKVersion)
	} else {
		kek, err = NewDevKEKProvider(s.MasterPassphrase, []byte(s.MasterSalt), s.KEKVersion)
	}
	if err != nil {
		return nil, err
	}
	ttl := time.Duration(s.DEKCacheTTLSecond * float64(time.Second))
	return New(kek, ttl), nil
}

// ── low-level helpers ────────────────────────────────────────────────────────

func newGCM(key []byte) (cipher.AEAD, error) {
	block, err := aes.NewCipher(key)
	if err != nil {
		return nil, err
	}
	return cipher.NewGCM(block)
}
