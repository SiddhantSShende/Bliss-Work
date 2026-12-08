// DEFERRED FEATURE — BLISSWORK EXTERNAL MAIL V2
//
// Intentionally retained for future Google/Microsoft SSO email integration.
// External Mail is temporarily disabled.
// DO NOT DELETE as dead code.
// DO NOT REMOVE associated services, interfaces, models, routes,
// migrations, or frontend components.
// Reactivation requires approved External Mail V2 implementation.
// See docs/architecture/DEFERRED_EXTERNAL_MAIL_V2.md.

// Package mimeparse turns a raw RFC 5322 message into the structured, safe form
// BlissWork stores. The input is hostile by definition: it came from an arbitrary
// sender through an arbitrary provider. So parsing is bounded in depth, part
// count and bytes; HTML is reduced to an allow-list; and attachment bytes are
// never kept — only enough metadata (IMAP part path, encoding) to fetch the part
// again on demand.
package mimeparse

import (
	"errors"
	"io"
	"mime"
	"net/mail"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/emersion/go-message"
	_ "github.com/emersion/go-message/charset" // register legacy charsets (windows-1252, iso-8859-*, gbk, …)
	gomail "github.com/emersion/go-message/mail"
)

// Limits bound the work done on one message.
type Limits struct {
	MaxDepth     int   // multipart nesting
	MaxParts     int   // total leaf parts
	MaxTextBytes int64 // per body (text and HTML), after decoding
	MaxAttBytes  int64 // counted per attachment when measuring its size
}

// DefaultLimits are the production limits.
var DefaultLimits = Limits{MaxDepth: 8, MaxParts: 200, MaxTextBytes: 1 << 20, MaxAttBytes: 100 << 20}

// Addr is one parsed mailbox.
type Addr struct{ Name, Address string }

// Attachment is metadata about a non-body part. Bytes are not kept.
type Attachment struct {
	PartPath    []int  // IMAP part path, usable with BODY.PEEK[<path>]
	Filename    string // sanitised leaf
	ContentType string // lower-case media type as declared by the sender (UNTRUSTED)
	Size        int64  // decoded size
	ContentID   string // without angle brackets
	Inline      bool
	Encoding    string // Content-Transfer-Encoding as declared
}

// Parsed is the structured message.
type Parsed struct {
	MessageID      string
	InReplyTo      string
	References     []string
	Subject        string
	From           Addr
	To, Cc         []Addr
	Date           time.Time
	Text           string // decoded plain text ("" if the message has none)
	HTML           string // SANITISED html ("" if none)
	Snippet        string
	HasAttachments bool
	Attachments    []Attachment
	Truncated      bool // a body was cut at MaxTextBytes
}

// ErrMalformed means the message could not be parsed at all.
var ErrMalformed = errors.New("mimeparse: malformed message")

type walker struct {
	lim   Limits
	out   *Parsed
	parts int
}

// Parse parses raw. It never panics on hostile input (recovered below) and
// returns a best-effort result for messages that are merely sloppy.
func Parse(raw []byte, lim Limits) (res *Parsed, err error) {
	defer func() {
		if r := recover(); r != nil {
			res, err = nil, ErrMalformed
		}
	}()
	if lim.MaxDepth == 0 {
		lim = DefaultLimits
	}
	ent, rerr := message.Read(bytesReader(raw))
	if ent == nil || (rerr != nil && !message.IsUnknownCharset(rerr) && !message.IsUnknownEncoding(rerr)) {
		return nil, ErrMalformed
	}
	out := &Parsed{}
	h := gomail.Header{Header: ent.Header}
	out.Subject = clean(headerText(ent.Header, "Subject"), 998)
	out.MessageID = id(ent.Header.Get("Message-Id"))
	out.InReplyTo = id(ent.Header.Get("In-Reply-To"))
	for _, f := range strings.Fields(ent.Header.Get("References")) {
		out.References = append(out.References, id(f))
		if len(out.References) >= 50 {
			break
		}
	}
	if d, err := h.Date(); err == nil {
		out.Date = d.UTC()
	}
	if l, err := h.AddressList("From"); err == nil && len(l) > 0 {
		out.From = toAddr(l[0])
	}
	out.To = addrs(h, "To")
	out.Cc = addrs(h, "Cc")

	w := &walker{lim: lim, out: out}
	w.walk(ent, nil, 0)

	switch {
	case out.Text != "":
		out.Snippet = snippet(out.Text)
	case out.HTML != "":
		out.Snippet = snippet(HTMLToText(out.HTML))
	}
	out.HasAttachments = len(out.Attachments) > 0
	return out, nil
}

func (w *walker) walk(e *message.Entity, path []int, depth int) {
	ct, params, err := e.Header.ContentType()
	if err != nil || ct == "" {
		ct, params = "text/plain", map[string]string{}
	}
	ct = strings.ToLower(ct)

	if strings.HasPrefix(ct, "multipart/") && depth < w.lim.MaxDepth {
		if mr := e.MultipartReader(); mr != nil {
			i := 0
			for {
				p, err := mr.NextPart()
				if err != nil && p == nil {
					return
				}
				if p == nil {
					return
				}
				i++
				if w.parts >= w.lim.MaxParts {
					w.out.Truncated = true
					return
				}
				w.walk(p, append(append([]int(nil), path...), i), depth+1)
			}
		}
		return
	}
	if len(path) == 0 {
		path = []int{1} // a single-part message's body is part 1
	}
	w.parts++

	disp, dparams, _ := e.Header.ContentDisposition()
	name := dparams["filename"]
	if name == "" {
		name = params["name"]
	}
	isText := (ct == "text/plain" || ct == "text/html")
	isAttachment := disp == "attachment" || name != "" || !isText
	// A text body that is nominally inline but already provided is also treated as content, not dropped.
	if !isAttachment {
		w.body(e, ct)
		return
	}
	size := w.measure(e)
	a := Attachment{
		PartPath:    path,
		Filename:    safeName(name, ct),
		ContentType: sanitizeMediaType(ct),
		Size:        size,
		ContentID:   id(e.Header.Get("Content-Id")),
		Inline:      disp == "inline",
		Encoding:    strings.ToLower(clean(e.Header.Get("Content-Transfer-Encoding"), 32)),
	}
	if len(w.out.Attachments) < 100 {
		w.out.Attachments = append(w.out.Attachments, a)
	}
}

func (w *walker) body(e *message.Entity, ct string) {
	b, err := io.ReadAll(io.LimitReader(e.Body, w.lim.MaxTextBytes+1))
	if err != nil && len(b) == 0 {
		return
	}
	if int64(len(b)) > w.lim.MaxTextBytes {
		b = b[:w.lim.MaxTextBytes]
		w.out.Truncated = true
	}
	s := strings.ToValidUTF8(string(b), "�")
	s = strings.ReplaceAll(s, "\x00", "")
	switch ct {
	case "text/plain":
		if w.out.Text == "" {
			w.out.Text = s
		}
	case "text/html":
		if w.out.HTML == "" {
			clean, cut := SanitizeHTML(s)
			w.out.HTML = clean
			w.out.Truncated = w.out.Truncated || cut
		}
	}
}

func (w *walker) measure(e *message.Entity) int64 {
	n, _ := io.Copy(io.Discard, io.LimitReader(e.Body, w.lim.MaxAttBytes))
	return n
}

func headerText(h message.Header, k string) string {
	s, err := h.Text(k)
	if err != nil {
		return h.Get(k)
	}
	return s
}

func addrs(h gomail.Header, k string) []Addr {
	l, err := h.AddressList(k)
	if err != nil {
		return nil
	}
	out := make([]Addr, 0, len(l))
	for _, a := range l {
		out = append(out, toAddr(a))
		if len(out) >= 200 {
			break
		}
	}
	return out
}

func toAddr(a *mail.Address) Addr {
	return Addr{Name: clean(a.Name, 200), Address: strings.ToLower(clean(a.Address, 320))}
}

// id normalises a Message-ID / Content-ID style token for storage in a plain
// text column. Every byte here is attacker-chosen, and a NUL or an invalid UTF-8
// sequence makes Postgres REJECT the row — which would fail the whole batch on
// every retry and wedge the recipient's sync behind one hostile message. So it is
// stripped of control bytes, forced to valid UTF-8 and length-bounded.
func id(raw string) string {
	return clean(strings.Trim(strings.TrimSpace(raw), "<>"), 998)
}

// clean makes a header-derived string safe to store and display: valid UTF-8, no
// control characters, bounded length.
func clean(s string, max int) string {
	s = strings.ToValidUTF8(s, "�")
	s = strings.Map(func(r rune) rune {
		if r < 0x20 && r != '\t' || r == 0x7f {
			return -1
		}
		return r
	}, s)
	s = strings.TrimSpace(s)
	if len(s) > max {
		s = s[:max]
		for len(s) > 0 && !utf8.ValidString(s) {
			s = s[:len(s)-1]
		}
	}
	return s
}

func snippet(s string) string {
	s = strings.Join(strings.Fields(s), " ")
	r := []rune(s)
	if len(r) > 200 {
		return string(r[:200]) + "…"
	}
	return s
}

// safeName derives a display filename that is a harmless leaf.
func safeName(name, ct string) string {
	if dec, err := new(mime.WordDecoder).DecodeHeader(name); err == nil {
		name = dec
	}
	name = strings.Map(func(r rune) rune {
		if r < 0x20 || r == 0x7f || r == '/' || r == '\\' || r == ':' || r == '\u202E' /* RTL override: "exe.txt" spoofing */ {
			return '_'
		}
		return r
	}, name)
	name = strings.TrimSpace(strings.ToValidUTF8(name, "_"))
	if name == "" || name == "." || name == ".." {
		return "attachment"
	}
	if len(name) > 200 {
		name = name[:200]
		for !utf8.ValidString(name) {
			name = name[:len(name)-1]
		}
	}
	return name
}

func sanitizeMediaType(ct string) string {
	t, _, err := mime.ParseMediaType(ct)
	if err != nil || len(t) > 100 {
		return "application/octet-stream"
	}
	return t
}
