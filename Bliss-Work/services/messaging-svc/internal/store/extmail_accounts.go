// DEFERRED FEATURE — BLISSWORK EXTERNAL MAIL V2
//
// Intentionally retained for future Google/Microsoft SSO email integration.
// External Mail is temporarily disabled.
// DO NOT DELETE as dead code.
// DO NOT REMOVE associated services, interfaces, models, routes,
// migrations, or frontend components.
// Reactivation requires approved External Mail V2 implementation.
// See docs/architecture/DEFERRED_EXTERNAL_MAIL_V2.md.

package store

import (
	"context"
	"errors"
	"strings"
	"time"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
)

// External mailbox accounts (0046_ext_mail.sql).
//
// Authorisation model: RLS isolates ORGS; it cannot isolate two users of one
// org. Every function here that takes a userID therefore adds `owner_user_id =
// $n` to its WHERE clause, and answers ErrNotFound — not ErrForbidden — for a
// row that exists but belongs to a colleague, so the API does not confirm that
// someone else's account id is real.

// MaxExtAccountsPerUser bounds how many external mailboxes one member can connect.
const MaxExtAccountsPerUser = 10

// Errors specific to external accounts.
var (
	ErrExtAccountLimit  = errors.New("external mailbox limit reached")
	ErrExtAccountExists = errors.New("this mailbox is already connected")
)

// ExtAccount is an external mailbox as the API shows it. No credential of any
// kind is representable here.
type ExtAccount struct {
	ID                  string     `json:"id"`
	Provider            string     `json:"provider"` // gmail | microsoft | imap
	AuthKind            string     `json:"authKind"` // oauth | password
	Email               string     `json:"email"`
	DisplayName         string     `json:"displayName"`
	IMAPHost            string     `json:"imapHost"`
	IMAPPort            int        `json:"imapPort"`
	IMAPSecurity        string     `json:"imapSecurity"`
	SMTPHost            string     `json:"smtpHost"`
	SMTPPort            int        `json:"smtpPort"`
	SMTPSecurity        string     `json:"smtpSecurity"`
	Status              string     `json:"status"` // active | needs_reauth | error | disabled
	StatusDetail        string     `json:"statusDetail,omitempty"`
	RetentionDays       int        `json:"retentionDays"`
	SyncEnabled         bool       `json:"syncEnabled"`
	LastSyncAt          *time.Time `json:"lastSyncAt,omitempty"`
	LastSuccessAt       *time.Time `json:"lastSuccessAt,omitempty"`
	ConsecutiveFailures int        `json:"-"`
	// PausedReason says why an otherwise-active mailbox is not being served right now
	// (plan_required, org_suspended, owner_inactive, entitlement_unverified). It clears
	// itself on reinstatement; nothing is deleted while it is set.
	PausedReason string `json:"pausedReason,omitempty"`
	// StoredBytes is how much of the org's mirror quota this mailbox uses.
	StoredBytes int64     `json:"storedBytes"`
	CreatedAt   time.Time `json:"createdAt"`
}

// ExtAccountWork is an account plus what the sync worker needs to dial it.
// Never serialised.
type ExtAccountWork struct {
	ExtAccount
	OrgID       string
	OwnerUserID string
	Username    string
	// Secret is the password (password accounts) or the OAuth refresh token.
	Secret string
}

// CreateExtAccountInput is a validated connection request. The service layer has
// already tested the credentials against the real server.
type CreateExtAccountInput struct {
	OrgID, UserID string
	Provider      string
	AuthKind      string
	Email         string
	DisplayName   string
	Username      string
	// Secret is the password (auth_kind = password) or the OAuth refresh token
	// (auth_kind = oauth). Encrypted under the org DEK before it is written.
	Secret        string
	IMAPHost      string
	IMAPPort      int
	IMAPSecurity  string
	SMTPHost      string
	SMTPPort      int
	SMTPSecurity  string
	RetentionDays int
}

const extAccountCols = `id, provider, auth_kind, email_enc, display_name_enc,
	imap_host, imap_port, imap_security, smtp_host, smtp_port, smtp_security,
	status, status_detail, retention_days, sync_enabled, last_sync_at, last_success_at,
	consecutive_failures, coalesce(paused_reason,''), stored_bytes, created_at`

type extAccountRow struct {
	ExtAccount
	emailEnc, nameEnc []byte
	detail            *string
}

func scanExtAccount(row pgx.Row) (*extAccountRow, error) {
	r := &extAccountRow{}
	a := &r.ExtAccount
	if err := row.Scan(&a.ID, &a.Provider, &a.AuthKind, &r.emailEnc, &r.nameEnc,
		&a.IMAPHost, &a.IMAPPort, &a.IMAPSecurity, &a.SMTPHost, &a.SMTPPort, &a.SMTPSecurity,
		&a.Status, &r.detail, &a.RetentionDays, &a.SyncEnabled, &a.LastSyncAt, &a.LastSuccessAt,
		&a.ConsecutiveFailures, &a.PausedReason, &a.StoredBytes, &a.CreatedAt); err != nil {
		return nil, err
	}
	if r.detail != nil {
		a.StatusDetail = *r.detail
	}
	return r, nil
}

func (s *Store) finishExtAccount(orgID string, r *extAccountRow) (*ExtAccount, error) {
	var err error
	if r.Email, err = s.decOpt(orgID, r.emailEnc); err != nil {
		return nil, err
	}
	if r.DisplayName, err = s.decOpt(orgID, r.nameEnc); err != nil {
		return nil, err
	}
	out := r.ExtAccount
	return &out, nil
}

// decOpt decrypts a possibly-NULL column from the DEK cache (warm it first).
func (s *Store) decOpt(orgID string, blob []byte) (string, error) {
	if len(blob) == 0 {
		return "", nil
	}
	return s.crypto.DecryptCached(orgID, blob)
}

func (s *Store) warmBlobs(ctx context.Context, tx pgx.Tx, orgID string, blobs ...[]byte) error {
	versions := map[int]struct{}{}
	for _, b := range blobs {
		if v, ok := s.crypto.PeekVersion(b); ok {
			versions[v] = struct{}{}
		}
	}
	return s.crypto.WarmVersions(ctx, tx, orgID, versions)
}

// CreateExtAccount stores a connected mailbox. It refuses a second connection of
// the same address by the same member, and more than MaxExtAccountsPerUser.
func (s *Store) CreateExtAccount(ctx context.Context, in CreateExtAccountInput) (*ExtAccount, error) {
	id := uuid.Must(uuid.NewV7()).String()
	email := strings.ToLower(strings.TrimSpace(in.Email))
	var created *ExtAccount
	err := s.withOrg(ctx, in.OrgID, func(tx pgx.Tx) error {
		// Serialise a member's own connects so the cap and the duplicate check
		// cannot both pass in two concurrent requests.
		if _, err := tx.Exec(ctx, `SELECT pg_advisory_xact_lock(hashtext($1))`, "extmail:"+in.UserID); err != nil {
			return err
		}
		rows, err := tx.Query(ctx,
			`SELECT email_enc FROM ext_mail_accounts WHERE owner_user_id = $1`, in.UserID)
		if err != nil {
			return err
		}
		var existing [][]byte
		for rows.Next() {
			var b []byte
			if err := rows.Scan(&b); err != nil {
				rows.Close()
				return err
			}
			existing = append(existing, b)
		}
		rows.Close()
		if err := rows.Err(); err != nil {
			return err
		}
		if len(existing) >= MaxExtAccountsPerUser {
			return ErrExtAccountLimit
		}
		if err := s.warmBlobs(ctx, tx, in.OrgID, existing...); err != nil {
			return err
		}
		for _, b := range existing {
			if e, err := s.crypto.Decrypt(ctx, tx, in.OrgID, b); err == nil && strings.EqualFold(e, email) {
				return ErrExtAccountExists
			}
		}

		emailEnc, err := s.crypto.Encrypt(ctx, tx, in.OrgID, email)
		if err != nil {
			return err
		}
		var nameEnc []byte
		if in.DisplayName != "" {
			if nameEnc, err = s.crypto.Encrypt(ctx, tx, in.OrgID, in.DisplayName); err != nil {
				return err
			}
		}
		userEnc, err := s.crypto.Encrypt(ctx, tx, in.OrgID, in.Username)
		if err != nil {
			return err
		}
		secretEnc, err := s.crypto.Encrypt(ctx, tx, in.OrgID, in.Secret)
		if err != nil {
			return err
		}
		ret := in.RetentionDays
		if ret == 0 {
			ret = 90
		}
		_, err = tx.Exec(ctx, `
			INSERT INTO ext_mail_accounts (id, org_id, owner_user_id, provider, auth_kind,
				email_enc, display_name_enc, username_enc, secret_enc,
				imap_host, imap_port, imap_security, smtp_host, smtp_port, smtp_security, retention_days)
			VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16)`,
			id, in.OrgID, in.UserID, in.Provider, in.AuthKind,
			emailEnc, nameEnc, userEnc, secretEnc,
			in.IMAPHost, in.IMAPPort, in.IMAPSecurity, in.SMTPHost, in.SMTPPort, in.SMTPSecurity, ret)
		if err != nil {
			return err
		}
		created = &ExtAccount{
			ID: id, Provider: in.Provider, AuthKind: in.AuthKind, Email: email, DisplayName: in.DisplayName,
			IMAPHost: in.IMAPHost, IMAPPort: in.IMAPPort, IMAPSecurity: in.IMAPSecurity,
			SMTPHost: in.SMTPHost, SMTPPort: in.SMTPPort, SMTPSecurity: in.SMTPSecurity,
			Status: "active", RetentionDays: ret, SyncEnabled: true, CreatedAt: time.Now().UTC(),
		}
		return nil
	})
	if err != nil {
		return nil, err
	}
	return created, nil
}

// ListExtAccounts returns the caller's own connected mailboxes.
func (s *Store) ListExtAccounts(ctx context.Context, orgID, userID string) ([]ExtAccount, error) {
	var raw []*extAccountRow
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `SELECT `+extAccountCols+` FROM ext_mail_accounts
			WHERE owner_user_id = $1 ORDER BY created_at, id`, userID)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			r, err := scanExtAccount(rows)
			if err != nil {
				return err
			}
			raw = append(raw, r)
		}
		if err := rows.Err(); err != nil {
			return err
		}
		rows.Close()
		var blobs [][]byte
		for _, r := range raw {
			blobs = append(blobs, r.emailEnc, r.nameEnc)
		}
		return s.warmBlobs(ctx, tx, orgID, blobs...)
	})
	if err != nil {
		return nil, err
	}
	out := make([]ExtAccount, 0, len(raw))
	for _, r := range raw {
		a, err := s.finishExtAccount(orgID, r)
		if err != nil {
			return nil, err
		}
		out = append(out, *a)
	}
	return out, nil
}

// GetExtAccount returns one of the caller's mailboxes.
func (s *Store) GetExtAccount(ctx context.Context, orgID, userID, id string) (*ExtAccount, error) {
	var r *extAccountRow
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		var err error
		r, err = scanExtAccount(tx.QueryRow(ctx, `SELECT `+extAccountCols+` FROM ext_mail_accounts
			WHERE id = $1 AND owner_user_id = $2`, id, userID))
		if errors.Is(err, pgx.ErrNoRows) {
			return ErrNotFound
		}
		if err != nil {
			return err
		}
		return s.warmBlobs(ctx, tx, orgID, r.emailEnc, r.nameEnc)
	})
	if err != nil {
		return nil, err
	}
	return s.finishExtAccount(orgID, r)
}

// DeleteExtAccount disconnects a mailbox: the account row, its credentials and
// every locally mirrored message go. Nothing is sent to the provider — the
// member's mail on their own server is untouched.
func (s *Store) DeleteExtAccount(ctx context.Context, orgID, userID, id string) error {
	return s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		var one int
		if err := tx.QueryRow(ctx, `SELECT 1 FROM ext_mail_accounts WHERE id = $1 AND owner_user_id = $2 FOR UPDATE`,
			id, userID).Scan(&one); err != nil {
			if errors.Is(err, pgx.ErrNoRows) {
				return ErrNotFound
			}
			return err
		}
		// Explicit, children first — see org_purge.go for why a cascade alone is not relied on.
		for _, q := range []string{
			`DELETE FROM ext_mail_attachments WHERE message_id IN (SELECT id FROM ext_mail_messages WHERE account_id = $1)`,
			`DELETE FROM ext_mail_messages WHERE account_id = $1`,
			`DELETE FROM ext_mail_folders WHERE account_id = $1`,
			`DELETE FROM ext_mail_outgoing WHERE account_id = $1`,
			`DELETE FROM ext_mail_sync_runs WHERE account_id = $1`,
			`DELETE FROM ext_mail_accounts WHERE id = $1`,
		} {
			if _, err := tx.Exec(ctx, q, id); err != nil {
				return err
			}
		}
		return nil
	})
}

// UpdateExtAccountSettings changes what a member may tune on their own account.
func (s *Store) UpdateExtAccountSettings(ctx context.Context, orgID, userID, id string, retentionDays *int, syncEnabled *bool) error {
	if retentionDays != nil && (*retentionDays < 1 || *retentionDays > 3650) {
		return errors.New("retentionDays out of range")
	}
	return s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		tag, err := tx.Exec(ctx, `
			UPDATE ext_mail_accounts SET
				retention_days = COALESCE($3, retention_days),
				sync_enabled   = COALESCE($4, sync_enabled),
				updated_at     = now()
			WHERE id = $1 AND owner_user_id = $2`, id, userID, retentionDays, syncEnabled)
		if err != nil {
			return err
		}
		if tag.RowsAffected() == 0 {
			return ErrNotFound
		}
		return nil
	})
}

// ReplaceExtAccountSecret re-credentials an account (a new password, or the
// refresh token from a re-authorisation) and clears its needs_reauth state so the
// next sync runs promptly. Any cached access token is dropped with the old grant.
func (s *Store) ReplaceExtAccountSecret(ctx context.Context, orgID, userID, id, secret string) error {
	return s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		enc, err := s.crypto.Encrypt(ctx, tx, orgID, secret)
		if err != nil {
			return err
		}
		tag, err := tx.Exec(ctx, `UPDATE ext_mail_accounts SET secret_enc = $3, access_token_enc = NULL, access_expires_at = NULL,
			status = 'active', status_detail = NULL, consecutive_failures = 0, next_sync_at = now(), updated_at = now()
			WHERE id = $1 AND owner_user_id = $2`, id, userID, enc)
		if err != nil {
			return err
		}
		if tag.RowsAffected() == 0 {
			return ErrNotFound
		}
		return nil
	})
}

// RefreshFunc exchanges a refresh token for a new grant. It runs inside the
// account's row lock; it must not touch the store.
type RefreshFunc func(ctx context.Context, refreshToken string) (access string, expires time.Time, newRefresh string, err error)

// ExtOAuthAccessToken returns a usable access token for an OAuth account,
// refreshing through `refresh` when the cached one is missing or about to expire.
//
// Serialised per account by SELECT … FOR UPDATE: Microsoft ROTATES the refresh
// token on every use, so two concurrent refreshes would leave one of them holding
// a token the provider has already revoked — and a revoked refresh token means
// the user must re-authorise. Holding the row lock across the (bounded) HTTP call
// is the price of never producing that state.
func (s *Store) ExtOAuthAccessToken(ctx context.Context, orgID, accountID string, refresh RefreshFunc) (string, error) {
	var token string
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		var kind string
		var accEnc, secEnc []byte
		var exp *time.Time
		if err := tx.QueryRow(ctx, `SELECT auth_kind, access_token_enc, access_expires_at, secret_enc
			FROM ext_mail_accounts WHERE id = $1 FOR UPDATE`, accountID).Scan(&kind, &accEnc, &exp, &secEnc); err != nil {
			if errors.Is(err, pgx.ErrNoRows) {
				return ErrNotFound
			}
			return err
		}
		if kind != "oauth" {
			return errors.New("not an oauth account")
		}
		if len(accEnc) > 0 && exp != nil && time.Until(*exp) > 90*time.Second {
			t, err := s.crypto.Decrypt(ctx, tx, orgID, accEnc)
			if err != nil {
				return err
			}
			token = t
			return nil
		}
		rt, err := s.crypto.Decrypt(ctx, tx, orgID, secEnc)
		if err != nil {
			return err
		}
		access, expires, newRefresh, err := refresh(ctx, rt)
		if err != nil {
			return err
		}
		newAcc, err := s.crypto.Encrypt(ctx, tx, orgID, access)
		if err != nil {
			return err
		}
		if newRefresh != "" && newRefresh != rt {
			newSec, err := s.crypto.Encrypt(ctx, tx, orgID, newRefresh)
			if err != nil {
				return err
			}
			secEnc = newSec
		}
		if _, err := tx.Exec(ctx, `UPDATE ext_mail_accounts SET access_token_enc = $2, access_expires_at = $3, secret_enc = $4, updated_at = now()
			WHERE id = $1`, accountID, newAcc, expires, secEnc); err != nil {
			return err
		}
		token = access
		return nil
	})
	return token, err
}

// ── OAuth authorisation state ────────────────────────────────────────────────

// ExtOAuthState is an in-flight authorisation.
type ExtOAuthState struct {
	OrgID, UserID, Provider, AccountID, RedirectAfter string
	CodeVerifier                                      string
	BrowserSessionHash                                []byte
}

// CreateExtOAuthState records a flow that is about to start. stateHash is
// sha256(state): the state value itself exists only in the user's redirect.
func (s *Store) CreateExtOAuthState(ctx context.Context, st ExtOAuthState, stateHash []byte, ttl time.Duration) error {
	return s.withOrg(ctx, st.OrgID, func(tx pgx.Tx) error {
		ver, err := s.crypto.Encrypt(ctx, tx, st.OrgID, st.CodeVerifier)
		if err != nil {
			return err
		}
		var acct *string
		if st.AccountID != "" {
			acct = &st.AccountID
		}
		_, err = tx.Exec(ctx, `INSERT INTO ext_mail_oauth_states (state_hash, org_id, user_id, provider, account_id,
			code_verifier_enc, browser_session_hash, redirect_after, expires_at)
			VALUES ($1,$2,$3,$4,$5::uuid,$6,$7,$8, now() + $9::interval)`,
			stateHash, st.OrgID, st.UserID, st.Provider, acct, ver, st.BrowserSessionHash, nullIfEmpty(st.RedirectAfter), ttl.String())
		return err
	})
}

// ErrExtOAuthState means the state is unknown, expired or already used.
var ErrExtOAuthState = errors.New("invalid oauth state")

// ConsumeExtOAuthState atomically looks up AND deletes a state. Single use: a
// replayed callback finds nothing. Runs under bypass-RLS because the public
// callback has no org context until it has resolved the state; the org is read
// FROM the row and every subsequent write is org-scoped with it.
func (s *Store) ConsumeExtOAuthState(ctx context.Context, stateHash []byte) (*ExtOAuthState, error) {
	var st ExtOAuthState
	var verEnc []byte
	var acct, redir *string
	err := s.withBypass(ctx, func(tx pgx.Tx) error {
		err := tx.QueryRow(ctx, `DELETE FROM ext_mail_oauth_states WHERE state_hash = $1 AND expires_at > now()
			RETURNING org_id, user_id, provider, account_id, code_verifier_enc, browser_session_hash, redirect_after`, stateHash).
			Scan(&st.OrgID, &st.UserID, &st.Provider, &acct, &verEnc, &st.BrowserSessionHash, &redir)
		if errors.Is(err, pgx.ErrNoRows) {
			return ErrExtOAuthState
		}
		if err != nil {
			return err
		}
		st.CodeVerifier, err = s.crypto.Decrypt(ctx, tx, st.OrgID, verEnc)
		return err
	})
	if err != nil {
		return nil, err
	}
	if acct != nil {
		st.AccountID = *acct
	}
	if redir != nil {
		st.RedirectAfter = *redir
	}
	return &st, nil
}

// PruneExtOAuthStates drops expired authorisations (maintenance).
func (s *Store) PruneExtOAuthStates(ctx context.Context) (int64, error) {
	var n int64
	err := s.withBypass(ctx, func(tx pgx.Tx) error {
		tag, err := tx.Exec(ctx, `DELETE FROM ext_mail_oauth_states WHERE expires_at < now()`)
		n = tag.RowsAffected()
		return err
	})
	return n, err
}

// ExtAccountProvider returns an account's provider (gmail|microsoft|imap).
func (s *Store) ExtAccountProvider(ctx context.Context, orgID, accountID string) (string, error) {
	var p string
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		if err := tx.QueryRow(ctx, `SELECT provider FROM ext_mail_accounts WHERE id = $1`, accountID).Scan(&p); err != nil {
			if errors.Is(err, pgx.ErrNoRows) {
				return ErrNotFound
			}
			return err
		}
		return nil
	})
	return p, err
}
