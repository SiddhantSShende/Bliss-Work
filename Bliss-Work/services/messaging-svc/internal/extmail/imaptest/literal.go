package imaptest

import (
	"bytes"

	"github.com/emersion/go-imap/v2"
)

type lit struct {
	*bytes.Reader
	n int64
}

func (l lit) Size() int64 { return l.n }

func literal(s string) imap.LiteralReader {
	return lit{bytes.NewReader([]byte(s)), int64(len(s))}
}
