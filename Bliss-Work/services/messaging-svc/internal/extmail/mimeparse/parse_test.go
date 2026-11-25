package mimeparse

import (
	"encoding/base64"
	"strings"
	"testing"
	"unicode/utf8"
)

func crlf(s string) []byte { return []byte(strings.ReplaceAll(s, "\n", "\r\n")) }

func TestPlainMessage(t *testing.T) {
	p, err := Parse(crlf("From: Bob <BOB@Example.org>\nTo: a@x.com, \"C, D\" <c@x.com>\nSubject: =?UTF-8?Q?H=C3=A9llo?=\nMessage-ID: <abc@example.org>\nIn-Reply-To: <prev@x>\nReferences: <r1@x> <r2@x>\nDate: Mon, 02 Jan 2026 15:04:05 +0000\n\nHi there\n"), Limits{})
	if err != nil {
		t.Fatal(err)
	}
	if p.Subject != "Héllo" || p.From.Address != "bob@example.org" || p.From.Name != "Bob" {
		t.Fatalf("%+v", p)
	}
	if len(p.To) != 2 || p.To[1].Name != "C, D" {
		t.Fatalf("to %+v", p.To)
	}
	if p.MessageID != "abc@example.org" || p.InReplyTo != "prev@x" || len(p.References) != 2 {
		t.Fatalf("ids %+v", p)
	}
	if !strings.Contains(p.Text, "Hi there") || p.Snippet != "Hi there" || p.HasAttachments {
		t.Fatalf("%+v", p)
	}
}

func TestLegacyCharsets(t *testing.T) {
	// 0xE9 is é in ISO-8859-1 and windows-1252.
	for _, cs := range []string{"iso-8859-1", "windows-1252"} {
		p, err := Parse(append(crlf("From: a@b.com\nSubject: x\nContent-Type: text/plain; charset="+cs+"\nContent-Transfer-Encoding: 8bit\n\ncaf"), 0xE9), Limits{})
		if err != nil || !strings.Contains(p.Text, "café") {
			t.Errorf("%s: text=%q err=%v", cs, p.Text, err)
		}
	}
}

const multipart = `From: a@b.com
Subject: report
MIME-Version: 1.0
Content-Type: multipart/mixed; boundary="MIX"

--MIX
Content-Type: multipart/alternative; boundary="ALT"

--ALT
Content-Type: text/plain; charset=utf-8

plain body
--ALT
Content-Type: text/html; charset=utf-8

<p>html <b>body</b></p>
--ALT--
--MIX
Content-Type: application/pdf; name="r.pdf"
Content-Disposition: attachment; filename="r.pdf"
Content-Transfer-Encoding: base64

` + "JVBERi0xLjQK" + `
--MIX
Content-Type: image/png
Content-Disposition: inline; filename="logo.png"
Content-ID: <logo@x>
Content-Transfer-Encoding: base64

iVBORw0KGgo=
--MIX--
`

func TestMultipartPartPathsAndAttachments(t *testing.T) {
	p, err := Parse(crlf(multipart), Limits{})
	if err != nil {
		t.Fatal(err)
	}
	if p.Text != "plain body" && !strings.HasPrefix(p.Text, "plain body") {
		t.Fatalf("text %q", p.Text)
	}
	if !strings.Contains(p.HTML, "<b>body</b>") {
		t.Fatalf("html %q", p.HTML)
	}
	if len(p.Attachments) != 2 || !p.HasAttachments {
		t.Fatalf("%+v", p.Attachments)
	}
	pdf, img := p.Attachments[0], p.Attachments[1]
	// IMAP numbering: part 1 is the alternative container, so attachments are 2 and 3.
	if pdf.PartPath[0] != 2 || img.PartPath[0] != 3 {
		t.Fatalf("part paths %v %v", pdf.PartPath, img.PartPath)
	}
	if pdf.Filename != "r.pdf" || pdf.ContentType != "application/pdf" || pdf.Size != 9 || pdf.Encoding != "base64" {
		t.Fatalf("%+v", pdf)
	}
	if !img.Inline || img.ContentID != "logo@x" {
		t.Fatalf("%+v", img)
	}
}

func TestHostileHTMLIsNeutralised(t *testing.T) {
	cases := map[string]string{
		"script":        `<p>a</p><script>alert(1)</script>`,
		"onerror":       `<img src="cid:x" onerror="alert(1)">`,
		"js href":       `<a href="javascript:alert(1)">x</a>`,
		"js href case":  `<a href="JaVaScRiPt:alert(1)">x</a>`,
		"entity js":     `<a href="&#106;avascript:alert(1)">x</a>`,
		"data img":      `<img src="data:image/svg+xml;base64,PHN2Zz48c2NyaXB0Pg==">`,
		"remote img":    `<img src="https://tracker.example/p.gif">`,
		"http img":      `<img src="http://tracker.example/p.gif">`,
		"style tag":     `<style>body{background:url(https://t.example/x)}</style><p>x</p>`,
		"style attr":    `<p style="background:url(https://t.example/x)">x</p>`,
		"svg":           `<svg onload="alert(1)"><script>1</script></svg>`,
		"iframe":        `<iframe src="https://evil.example"></iframe>`,
		"form":          `<form action="https://evil.example"><input name=p></form>`,
		"meta refresh":  `<meta http-equiv="refresh" content="0;url=https://evil.example">`,
		"base":          `<base href="https://evil.example/">`,
		"link":          `<link rel="stylesheet" href="https://evil.example/x.css">`,
		"object":        `<object data="x"></object><embed src="x">`,
		"nested script": `<scr<script>ipt>alert(1)</scr</script>ipt>`,
		"bg attr":       `<table background="https://t.example/x"><tr><td>x</td></tr></table>`,
	}
	bad := []string{"<script", "javascript:", "onerror", "onload", "data:", "tracker.example", "t.example", "evil.example", "<style", "<svg", "<iframe", "<form", "<meta", "<base", "<link", "<object", "<embed", " style=", "background="}
	for name, in := range cases {
		out, _ := SanitizeHTML(in)
		low := strings.ToLower(out)
		for _, b := range bad {
			if strings.Contains(low, b) {
				t.Errorf("%s: output still contains %q: %s", name, b, out)
			}
		}
	}
	out, _ := SanitizeHTML(`<p>keep</p><img src="cid:logo@x" alt="l"><a href="https://ok.example/x">go</a>`)
	for _, want := range []string{"<p>keep</p>", `src="cid:logo@x"`, `href="https://ok.example/x"`, `rel="`, "noopener"} {
		if !strings.Contains(out, want) {
			t.Errorf("legit content lost (%q): %s", want, out)
		}
	}
}

func TestBombsAreBounded(t *testing.T) {
	// Deep nesting.
	var b strings.Builder
	b.WriteString("From: a@b.com\nContent-Type: multipart/mixed; boundary=B0\n\n")
	for i := 0; i < 50; i++ {
		b.WriteString("--B" + string(rune('0'+i%10)) + string(rune('a'+i/10)) + "\n")
	}
	if _, err := Parse(crlf(b.String()), Limits{}); err != nil && err != ErrMalformed {
		t.Fatal(err)
	}
	// Many parts.
	var m strings.Builder
	m.WriteString("From: a@b.com\nContent-Type: multipart/mixed; boundary=XX\n\n")
	for i := 0; i < 1000; i++ {
		m.WriteString("--XX\nContent-Type: text/plain; name=\"f.txt\"\nContent-Disposition: attachment; filename=\"f.txt\"\n\nx\n")
	}
	m.WriteString("--XX--\n")
	p, err := Parse(crlf(m.String()), Limits{})
	if err != nil {
		t.Fatal(err)
	}
	if len(p.Attachments) > DefaultLimits.MaxParts || !p.Truncated {
		t.Fatalf("attachments=%d truncated=%v", len(p.Attachments), p.Truncated)
	}
	// Huge body.
	big := "From: a@b.com\nContent-Type: text/plain\n\n" + strings.Repeat("a", 3<<20)
	p, err = Parse(crlf(big), Limits{})
	if err != nil || int64(len(p.Text)) > DefaultLimits.MaxTextBytes || !p.Truncated {
		t.Fatalf("len=%d err=%v truncated=%v", len(p.Text), err, p.Truncated)
	}
}

func TestMalformedNeverPanics(t *testing.T) {
	for _, in := range []string{"", "\x00\x01\x02", "Content-Type: multipart/mixed\n\nno boundary", "From: \x00@\n\n", strings.Repeat("A", 100000)} {
		_, _ = Parse([]byte(in), Limits{})
	}
}

func TestFilenameSpoofingAndPaths(t *testing.T) {
	for in, want := range map[string]string{
		"../../etc/passwd": ".._.._etc_passwd",
		"a\u202Eexe.txt":   "a_exe.txt",
		"":                 "attachment",
		"..":               "attachment",
	} {
		if got := safeName(in, "application/octet-stream"); got != want {
			t.Errorf("safeName(%q)=%q want %q", in, got, want)
		}
	}
}

func TestDecodeTransfer(t *testing.T) {
	enc := base64.StdEncoding.EncodeToString([]byte("hello world, this is a longer payload"))
	wrapped := enc[:20] + "\r\n" + enc[20:]
	got, err := DecodeTransfer("base64", []byte(wrapped), 1<<20)
	if err != nil || string(got) != "hello world, this is a longer payload" {
		t.Fatalf("%q %v", got, err)
	}
	if _, err := DecodeTransfer("base64", []byte(enc), 5); err != ErrTooLarge {
		t.Fatalf("want ErrTooLarge got %v", err)
	}
	got, _ = DecodeTransfer("quoted-printable", []byte("caf=C3=A9"), 100)
	if string(got) != "café" {
		t.Fatalf("%q", got)
	}
	if _, err := DecodeTransfer("uuencode", []byte("x"), 10); err == nil {
		t.Fatal("unknown encoding must fail")
	}
}

// One hostile message must not be able to poison the recipient's whole sync: a NUL
// or invalid UTF-8 in an id makes Postgres reject the row.
func TestHeaderDerivedIdsAreSafeForStorage(t *testing.T) {
	raw := "From: a@b.com\r\nMessage-ID: <a\x00b@x>\r\nIn-Reply-To: <\xff\xfe@x>\r\nReferences: <r\x00@x> <ok@x>\r\n" +
		"Content-Type: multipart/mixed; boundary=B\r\n\r\n--B\r\nContent-Type: image/png\r\nContent-Disposition: inline; filename=a.png\r\n" +
		"Content-ID: <c\x00id\xff>\r\nContent-Transfer-Encoding: base64\x00\r\n\r\niVBORw0KGgo=\r\n--B--\r\n"
	p, err := Parse([]byte(raw), Limits{})
	if err != nil {
		t.Fatal(err)
	}
	long := strings.Repeat("x", 5000)
	pl, _ := Parse([]byte("From: a@b.com\r\nMessage-ID: <"+long+">\r\n\r\nhi"), Limits{})
	all := []string{p.MessageID, p.InReplyTo, pl.MessageID}
	all = append(all, p.References...)
	for _, a := range p.Attachments {
		all = append(all, a.ContentID, a.Encoding)
	}
	for _, s := range all {
		if strings.ContainsRune(s, 0) || !utf8.ValidString(s) || len(s) > 998 {
			t.Errorf("unsafe stored id: %q (len %d)", s, len(s))
		}
	}
}
