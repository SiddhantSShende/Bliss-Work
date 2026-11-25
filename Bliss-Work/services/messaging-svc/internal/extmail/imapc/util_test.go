package imapc

import (
	"bytes"
	"strings"
	"time"
)

func timeZero() time.Time { return time.Time{} }

func contains(b []byte, s string) bool { return bytes.Contains(b, []byte(s)) }

func containsAny(s string, subs ...string) bool {
	for _, x := range subs {
		if strings.Contains(s, x) {
			return true
		}
	}
	return false
}
