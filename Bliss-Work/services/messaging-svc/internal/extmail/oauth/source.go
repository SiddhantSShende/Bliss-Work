package oauth

import (
	"context"
	"time"

	"github.com/task-board/messaging-svc/internal/store"
)

// Source implements syncer.TokenSource over the store: it serves the cached
// access token and refreshes (under the account's row lock) when it is stale.
type Source struct {
	Store  *store.Store
	Client *Client
}

// AccessToken returns a valid access token for an OAuth account. ErrGrantRevoked
// means the user must re-authorise.
func (s *Source) AccessToken(ctx context.Context, orgID, accountID string) (string, error) {
	var provider string
	acct, err := s.Store.ExtAccountProvider(ctx, orgID, accountID)
	if err != nil {
		return "", err
	}
	provider = acct
	return s.Store.ExtOAuthAccessToken(ctx, orgID, accountID,
		func(ctx context.Context, refresh string) (string, time.Time, string, error) {
			t, err := s.Client.Refresh(ctx, provider, refresh)
			if err != nil {
				return "", time.Time{}, "", err
			}
			return t.Access, t.Expires, t.Refresh, nil
		})
}
