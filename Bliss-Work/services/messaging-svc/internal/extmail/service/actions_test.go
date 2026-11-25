package service

import (
	"context"
	"errors"
	"testing"

	"github.com/task-board/messaging-svc/internal/extmail/imaptest"
	"github.com/task-board/messaging-svc/internal/extmail/smtptest"
	"github.com/task-board/messaging-svc/internal/store"
)

func TestReadStarArchiveTrashOnTheProvider(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	e.imap.Deliver(t, "INBOX", msg("1", "Read me", "a"))
	e.imap.Deliver(t, "INBOX", msg("2", "Archive me", "b"))
	e.imap.Deliver(t, "INBOX", msg("3", "Trash me", "c"))
	e.syncNow(t)
	ctx := context.Background()
	m1, m2, m3 := e.only(t, "Read me"), e.only(t, "Archive me"), e.only(t, "Trash me")

	// Read + star: provider first, then the mirror.
	if err := e.svc.SetRead(ctx, e.org, e.user, m1.ID, true); err != nil {
		t.Fatal(err)
	}
	if err := e.svc.SetStarred(ctx, e.org, e.user, m1.ID, true); err != nil {
		t.Fatal(err)
	}
	got := e.only(t, "Read me")
	if !got.IsRead || !got.IsStarred {
		t.Fatalf("mirror %+v", got)
	}
	c := imapOpen(t, e)
	_, _ = c.Select("INBOX", false)
	uids, _ := c.SearchUIDs(timeZero())
	fl, _ := c.FetchFlags(uids)
	seen, flagged := 0, 0
	for _, f := range fl {
		if f.Seen {
			seen++
		}
		if f.Flagged {
			flagged++
		}
	}
	if seen != 1 || flagged != 1 {
		t.Fatalf("provider flags: seen=%d flagged=%d", seen, flagged)
	}
	if err := e.svc.SetRead(ctx, e.org, e.user, m1.ID, false); err != nil || e.only(t, "Read me").IsRead {
		t.Fatalf("mark unread: %v", err)
	}

	// Archive and Trash move it on the server and drop the stale local row.
	if err := e.svc.Archive(ctx, e.org, e.user, m2.ID); err != nil {
		t.Fatal(err)
	}
	if err := e.svc.Trash(ctx, e.org, e.user, m3.ID); err != nil {
		t.Fatal(err)
	}
	if st, _ := c.Select("Archive", false); st.Exists != 1 {
		t.Fatalf("archive has %d", st.Exists)
	}
	if st, _ := c.Select("Trash", false); st.Exists != 1 {
		t.Fatalf("trash has %d", st.Exists)
	}
	if st, _ := c.Select("INBOX", false); st.Exists != 1 {
		t.Fatalf("inbox has %d", st.Exists)
	}
	// The next sync files them under their new folders.
	e.syncNow(t)
	if l := e.list(t, store.ExtListFilter{Folder: "archive"}); len(l) != 1 || l[0].Subject != "Archive me" {
		t.Fatalf("archive: %+v", l)
	}
	trash := e.list(t, store.ExtListFilter{Folder: "trash"})
	if len(trash) != 1 {
		t.Fatalf("trash: %+v", trash)
	}
	// Trash is never expunged by us: deleting from Trash is unsupported.
	if err := e.svc.Trash(ctx, e.org, e.user, trash[0].ID); !errors.Is(err, ErrUnsupported) {
		t.Fatalf("trash from trash: %v", err)
	}
	if st, _ := c.Select("Trash", false); st.Exists != 1 {
		t.Fatal("a message was permanently removed from the provider")
	}
}

func TestActionsAreOwnerScoped(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	e.imap.Deliver(t, "INBOX", msg("1", "Mine", "a"))
	e.syncNow(t)
	m := e.only(t, "Mine")
	ctx := context.Background()
	stranger, otherOrg := newID(), newID()
	for name, fn := range map[string]func() error{
		"read":    func() error { return e.svc.SetRead(ctx, e.org, stranger, m.ID, true) },
		"star":    func() error { return e.svc.SetStarred(ctx, e.org, stranger, m.ID, true) },
		"archive": func() error { return e.svc.Archive(ctx, e.org, stranger, m.ID) },
		"trash":   func() error { return e.svc.Trash(ctx, e.org, stranger, m.ID) },
		"x-org":   func() error { return e.svc.Trash(ctx, otherOrg, e.user, m.ID) },
		"attach": func() error {
			_, err := e.svc.DownloadAttachment(ctx, e.org, stranger, m.ID, newID(), false)
			return err
		},
	} {
		if err := fn(); !errors.Is(err, store.ErrNotFound) {
			t.Errorf("%s by a non-owner: want ErrNotFound, got %v", name, err)
		}
	}
	if st, _ := imapOpen(t, e).Select("INBOX", false); st.Exists != 1 {
		t.Fatal("a non-owner's action reached the provider")
	}
}

func TestStaleUIDValidityRefusesToActOnTheWrongMessage(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	e.imap.Deliver(t, "INBOX", msg("1", "Original", "a"))
	e.syncNow(t)
	m := e.only(t, "Original")
	// The mailbox is recreated behind our back: UID 1 is now a DIFFERENT message.
	_ = e.imap.Mem.Delete("INBOX")
	_ = e.imap.Mem.Create("INBOX", nil)
	e.imap.Deliver(t, "INBOX", msg("2", "Someone else's mail", "b"))
	if err := e.svc.Trash(context.Background(), e.org, e.user, m.ID); !errors.Is(err, ErrStale) {
		t.Fatalf("want ErrStale, got %v", err)
	}
	if st, _ := imapOpen(t, e).Select("INBOX", false); st.Exists != 1 {
		t.Fatal("the wrong message was moved")
	}
	if st, _ := imapOpen(t, e).Select("Trash", false); st.Exists != 0 {
		t.Fatal("the wrong message was trashed")
	}
}

func TestProviderFailureLeavesTheMirrorUntouched(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	e.imap.Deliver(t, "INBOX", msg("1", "Stays unread", "a"))
	e.syncNow(t)
	m := e.only(t, "Stays unread")
	// Server goes away (port closed): action must fail and the mirror must not claim success.
	bad := *e.svc
	bad.Policy.Ports = []int{1} // forbid the real port → connection refused by policy
	if err := bad.SetRead(context.Background(), e.org, e.user, m.ID, true); err == nil {
		t.Fatal("expected failure")
	}
	if e.only(t, "Stays unread").IsRead {
		t.Fatal("mirror changed although the provider call failed")
	}
}
