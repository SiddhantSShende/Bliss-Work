package mimeparse

import (
	"bytes"
	"encoding/base64"
	"errors"
	"io"
	"mime/quotedprintable"
	"strings"
)

// DecodeTransfer undoes a Content-Transfer-Encoding on bytes fetched with
// BODY.PEEK[<part>], which the server returns still encoded. maxOut bounds the
// decoded size (a few KiB of base64 cannot legitimately expand beyond 3/4 of
// itself, but quoted-printable and a lying length can't be trusted either).
func DecodeTransfer(encoding string, data []byte, maxOut int64) ([]byte, error) {
	switch strings.ToLower(strings.TrimSpace(encoding)) {
	case "base64":
		// Tolerate the CRLFs and stray whitespace real encoders emit.
		compact := bytes.Map(func(r rune) rune {
			if r == '\r' || r == '\n' || r == ' ' || r == '\t' {
				return -1
			}
			return r
		}, data)
		out := make([]byte, base64.StdEncoding.DecodedLen(len(compact)))
		n, err := base64.StdEncoding.Decode(out, compact)
		if err != nil {
			// Some senders omit padding.
			out = make([]byte, base64.RawStdEncoding.DecodedLen(len(bytes.TrimRight(compact, "="))))
			n, err = base64.RawStdEncoding.Decode(out, bytes.TrimRight(compact, "="))
			if err != nil {
				return nil, err
			}
		}
		if int64(n) > maxOut {
			return nil, ErrTooLarge
		}
		return out[:n], nil
	case "quoted-printable":
		b, err := io.ReadAll(io.LimitReader(quotedprintable.NewReader(bytes.NewReader(data)), maxOut+1))
		if err != nil {
			return nil, err
		}
		if int64(len(b)) > maxOut {
			return nil, ErrTooLarge
		}
		return b, nil
	case "", "7bit", "8bit", "binary":
		if int64(len(data)) > maxOut {
			return nil, ErrTooLarge
		}
		return data, nil
	}
	return nil, errors.New("mimeparse: unknown transfer encoding")
}

// ErrTooLarge means the decoded content exceeded the cap.
var ErrTooLarge = errors.New("mimeparse: content exceeds size limit")
