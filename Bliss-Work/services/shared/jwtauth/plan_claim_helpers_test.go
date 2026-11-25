package jwtauth

import "github.com/lestrrat-go/jwx/v2/jws"

func jwtHeaderKID(kid string) jws.WithKeySuboption {
	h := jws.NewHeaders()
	_ = h.Set(jws.KeyIDKey, kid)
	return jws.WithProtectedHeaders(h)
}
