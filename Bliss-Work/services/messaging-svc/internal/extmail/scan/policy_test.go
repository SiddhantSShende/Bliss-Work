package scan

import "testing"

func TestCheckMetadata(t *testing.T) {
	p := Policy{MaxBytes: 1000}
	cases := []struct {
		name, ct string
		size     int64
		want     PolicyVerdict
	}{
		{"report.pdf", "application/pdf", 10, PolicyOK},
		{"photo.JPG", "image/jpeg", 10, PolicyOK},
		{"notes.txt", "text/plain", 10, PolicyOK},
		{"setup.exe", "application/octet-stream", 10, BlockedType},
		{"SETUP.EXE", "application/octet-stream", 10, BlockedType},
		{"invoice.pdf.exe", "application/pdf", 10, BlockedType},
		{"photo.jpg.scr", "image/jpeg", 10, BlockedType},
		{"x.exe ", "application/octet-stream", 10, BlockedType},
		{"x.exe.", "application/octet-stream", 10, BlockedType},
		{`C:\temp\x.bat`, "application/octet-stream", 10, BlockedType},
		{"macro.docm", "application/vnd.ms-word.document.macroEnabled.12", 10, BlockedType},
		{"page.html", "text/html", 10, BlockedType},
		{"x.wsc", "application/octet-stream", 10, BlockedType},
		{"q.iqy", "application/octet-stream", 10, BlockedType},
		{"n.one", "application/octet-stream", 10, BlockedType},
		{"p.settingcontent-ms", "application/octet-stream", 10, BlockedType},
		{"logo.svg", "image/svg+xml", 10, BlockedType},
		{"disk.iso", "application/x-iso9660-image", 10, BlockedType},
		{"noext", "application/x-msdownload", 10, BlockedType},
		{"tool", "application/x-sh", 10, BlockedType},
		{"big.pdf", "application/pdf", 1001, TooLarge},
		{"archive.zip", "application/zip", 10, PolicyOK},
		{"data.xlsx", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", 10, PolicyOK},
	}
	for _, c := range cases {
		if got := p.CheckMetadata(c.name, c.ct, c.size); got != c.want {
			t.Errorf("%q (%s): got %s want %s", c.name, c.ct, got, c.want)
		}
	}
}

func TestCheckContentSniffsRealBytes(t *testing.T) {
	p := Policy{}
	pe := append([]byte("MZ"), make([]byte, 100)...)
	elf := append([]byte{0x7f, 'E', 'L', 'F'}, make([]byte, 100)...)
	script := []byte("#!/bin/sh\nrm -rf /\n")
	pdf := []byte("%PDF-1.4\n...")
	zip := []byte("PK\x03\x04rest")
	png := []byte("\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR")
	cases := []struct {
		name, ct string
		data     []byte
		want     PolicyVerdict
	}{
		{"a.pdf", "application/pdf", pdf, PolicyOK},
		{"a.pdf", "application/pdf", pe, BlockedType},  // a PE file renamed .pdf
		{"photo.png", "image/png", pe, BlockedType},    // …or .png
		{"readme.txt", "text/plain", elf, BlockedType}, // ELF as text
		{"readme.txt", "text/plain", script, BlockedType},
		{"photo.png", "image/png", png, PolicyOK},
		{"photo.png", "image/png", zip, TypeMismatch}, // a ZIP wearing a PNG's name
		{"doc.pdf", "application/pdf", zip, TypeMismatch},
		{"doc.docx", "application/vnd.openxmlformats-officedocument.wordprocessingml.document", zip, PolicyOK},
		{"doc.docx", "application/octet-stream", pdf, TypeMismatch},
		{"unknown.bin", "application/octet-stream", []byte{1, 2, 3, 4}, PolicyOK},
		{"notes.txt", "text/plain", []byte("just text\n"), PolicyOK},
		{"notes.txt", "text/plain", pdf, TypeMismatch},
	}
	for _, c := range cases {
		if got := p.CheckContent(c.name, c.ct, c.data); got != c.want {
			t.Errorf("%q %s: got %s want %s", c.name, c.ct, got, c.want)
		}
	}
}

func TestParseReplyNeverTreatsUnknownAsClean(t *testing.T) {
	for _, bad := range []string{"", "stream: ERROR", "INSTREAM size limit exceeded. ERROR", "stream: OK extra", "OK", "stream:OK", "garbage"} {
		r, err := parseReply(bad)
		if r.Verdict == Clean || err == nil {
			t.Errorf("%q must not be clean (got %+v, err %v)", bad, r, err)
		}
	}
	if r, err := parseReply("stream: OK"); err != nil || r.Verdict != Clean {
		t.Fatalf("%+v %v", r, err)
	}
	r, err := parseReply("stream: Win.Test.EICAR_HDB-1 FOUND")
	if err != nil || r.Verdict != Infected || r.Signature != "Win.Test.EICAR_HDB-1" {
		t.Fatalf("%+v %v", r, err)
	}
}

func TestNoneScannerFailsClosed(t *testing.T) {
	r, err := None{}.Scan(nil, []byte("x"))
	if r.Verdict != Unavailable || err == nil {
		t.Fatalf("%+v %v", r, err)
	}
}
