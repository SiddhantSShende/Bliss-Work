package syncer

import (
	"context"
	"errors"
	"math/rand/v2"
	"sort"
	"strings"
	"time"

	"github.com/task-board/messaging-svc/internal/extmail/imapc"
	"github.com/task-board/messaging-svc/internal/extmail/mimeparse"
	"github.com/task-board/messaging-svc/internal/store"
)

func randFloat() float64 { return rand.Float64() }

const metaChunk = 200

func (w *Worker) syncFolder(ctx context.Context, c *imapc.Client, a store.ExtAccountWork, f *store.ExtFolder, window time.Time, counts *store.ExtSyncCounts) error {
	st, err := c.Select(f.Name, false)
	if err != nil {
		return err
	}
	validity := int64(st.UIDValidity)
	if f.UIDValidity != 0 && f.UIDValidity != validity {
		// Every stored UID now refers to a different message (or none).
		if err := w.store.ResetExtFolder(ctx, a.OrgID, f.ID); err != nil {
			return err
		}
		f.UIDValidity, f.HighestUID, f.HighestModSeq = 0, 0, 0
	}

	uids, err := c.SearchUIDs(window)
	if err != nil {
		return err
	}
	onServer := make(map[uint32]struct{}, len(uids))
	for _, u := range uids {
		onServer[u] = struct{}{}
	}
	// +24h: rows older than that edge may legitimately sit outside the server's
	// SINCE window (day granularity, server timezone), so their absence from the
	// search proves nothing.
	local, err := w.store.ExtLocalUIDs(ctx, a.OrgID, f.ID, validity, window.Add(24*time.Hour))
	if err != nil {
		return err
	}

	// Removed on the server → remove the local copy.
	var gone, both []uint32
	for uid := range local {
		if _, ok := onServer[uid]; ok {
			both = append(both, uid)
		} else {
			gone = append(gone, uid)
		}
	}
	if n, err := w.store.DeleteExtMessages(ctx, a.OrgID, f.ID, validity, gone); err != nil {
		return err
	} else {
		counts.Removed += n
	}

	// Read/starred changes made elsewhere.
	sort.Slice(both, func(i, j int) bool { return both[i] < both[j] })
	changed := map[uint32]store.ExtFlags{}
	for i := 0; i < len(both); i += 500 {
		end := min(i+500, len(both))
		flags, err := c.FetchFlags(both[i:end])
		if err != nil {
			return err
		}
		for uid, fl := range flags {
			nf := store.ExtFlags{Read: fl.Seen, Starred: fl.Flagged, Answered: fl.Answered, Draft: fl.Draft}
			if nf != local[uid] {
				changed[uid] = nf
			}
		}
	}
	if err := w.store.UpdateExtFlags(ctx, a.OrgID, f.ID, validity, changed); err != nil {
		return err
	}
	counts.Updated += len(changed)

	// New mail, newest first, so a first sync shows the recent mail within seconds
	// rather than after the whole window downloaded.
	var fresh []uint32
	for _, u := range uids {
		if _, have := local[u]; !have && int64(u) > f.HighestUID {
			fresh = append(fresh, u)
		}
	}
	sort.Slice(fresh, func(i, j int) bool { return fresh[i] > fresh[j] })

	// Per-account storage cap. The server chooses what it lists AND each message's
	// date (which retention keys on), so retention alone cannot bound a hostile
	// mailbox; a count cap can.
	if len(fresh) > 0 {
		have, err := w.store.CountExtMessages(ctx, a.OrgID, a.ID)
		if err != nil {
			return err
		}
		room := w.cfg.MaxMessages - have
		if room <= 0 {
			counts.OverQuota = true
			return nil // leave the watermark where it is; nothing new is taken
		}
		if len(fresh) > room {
			fresh = fresh[:room]
			counts.OverQuota = true
		}
	}
	ing := &ingest{w: w, c: c, a: a, folder: f, validity: uint32(validity), window: window}
	for i := 0; i < len(fresh) && ing.stopped == ""; i += metaChunk {
		end := min(i+metaChunk, len(fresh))
		if err := ing.chunk(ctx, fresh[i:end]); err != nil {
			return err
		}
	}
	if err := ing.flush(ctx); err != nil {
		return err
	}
	counts.New += ing.stored
	if ing.stopped != "" {
		// Quota reached: the skipped messages stay un-ingested, and the watermark is
		// NOT advanced past them, so they are taken later if space frees up
		// (retention prune, disconnecting another mailbox, a raised limit).
		counts.QuotaScope = ing.stopped
		f.UIDValidity = validity
		return w.store.SetExtFolderState(ctx, a.OrgID, f.ID, store.ExtFolderState{
			UIDValidity: validity, HighestUID: f.HighestUID, HighestModSeq: f.HighestModSeq})
	}

	high := f.HighestUID
	for _, u := range uids {
		if int64(u) > high {
			high = int64(u)
		}
	}
	if int64(st.UIDNext) > 0 && high >= int64(st.UIDNext) {
		high = int64(st.UIDNext) - 1
	}
	f.UIDValidity, f.HighestUID = validity, high
	return w.store.SetExtFolderState(ctx, a.OrgID, f.ID, store.ExtFolderState{
		UIDValidity: validity, HighestUID: high, HighestModSeq: int64(st.HighestModSeq)})
}

// ingest accumulates parsed messages and writes them in bounded batches.
type ingest struct {
	w        *Worker
	c        *imapc.Client
	a        store.ExtAccountWork
	folder   *store.ExtFolder
	validity uint32
	window   time.Time

	batch   []store.ExtMessageIn
	bytes   int64
	stored  int
	stopped string // a byte quota was reached: take no more this pass
}

func (g *ingest) chunk(ctx context.Context, uids []uint32) error {
	metas, err := g.c.FetchMeta(uids)
	if err != nil {
		return err
	}
	// FetchMeta answers in server order; keep newest-first.
	sort.Slice(metas, func(i, j int) bool { return metas[i].UID > metas[j].UID })
	for _, m := range metas {
		if err := ctx.Err(); err != nil {
			return err
		}
		if g.stopped != "" {
			return nil
		}
		// Server timezone skew can return a message from just before the window.
		if !m.InternalDate.IsZero() && m.InternalDate.Before(g.window) {
			continue
		}
		in, err := g.fetchOne(m)
		if err != nil {
			if errors.Is(err, errGone) {
				continue // expunged between search and fetch
			}
			return err
		}
		g.batch = append(g.batch, in)
		g.bytes += m.Size
		if len(g.batch) >= g.w.cfg.BatchSize || g.bytes >= g.w.cfg.BatchBytes {
			if err := g.flush(ctx); err != nil {
				return err
			}
		}
	}
	return nil
}

var errGone = errors.New("message gone")

func (g *ingest) fetchOne(m imapc.Meta) (store.ExtMessageIn, error) {
	in := store.ExtMessageIn{
		UID: m.UID, UIDValidity: g.validity, BodyState: "full", Size: m.Size, ReceivedAt: m.InternalDate,
		Flags: store.ExtFlags{Read: m.Flags.Seen, Starred: m.Flags.Flagged, Answered: m.Flags.Answered, Draft: m.Flags.Draft},
	}
	var raw []byte
	var err error
	if m.Size > g.w.cfg.MaxMessage {
		in.BodyState = "headers_only"
		raw, err = g.c.FetchHeader(m.UID, 1<<20)
	} else {
		raw, err = g.c.FetchRaw(m.UID, g.w.cfg.MaxMessage+(1<<20))
	}
	if err != nil {
		if strings.Contains(err.Error(), "not found") {
			return in, errGone
		}
		if errors.Is(err, imapc.ErrTooLarge) {
			// The server's literal outgrew its own RFC822.SIZE. The connection was
			// dropped to cut it off; fail the pass and retry on a fresh one.
			return in, err
		}
		return in, err
	}
	p, perr := mimeparse.Parse(raw, mimeparse.Limits{})
	if perr != nil {
		in.BodyState = "failed"
		if in.ReceivedAt.IsZero() {
			in.ReceivedAt = g.w.cfg.Now().UTC()
		}
		return in, nil
	}
	if in.ReceivedAt.IsZero() {
		in.ReceivedAt = p.Date
	}
	if in.ReceivedAt.IsZero() {
		in.ReceivedAt = g.w.cfg.Now().UTC()
	}
	in.RFCMessageID, in.InReplyTo = p.MessageID, p.InReplyTo
	in.FromAddr, in.FromName = p.From.Address, p.From.Name
	in.To, in.Cc = addrs(p.To), addrs(p.Cc)
	in.Subject, in.Snippet = p.Subject, p.Snippet
	in.BodyText, in.BodyHTML = p.Text, p.HTML
	for _, at := range p.Attachments {
		in.Attachments = append(in.Attachments, store.ExtAttachmentIn{
			PartPath: dotted(at.PartPath), Filename: at.Filename, ContentType: at.ContentType,
			ContentID: at.ContentID, Encoding: at.Encoding, Size: at.Size, Inline: at.Inline})
	}
	return in, nil
}

func (g *ingest) flush(ctx context.Context) error {
	if len(g.batch) == 0 {
		return nil
	}
	r, err := g.w.store.UpsertExtMessagesQuota(ctx, g.a.OrgID, g.a.ID, g.a.OwnerUserID, g.folder.ID, g.batch, g.w.cfg.Quota)
	if err != nil {
		return err
	}
	g.stored += r.Inserted
	if r.Stopped != "" {
		g.stopped = r.Stopped
	}
	g.batch, g.bytes = g.batch[:0], 0
	if g.w.cfg.afterFlush != nil {
		g.w.cfg.afterFlush()
	}
	if err := g.w.store.ExtendExtLease(ctx, g.a.ID, g.w.cfg.WorkerID, g.w.cfg.Lease); err != nil {
		g.w.log.Warn("lease extend failed", "account", g.a.ID, "folder", g.folder.ID, "err", err)
	}
	return nil
}

func addrs(in []mimeparse.Addr) []store.ExtAddr {
	out := make([]store.ExtAddr, 0, len(in))
	for _, a := range in {
		out = append(out, store.ExtAddr{Name: a.Name, Address: a.Address})
	}
	return out
}

func dotted(path []int) string {
	var b strings.Builder
	for i, n := range path {
		if i > 0 {
			b.WriteByte('.')
		}
		b.WriteString(itoa(n))
	}
	return b.String()
}

func itoa(n int) string {
	if n < 10 {
		return string(rune('0' + n))
	}
	return itoa(n/10) + string(rune('0'+n%10))
}
