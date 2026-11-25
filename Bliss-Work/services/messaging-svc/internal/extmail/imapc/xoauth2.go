// Derived from Aerion internal/imap/xoauth2.go (Apache-2.0, see ../NOTICE.md).
// MODIFIED for BlissWork: username and token are rejected if they contain
// control bytes. XOAUTH2 uses 0x01 as its field separator, so an unvalidated
// value containing it would let the caller forge the other fields.

package imapc

import (
	"errors"
	"strings"
)

// ErrBadCredential is returned for a username/token that cannot be framed safely.
var ErrBadCredential = errors.New("credential contains control characters")

// XOAuth2 implements the XOAUTH2 SASL mechanism (Gmail and Exchange Online).
type XOAuth2 struct {
	Username string
	Token    string
	sent     bool
}

// NewXOAuth2 validates and builds the client.
func NewXOAuth2(username, token string) (*XOAuth2, error) {
	if username == "" || token == "" ||
		strings.ContainsAny(username, "\x00\x01\r\n") || strings.ContainsAny(token, "\x00\x01\r\n") {
		return nil, ErrBadCredential
	}
	return &XOAuth2{Username: username, Token: token}, nil
}

// Start implements sasl.Client.
func (c *XOAuth2) Start() (mech string, ir []byte, err error) {
	return "XOAUTH2", []byte("user=" + c.Username + "\x01auth=Bearer " + c.Token + "\x01\x01"), nil
}

// Next implements sasl.Client. A challenge after the initial response is the
// provider's JSON error blob; the protocol requires an empty reply, after which
// the server returns the NO that surfaces as the authentication failure.
func (c *XOAuth2) Next(challenge []byte) ([]byte, error) {
	return []byte{}, nil
}
