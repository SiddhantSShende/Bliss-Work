package service

import (
	"context"
	"errors"

	"github.com/emersion/go-imap/v2"

	"github.com/task-board/messaging-svc/internal/store"
)

// Provider-side message actions. Each one changes the PROVIDER first and the
// local mirror only after the provider accepted it, so the two can never drift
// into "BlissWork says read, Gmail says unread" — a failed provider call leaves
// both untouched.

// open connects and selects the message's folder for writing, verifying the
// folder's UIDVALIDITY still matches what we stored: if it changed, the UID we
// hold may now name a different message, and acting on it would mutate the wrong
// mail.
func (s *Service) open(ctx context.Context, orgID, userID, messageID string) (*store.ExtMessageRef, *connected, error) {
	ref, err := s.Store.GetExtMessageRef(ctx, orgID, userID, messageID)
	if err != nil {
		return nil, nil, err
	}
	c, w, err := s.connect(ctx, orgID, userID, ref.AccountID)
	if err != nil {
		return nil, nil, err
	}
	st, err := c.Select(ref.FolderName, true)
	if err != nil {
		_ = c.Close()
		return nil, nil, ErrUnreachable
	}
	if int64(st.UIDValidity) != ref.UIDValidity {
		_ = c.Close()
		return nil, nil, ErrStale
	}
	return ref, &connected{c: c, w: w}, nil
}

// SetRead marks a message read or unread at the provider, then locally.
func (s *Service) SetRead(ctx context.Context, orgID, userID, messageID string, read bool) error {
	ref, cn, err := s.open(ctx, orgID, userID, messageID)
	if err != nil {
		return err
	}
	defer cn.close()
	if err := cn.c.SetFlags([]uint32{ref.UID}, read, imap.FlagSeen); err != nil {
		return ErrUnreachable
	}
	return s.Store.SetExtLocalFlags(ctx, orgID, userID, messageID, &read, nil)
}

// SetStarred sets the provider's flag (Gmail's star, Outlook's flag).
func (s *Service) SetStarred(ctx context.Context, orgID, userID, messageID string, starred bool) error {
	ref, cn, err := s.open(ctx, orgID, userID, messageID)
	if err != nil {
		return err
	}
	defer cn.close()
	if err := cn.c.SetFlags([]uint32{ref.UID}, starred, imap.FlagFlagged); err != nil {
		return ErrUnreachable
	}
	return s.Store.SetExtLocalFlags(ctx, orgID, userID, messageID, nil, &starred)
}

// Archive moves a message to the provider's archive location. Where the provider
// has none (a generic server with no Archive folder) the action is unsupported
// and says so — it does not quietly do something else.
func (s *Service) Archive(ctx context.Context, orgID, userID, messageID string) error {
	ref, cn, err := s.open(ctx, orgID, userID, messageID)
	if err != nil {
		return err
	}
	defer cn.close()
	role := s.preset(cn.w.Provider).ArchiveRole
	if role == "" || ref.FolderRole == role {
		return ErrUnsupported
	}
	dest, err := s.Store.ExtFolderByRole(ctx, orgID, ref.AccountID, role)
	if errors.Is(err, store.ErrNotFound) {
		return ErrUnsupported
	}
	if err != nil {
		return err
	}
	return s.move(ctx, orgID, userID, ref, cn, dest)
}

// Trash moves a message to the provider's Trash. It never expunges: a message
// already in Trash is left for the provider's own retention to remove, so BlissWork
// cannot be the thing that permanently destroys someone's mail.
func (s *Service) Trash(ctx context.Context, orgID, userID, messageID string) error {
	ref, cn, err := s.open(ctx, orgID, userID, messageID)
	if err != nil {
		return err
	}
	defer cn.close()
	if ref.FolderRole == "trash" {
		return ErrUnsupported
	}
	dest, err := s.Store.ExtFolderByRole(ctx, orgID, ref.AccountID, "trash")
	if errors.Is(err, store.ErrNotFound) {
		return ErrUnsupported
	}
	if err != nil {
		return err
	}
	return s.move(ctx, orgID, userID, ref, cn, dest)
}

func (s *Service) move(ctx context.Context, orgID, userID string, ref *store.ExtMessageRef, cn *connected, dest string) error {
	if err := cn.c.MoveTo([]uint32{ref.UID}, dest); err != nil {
		return ErrUnreachable
	}
	// The next sync re-ingests it from its new folder under its new UID; dropping
	// the old row now keeps it from showing twice in the meantime.
	return s.Store.RemoveExtLocalMessage(ctx, orgID, userID, ref.ID)
}
