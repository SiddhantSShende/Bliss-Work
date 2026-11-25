package scan

import (
	"bytes"
	"mime"
	"net/http"
	"path"
	"strings"
)

// PolicyVerdict is the outcome of the type policy.
type PolicyVerdict string

const (
	PolicyOK     PolicyVerdict = "ok"
	BlockedType  PolicyVerdict = "blocked_type"  // extension/type is on the deny list
	TypeMismatch PolicyVerdict = "type_mismatch" // content does not match what the sender claimed
	TooLarge     PolicyVerdict = "too_large"
)

// blockedExt are extensions that execute (or run code when opened) on a user's
// machine. Blocked outright: an attachment someone cannot open safely is not
// worth carrying, and the member still has the message in their real mailbox.
var blockedExt = map[string]bool{
	"exe": true, "scr": true, "com": true, "pif": true, "bat": true, "cmd": true, "msi": true, "msp": true,
	"dll": true, "cpl": true, "sys": true, "drv": true, "ocx": true,
	"js": true, "jse": true, "vbs": true, "vbe": true, "wsf": true, "wsh": true, "ws": true, "hta": true,
	"ps1": true, "ps1xml": true, "psc1": true, "psm1": true, "msh": true, "msh1": true, "msh2": true,
	"jar": true, "jnlp": true, "lnk": true, "scf": true, "url": true, "inf": true, "reg": true,
	"gadget": true, "application": true, "appref-ms": true, "chm": true, "hlp": true,
	"apk": true, "dmg": true, "pkg": true, "app": true, "command": true, "workflow": true,
	"iso": true, "img": true, "vhd": true, "vhdx": true,
	"docm": true, "xlsm": true, "pptm": true, "dotm": true, "xltm": true, "potm": true, "ppam": true, "xlam": true, "sldm": true,
	"svg": true, "svgz": true, "html": true, "htm": true, "xhtml": true, "shtml": true, "mht": true, "mhtml": true,
	"wsc": true, "sct": true, "ade": true, "adp": true, "mdb": true, "mde": true, "xll": true, "msc": true, "iqy": true,
	"one": true, "onepkg": true, "diagcab": true, "library-ms": true, "settingcontent-ms": true, "cab": true, "ocx2": true,
	"sh": true, "bash": true, "csh": true, "py": true, "pyw": true, "rb": true, "pl": true,
}

// Policy configures the type checks.
type Policy struct {
	MaxBytes int64 // refuse anything larger; 0 → 25 MiB
}

func (p Policy) max() int64 {
	if p.MaxBytes > 0 {
		return p.MaxBytes
	}
	return 25 << 20
}

// CheckMetadata applies the checks that need no bytes: size, extension, and
// double-extension tricks ("invoice.pdf.exe", "photo.jpg .scr").
func (p Policy) CheckMetadata(filename, declaredType string, size int64) PolicyVerdict {
	if size > p.max() {
		return TooLarge
	}
	name := strings.ToLower(strings.TrimSpace(path.Base(strings.ReplaceAll(filename, "\\", "/"))))
	// Any dot-separated segment that is a blocked extension counts, so a harmless
	// leading extension cannot hide a dangerous trailing one — and a trailing
	// space/dot ("x.exe ", "x.exe.") that some systems ignore is stripped first.
	name = strings.TrimRight(name, " .")
	parts := strings.Split(name, ".")
	for _, seg := range parts[1:] {
		if blockedExt[strings.TrimSpace(seg)] {
			return BlockedType
		}
	}
	if mt, _, err := mime.ParseMediaType(declaredType); err == nil {
		switch mt {
		case "application/x-msdownload", "application/x-msdos-program", "application/x-executable",
			"application/x-dosexec", "application/x-sh", "application/x-shellscript", "application/java-archive",
			"application/x-msi", "application/x-bat", "application/hta", "text/javascript", "application/javascript",
			"application/x-javascript", "application/vnd.ms-cab-compressed", "application/x-apple-diskimage":
			return BlockedType
		}
	}
	return PolicyOK
}

// family groups content types the sender may legitimately label interchangeably.
type family string

const (
	famUnknown family = ""
	famPDF     family = "pdf"
	famImage   family = "image"
	famZIP     family = "zip" // docx/xlsx/pptx/odt/zip all begin "PK"
	famOLE     family = "ole" // legacy doc/xls/ppt
	famText    family = "text"
	famExec    family = "exec"
)

// sniff classifies content by its leading bytes, not by any name.
func sniff(b []byte) family {
	switch {
	case bytes.HasPrefix(b, []byte("MZ")), // DOS/PE
		bytes.HasPrefix(b, []byte{0x7f, 'E', 'L', 'F'}),
		bytes.HasPrefix(b, []byte{0xCA, 0xFE, 0xBA, 0xBE}), // Mach-O fat / Java class
		bytes.HasPrefix(b, []byte{0xFE, 0xED, 0xFA, 0xCE}), bytes.HasPrefix(b, []byte{0xFE, 0xED, 0xFA, 0xCF}),
		bytes.HasPrefix(b, []byte{0xCF, 0xFA, 0xED, 0xFE}), bytes.HasPrefix(b, []byte{0xCE, 0xFA, 0xED, 0xFE}),
		bytes.HasPrefix(b, []byte("#!")):
		return famExec
	case bytes.HasPrefix(b, []byte("%PDF-")):
		return famPDF
	case bytes.HasPrefix(b, []byte("PK\x03\x04")), bytes.HasPrefix(b, []byte("PK\x05\x06")):
		return famZIP
	case bytes.HasPrefix(b, []byte{0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1}):
		return famOLE
	}
	if strings.HasPrefix(http.DetectContentType(b), "image/") {
		return famImage
	}
	if ct := http.DetectContentType(b); strings.HasPrefix(ct, "text/") {
		return famText
	}
	return famUnknown
}

func declaredFamily(declared, filename string) family {
	mt, _, _ := mime.ParseMediaType(declared)
	ext := strings.ToLower(strings.TrimPrefix(path.Ext(filename), "."))
	switch {
	case mt == "application/pdf" || ext == "pdf":
		return famPDF
	case strings.HasPrefix(mt, "image/"):
		return famImage
	case ext == "png" || ext == "jpg" || ext == "jpeg" || ext == "gif" || ext == "webp" || ext == "bmp":
		return famImage
	case strings.Contains(mt, "openxmlformats") || strings.Contains(mt, "opendocument") || mt == "application/zip",
		ext == "docx" || ext == "xlsx" || ext == "pptx" || ext == "odt" || ext == "ods" || ext == "zip":
		return famZIP
	case mt == "application/msword" || mt == "application/vnd.ms-excel" || mt == "application/vnd.ms-powerpoint",
		ext == "doc" || ext == "xls" || ext == "ppt":
		return famOLE
	case mt == "text/plain" || ext == "txt" || ext == "csv" || ext == "log":
		return famText
	}
	return famUnknown
}

// CheckContent validates the bytes against the claimed type. Executable content
// is blocked whatever it is called; a claim the content contradicts (a ".pdf"
// that is really a PE file, a ".png" that is really a ZIP) is a mismatch.
func (p Policy) CheckContent(filename, declaredType string, data []byte) PolicyVerdict {
	head := data
	if len(head) > 512 {
		head = head[:512]
	}
	got := sniff(head)
	if got == famExec {
		return BlockedType
	}
	want := declaredFamily(declaredType, filename)
	if want == famUnknown || got == famUnknown {
		return PolicyOK // nothing definite to contradict
	}
	if want == got {
		return PolicyOK
	}
	// Plain text claims are routinely wrong in harmless ways (CSV with a BOM, an
	// .txt holding markdown) but a "text" file that is actually a ZIP/PDF/image is not.
	return TypeMismatch
}
