// Folder-role detection follows Aerion internal/imap/client.go
// determineFolderType (Apache-2.0, see ../NOTICE.md). MODIFIED: name fallback is
// an exact match on a known list rather than a substring test — "contains
// 'sent'" classified "Consent Forms" as Sent and "contains 'bin'" classified
// "Robin" as Trash.

package imapc

import (
	"strings"

	"github.com/emersion/go-imap/v2"
)

// Role is a folder's meaning, independent of what the provider calls it.
type Role string

const (
	RoleInbox   Role = "inbox"
	RoleSent    Role = "sent"
	RoleDrafts  Role = "drafts"
	RoleArchive Role = "archive"
	RoleTrash   Role = "trash"
	RoleJunk    Role = "junk"
	// RoleAll is Gmail's "All Mail": a view of every message, which would make
	// each message appear once per label if mirrored alongside real folders.
	RoleAll   Role = "all"
	RoleOther Role = "other"
)

var nameRoles = map[string]Role{
	"inbox": RoleInbox,
	"sent":  RoleSent, "sent items": RoleSent, "sent mail": RoleSent, "sent messages": RoleSent,
	"drafts": RoleDrafts, "draft": RoleDrafts,
	"archive": RoleArchive, "archives": RoleArchive,
	"trash": RoleTrash, "deleted items": RoleTrash, "deleted messages": RoleTrash, "bin": RoleTrash,
	"junk": RoleJunk, "junk email": RoleJunk, "junk e-mail": RoleJunk, "spam": RoleJunk,
	"all mail": RoleAll,
}

// RoleOf classifies a mailbox from its RFC 6154 attributes, falling back to its
// leaf name.
func RoleOf(name string, delim rune, attrs []imap.MailboxAttr) Role {
	for _, a := range attrs {
		switch a {
		case imap.MailboxAttrAll:
			return RoleAll
		case imap.MailboxAttrArchive:
			return RoleArchive
		case imap.MailboxAttrDrafts:
			return RoleDrafts
		case imap.MailboxAttrJunk:
			return RoleJunk
		case imap.MailboxAttrSent:
			return RoleSent
		case imap.MailboxAttrTrash:
			return RoleTrash
		}
	}
	if strings.EqualFold(name, "INBOX") {
		return RoleInbox
	}
	leaf := name
	if delim != 0 {
		if i := strings.LastIndex(name, string(delim)); i >= 0 {
			leaf = name[i+1:]
		}
	}
	if r, ok := nameRoles[strings.ToLower(strings.TrimSpace(leaf))]; ok {
		return r
	}
	return RoleOther
}

func hasSpecialUse(attrs []imap.MailboxAttr) bool {
	for _, a := range attrs {
		switch a {
		case imap.MailboxAttrAll, imap.MailboxAttrArchive, imap.MailboxAttrDrafts,
			imap.MailboxAttrJunk, imap.MailboxAttrSent, imap.MailboxAttrTrash:
			return true
		}
	}
	return false
}
