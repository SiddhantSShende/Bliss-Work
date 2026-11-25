package imapc

import (
	"bytes"
	"fmt"
	"io"
	"time"

	"github.com/emersion/go-imap/v2"
	"github.com/emersion/go-imap/v2/imapclient"
)

// Meta is what the server says about a message before we decide to download it.
type Meta struct {
	UID          uint32
	Flags        Flags
	InternalDate time.Time
	Size         int64
}

// Flags are the system flags BlissWork mirrors. Keywords/labels are ignored.
type Flags struct{ Seen, Flagged, Answered, Draft, Deleted bool }

func flagsOf(fs []imap.Flag) Flags {
	var f Flags
	for _, x := range fs {
		switch x {
		case imap.FlagSeen:
			f.Seen = true
		case imap.FlagFlagged:
			f.Flagged = true
		case imap.FlagAnswered:
			f.Answered = true
		case imap.FlagDraft:
			f.Draft = true
		case imap.FlagDeleted:
			f.Deleted = true
		}
	}
	return f
}

func uidSet(uids []uint32) imap.UIDSet {
	var s imap.UIDSet
	for _, u := range uids {
		s.AddNum(imap.UID(u))
	}
	return s
}

// SearchUIDs returns the UIDs in the selected folder that are newer than since
// (zero → all), ascending. Used both to find new mail and — compared with what
// is stored — to detect messages expunged on the server.
func (c *Client) SearchUIDs(since time.Time) ([]uint32, error) {
	c.begin(listBytes, opTime)
	crit := &imap.SearchCriteria{}
	if !since.IsZero() {
		crit.Since = since
	}
	d, err := c.c.UIDSearch(crit, nil).Wait()
	if err != nil {
		return nil, fmt.Errorf("imap search: %w", err)
	}
	all := d.AllUIDs()
	if len(all) > MaxUIDs {
		return nil, ErrTooManyMessages
	}
	out := make([]uint32, 0, len(all))
	for _, u := range all {
		out = append(out, uint32(u))
	}
	return out, nil
}

// FetchMeta returns flags, internal date and size for the given UIDs without
// transferring any body.
func (c *Client) FetchMeta(uids []uint32) ([]Meta, error) {
	if len(uids) == 0 {
		return nil, nil
	}
	c.begin(metaBytes, opTime)
	cmd := c.c.Fetch(uidSet(uids), &imap.FetchOptions{UID: true, Flags: true, InternalDate: true, RFC822Size: true})
	defer cmd.Close()
	var out []Meta
	for {
		m := cmd.Next()
		if m == nil {
			break
		}
		buf, err := m.Collect()
		if err != nil {
			return nil, fmt.Errorf("imap fetch meta: %w", err)
		}
		out = append(out, Meta{UID: uint32(buf.UID), Flags: flagsOf(buf.Flags), InternalDate: buf.InternalDate, Size: buf.RFC822Size})
	}
	if err := cmd.Close(); err != nil {
		return nil, fmt.Errorf("imap fetch meta: %w", err)
	}
	return out, nil
}

// FetchFlags is FetchMeta without the date/size — the cheap pass that picks up
// read/starred changes made in another client.
func (c *Client) FetchFlags(uids []uint32) (map[uint32]Flags, error) {
	if len(uids) == 0 {
		return nil, nil
	}
	c.begin(metaBytes, opTime)
	cmd := c.c.Fetch(uidSet(uids), &imap.FetchOptions{UID: true, Flags: true})
	defer cmd.Close()
	out := make(map[uint32]Flags, len(uids))
	for {
		m := cmd.Next()
		if m == nil {
			break
		}
		buf, err := m.Collect()
		if err != nil {
			return nil, fmt.Errorf("imap fetch flags: %w", err)
		}
		out[uint32(buf.UID)] = flagsOf(buf.Flags)
	}
	return out, cmd.Close()
}

// ErrTooManyMessages means a folder reported more messages than any mailbox we
// mirror should have; the sync fails closed instead of building a huge set.
var ErrTooManyMessages = fmt.Errorf("imap: folder lists too many messages")

// ErrTooLarge means the body exceeded the caller's cap; nothing was returned.
var ErrTooLarge = fmt.Errorf("imap: message exceeds size limit")

// FetchRaw downloads the full RFC 5322 source of one message. maxBytes bounds
// what we will buffer: the server controls the literal's length, and "trust the
// declared size" is how a hostile server exhausts memory.
func (c *Client) FetchRaw(uid uint32, maxBytes int64) ([]byte, error) {
	return c.fetchSection(uid, &imap.FetchItemBodySection{Peek: true}, maxBytes)
}

// FetchHeader downloads only the RFC 5322 header block — what a message too
// large to download whole is listed by.
func (c *Client) FetchHeader(uid uint32, maxBytes int64) ([]byte, error) {
	return c.fetchSection(uid, &imap.FetchItemBodySection{Peek: true, Specifier: imap.PartSpecifierHeader}, maxBytes)
}

// FetchPart downloads one MIME part (IMAP part path, e.g. [2] or [2 1]) in its
// still-transfer-encoded form. Used to serve an attachment on demand.
func (c *Client) FetchPart(uid uint32, path []int, maxBytes int64) ([]byte, error) {
	if len(path) == 0 {
		return nil, fmt.Errorf("imap: empty part path")
	}
	return c.fetchSection(uid, &imap.FetchItemBodySection{Peek: true, Part: path}, maxBytes)
}

func (c *Client) fetchSection(uid uint32, sec *imap.FetchItemBodySection, maxBytes int64) ([]byte, error) {
	// The literal itself is capped below; the extra megabyte is for the response
	// framing around it. The deadline is longer because a body can be large.
	c.begin(maxBytes+(1<<20), fetchTime)
	cmd := c.c.Fetch(uidSet([]uint32{uid}), &imap.FetchOptions{UID: true, BodySection: []*imap.FetchItemBodySection{sec}})
	defer cmd.Close()
	var data []byte
	found := false
	for {
		m := cmd.Next()
		if m == nil {
			break
		}
		for {
			item := m.Next()
			if item == nil {
				break
			}
			bs, ok := item.(imapclient.FetchItemDataBodySection)
			if !ok {
				continue
			}
			// The server declares the literal's length and we do not take its
			// word for it: an over-cap body drops the whole connection rather
			// than buffering or draining an attacker-chosen number of bytes.
			if bs.Literal.Size() > maxBytes {
				// Closing the socket (not the client: Client.Close waits for
				// the very reader we are standing in) aborts the transfer.
				c.broken = true
				_ = c.nc.Close()
				return nil, ErrTooLarge
			}
			b, err := io.ReadAll(io.LimitReader(bs.Literal, maxBytes+1))
			if err != nil {
				return nil, fmt.Errorf("imap fetch body: %w", err)
			}
			data, found = b, true
		}
	}
	if err := cmd.Close(); err != nil {
		return nil, fmt.Errorf("imap fetch body: %w", err)
	}
	if !found {
		return nil, fmt.Errorf("imap: uid %d not found", uid)
	}
	return data, nil
}

// SetFlags adds or removes system flags on the selected folder (must be opened
// with write=true).
func (c *Client) SetFlags(uids []uint32, add bool, flags ...imap.Flag) error {
	if len(uids) == 0 {
		return nil
	}
	c.begin(smallBytes, opTime)
	op := imap.StoreFlagsAdd
	if !add {
		op = imap.StoreFlagsDel
	}
	return c.c.Store(uidSet(uids), &imap.StoreFlags{Op: op, Silent: true, Flags: flags}, nil).Close()
}

// MoveTo moves messages out of the selected folder (must be write-opened). Uses
// MOVE when advertised; otherwise COPY + \Deleted + UID EXPUNGE, which only
// removes the UIDs we named — a bare EXPUNGE would also purge anything else the
// user had flagged \Deleted in that folder.
func (c *Client) MoveTo(uids []uint32, dest string) error {
	if len(uids) == 0 {
		return nil
	}
	c.begin(smallBytes, opTime)
	set := uidSet(uids)
	if c.c.Caps().Has(imap.CapMove) {
		if _, err := c.c.Move(set, dest).Wait(); err != nil {
			return fmt.Errorf("imap move: %w", err)
		}
		return nil
	}
	if _, err := c.c.Copy(set, dest).Wait(); err != nil {
		return fmt.Errorf("imap copy: %w", err)
	}
	if err := c.c.Store(set, &imap.StoreFlags{Op: imap.StoreFlagsAdd, Silent: true, Flags: []imap.Flag{imap.FlagDeleted}}, nil).Close(); err != nil {
		return fmt.Errorf("imap flag deleted: %w", err)
	}
	if err := c.c.UIDExpunge(set).Close(); err != nil {
		return fmt.Errorf("imap expunge: %w", err)
	}
	return nil
}

// Append stores a message in a folder (used to file a sent copy where the
// provider does not do it for us).
func (c *Client) Append(folder string, raw []byte, flags []imap.Flag, date time.Time) error {
	c.begin(smallBytes, fetchTime)
	cmd := c.c.Append(folder, int64(len(raw)), &imap.AppendOptions{Flags: flags, Time: date})
	if _, err := io.Copy(cmd, bytes.NewReader(raw)); err != nil {
		_ = cmd.Close()
		return fmt.Errorf("imap append: %w", err)
	}
	if err := cmd.Close(); err != nil {
		return fmt.Errorf("imap append: %w", err)
	}
	_, err := cmd.Wait()
	return err
}

// SearchMessageID finds messages in the SELECTED folder whose Message-ID header
// matches. Used to learn whether the provider filed (and therefore accepted) a
// message whose submission outcome was lost.
func (c *Client) SearchMessageID(messageID string) ([]uint32, error) {
	c.begin(listBytes, opTime)
	crit := &imap.SearchCriteria{Header: []imap.SearchCriteriaHeaderField{{Key: "Message-ID", Value: messageID}}}
	d, err := c.c.UIDSearch(crit, nil).Wait()
	if err != nil {
		return nil, fmt.Errorf("imap search: %w", err)
	}
	all := d.AllUIDs()
	if len(all) > 100 {
		all = all[:100]
	}
	out := make([]uint32, 0, len(all))
	for _, u := range all {
		out = append(out, uint32(u))
	}
	return out, nil
}
