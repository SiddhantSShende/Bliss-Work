package service

import (
	"crypto/sha256"
	"encoding/base64"
)

func oauthChallenge(verifier string) string {
	h := sha256.Sum256([]byte(verifier))
	return base64.RawURLEncoding.EncodeToString(h[:])
}
