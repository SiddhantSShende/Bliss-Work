// Message composition follows the structure of Aerion internal/smtp/message.go
// (Apache-2.0, see ../NOTICE.md) — multipart/mixed ▸ multipart/alternative with
// quoted-printable text — and was rewritten for a server that composes on behalf
// of tenants. Differences from the original:
//
//   - every address is parsed with net/mail and rejected if it contains control
//     characters, so an address can never smuggle a header or an SMTP command;
//   - header values containing CR/LF are REJECTED, not silently stripped
//     (stripping "a\r\nBcc: x" yields "aBcc: x", a different, still-wrong message);
//   - Message-ID uses the sender's own domain, not a product name;
//   - no User-Agent header, no S/MIME/PGP options (not offered).
package smtpc

import (
	"bytes"
	"encoding/base64"
	"errors"
	"fmt"
	"mime"
	"mime/multipart"
	"mime/quotedprintable"
	"net/mail"
	"net/textproto"
	"path/filepath"
	"strings"
	"time"

	"github.com/google/uuid"
)

// ErrHeaderInjection is returned when an input would break out of its header.
var ErrHeaderInjection = errors.New("smtp: control characters in header value")

// Address is a mailbox with an optional display name.
type Address struct{ Name, Address string }

// Attachment is a file to attach. Content is the raw (decoded) bytes.
type Attachment struct {
	Filename    string
	ContentType string
	Content     []byte
}

// Message is a composed email.
type Message struct {
	From        Address
	To, Cc      []Address
	Bcc         []Address // envelope only; never written to headers
	Subject     string
	TextBody    string
	HTMLBody    string
	InReplyTo   string   // a Message-ID, with angle brackets
	References  []string // Message-IDs
	Attachments []Attachment
	// Now and MessageID are injectable for tests; zero values pick sensible ones.
	Now       time.Time
	MessageID string
}

const maxRecipients = 100

func hasCtl(s string) bool { return strings.ContainsAny(s, "\x00\r\n") }

// ParseAddress validates one address and returns its bare form.
func ParseAddress(s string) (string, error) {
	if hasCtl(s) {
		return "", ErrHeaderInjection
	}
	a, err := mail.ParseAddress(strings.TrimSpace(s))
	if err != nil {
		return "", fmt.Errorf("smtp: invalid address: %w", err)
	}
	at := strings.LastIndex(a.Address, "@")
	if hasCtl(a.Address) || at <= 0 || at == len(a.Address)-1 {
		return "", ErrHeaderInjection
	}
	// net/smtp only refuses CR/LF in RCPT TO:<…>. A quoted local part such as
	// "a> SIZE=1"@x would otherwise reach the server as raw protocol text, so the
	// characters that delimit an SMTP path or parameter are refused outright.
	if strings.ContainsAny(a.Address, "<> \t\"") || strings.ContainsFunc(a.Address, func(r rune) bool { return r < 0x20 || r == 0x7f }) {
		return "", ErrHeaderInjection
	}
	return a.Address, nil
}

func (a Address) format() (string, error) {
	if hasCtl(a.Name) {
		return "", ErrHeaderInjection
	}
	bare, err := ParseAddress(a.Address)
	if err != nil {
		return "", err
	}
	// net/mail quotes specials and RFC 2047-encodes non-ASCII display names.
	return (&mail.Address{Name: a.Name, Address: bare}).String(), nil
}

func formatList(as []Address) (string, error) {
	parts := make([]string, 0, len(as))
	for _, a := range as {
		s, err := a.format()
		if err != nil {
			return "", err
		}
		parts = append(parts, s)
	}
	return strings.Join(parts, ", "), nil
}

// Envelope returns the bare sender and every recipient (To, Cc and Bcc).
func (m *Message) Envelope() (from string, rcpts []string, err error) {
	if from, err = ParseAddress(m.From.Address); err != nil {
		return "", nil, err
	}
	for _, list := range [][]Address{m.To, m.Cc, m.Bcc} {
		for _, a := range list {
			r, err := ParseAddress(a.Address)
			if err != nil {
				return "", nil, err
			}
			rcpts = append(rcpts, r)
		}
	}
	if len(rcpts) == 0 {
		return "", nil, errors.New("smtp: no recipients")
	}
	if len(rcpts) > maxRecipients {
		return "", nil, fmt.Errorf("smtp: more than %d recipients", maxRecipients)
	}
	return from, rcpts, nil
}

type headerWriter struct {
	buf bytes.Buffer
	err error
}

func (h *headerWriter) set(name, value string) {
	if h.err != nil {
		return
	}
	if hasCtl(value) {
		h.err = fmt.Errorf("%w: %s", ErrHeaderInjection, name)
		return
	}
	fmt.Fprintf(&h.buf, "%s: %s\r\n", name, value)
}

// RFC822 renders the message.
func (m *Message) RFC822() ([]byte, error) {
	from, err := m.From.format()
	if err != nil {
		return nil, err
	}
	if _, _, err := m.Envelope(); err != nil {
		return nil, err
	}
	to, err := formatList(m.To)
	if err != nil {
		return nil, err
	}
	cc, err := formatList(m.Cc)
	if err != nil {
		return nil, err
	}
	now := m.Now
	if now.IsZero() {
		now = time.Now()
	}
	mid := m.MessageID
	if mid == "" {
		bare, _ := ParseAddress(m.From.Address)
		domain := bare[strings.LastIndex(bare, "@")+1:]
		mid = "<" + uuid.NewString() + "@" + domain + ">"
	}

	h := &headerWriter{}
	h.set("From", from)
	if to != "" {
		h.set("To", to)
	}
	if cc != "" {
		h.set("Cc", cc)
	}
	h.set("Subject", encodeSubject(m.Subject))
	h.set("Date", now.Format(time.RFC1123Z))
	h.set("Message-ID", mid)
	h.set("MIME-Version", "1.0")
	if m.InReplyTo != "" {
		h.set("In-Reply-To", m.InReplyTo)
	}
	if len(m.References) > 0 {
		h.set("References", strings.Join(m.References, " "))
	}
	if h.err != nil {
		return nil, h.err
	}

	body := &bytes.Buffer{}
	switch {
	case len(m.Attachments) > 0:
		err = writeMixed(h, body, m)
	case m.HTMLBody != "" && m.TextBody != "":
		err = writeAlternative(h, body, m.TextBody, m.HTMLBody)
	case m.HTMLBody != "":
		h.set("Content-Type", "text/html; charset=utf-8")
		h.set("Content-Transfer-Encoding", "quoted-printable")
		writeQP(body, m.HTMLBody)
	default:
		h.set("Content-Type", "text/plain; charset=utf-8")
		h.set("Content-Transfer-Encoding", "quoted-printable")
		writeQP(body, m.TextBody)
	}
	if err != nil {
		return nil, err
	}
	if h.err != nil {
		return nil, h.err
	}
	h.buf.WriteString("\r\n")
	h.buf.Write(body.Bytes())
	return h.buf.Bytes(), nil
}

func encodeSubject(s string) string {
	for _, r := range s {
		if r > 127 {
			return mime.QEncoding.Encode("utf-8", s)
		}
	}
	return s
}

func writeQP(w *bytes.Buffer, s string) {
	q := quotedprintable.NewWriter(w)
	_, _ = q.Write([]byte(s))
	_ = q.Close()
}

func writeAlternative(h *headerWriter, body *bytes.Buffer, text, html string) error {
	mw := multipart.NewWriter(body)
	h.set("Content-Type", fmt.Sprintf("multipart/alternative; boundary=%q", mw.Boundary()))
	return alternativeParts(mw, text, html)
}

func alternativeParts(mw *multipart.Writer, text, html string) error {
	for _, p := range []struct{ ct, body string }{{"text/plain", text}, {"text/html", html}} {
		hdr := textproto.MIMEHeader{}
		hdr.Set("Content-Type", p.ct+"; charset=utf-8")
		hdr.Set("Content-Transfer-Encoding", "quoted-printable")
		w, err := mw.CreatePart(hdr)
		if err != nil {
			return err
		}
		q := quotedprintable.NewWriter(w)
		_, _ = q.Write([]byte(p.body))
		_ = q.Close()
	}
	return mw.Close()
}

func writeMixed(h *headerWriter, body *bytes.Buffer, m *Message) error {
	mw := multipart.NewWriter(body)
	h.set("Content-Type", fmt.Sprintf("multipart/mixed; boundary=%q", mw.Boundary()))

	// The readable body is one part: alternative if both forms exist.
	var inner bytes.Buffer
	var innerCT string
	switch {
	case m.HTMLBody != "" && m.TextBody != "":
		iw := multipart.NewWriter(&inner)
		innerCT = fmt.Sprintf("multipart/alternative; boundary=%q", iw.Boundary())
		if err := alternativeParts(iw, m.TextBody, m.HTMLBody); err != nil {
			return err
		}
	case m.HTMLBody != "":
		innerCT = "text/html; charset=utf-8"
		writeQP(&inner, m.HTMLBody)
	default:
		innerCT = "text/plain; charset=utf-8"
		writeQP(&inner, m.TextBody)
	}
	hdr := textproto.MIMEHeader{}
	hdr.Set("Content-Type", innerCT)
	if !strings.HasPrefix(innerCT, "multipart/") {
		hdr.Set("Content-Transfer-Encoding", "quoted-printable")
	}
	pw, err := mw.CreatePart(hdr)
	if err != nil {
		return err
	}
	if _, err := pw.Write(inner.Bytes()); err != nil {
		return err
	}

	for _, a := range m.Attachments {
		name := SafeFilename(a.Filename)
		ct := a.ContentType
		if ct == "" || hasCtl(ct) {
			ct = "application/octet-stream"
		}
		ah := textproto.MIMEHeader{}
		ah.Set("Content-Type", mime.FormatMediaType(ct, map[string]string{"name": name}))
		ah.Set("Content-Disposition", mime.FormatMediaType("attachment", map[string]string{"filename": name}))
		ah.Set("Content-Transfer-Encoding", "base64")
		w, err := mw.CreatePart(ah)
		if err != nil {
			return err
		}
		enc := base64.StdEncoding.EncodeToString(a.Content)
		for len(enc) > 76 {
			_, _ = w.Write([]byte(enc[:76] + "\r\n"))
			enc = enc[76:]
		}
		_, _ = w.Write([]byte(enc + "\r\n"))
	}
	return mw.Close()
}

// SafeFilename reduces a user-supplied attachment name to a harmless leaf:
// no directories, no control characters, bounded length.
func SafeFilename(name string) string {
	name = strings.Map(func(r rune) rune {
		if r < 0x20 || r == 0x7f || r == '\\' || r == '/' || r == ':' {
			return '_'
		}
		return r
	}, name)
	name = filepath.Base(strings.TrimSpace(name))
	if name == "" || name == "." || name == ".." {
		return "attachment"
	}
	if len(name) > 200 {
		name = name[:200]
	}
	return name
}

// NewMessageID returns a fresh RFC 5322 Message-ID on the sender's own domain.
// Callers generate it BEFORE composing so it can be recorded with the queued send
// and used later to look the message up in the provider's Sent folder.
func NewMessageID(fromAddress string) string {
	domain := "localhost"
	if at := strings.LastIndex(fromAddress, "@"); at >= 0 && at < len(fromAddress)-1 {
		domain = fromAddress[at+1:]
	}
	return "<" + uuid.NewString() + "@" + domain + ">"
}
