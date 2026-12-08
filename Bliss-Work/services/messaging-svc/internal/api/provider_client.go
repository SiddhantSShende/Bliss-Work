package api

import "net/http"

// providerHTTPClient is the client for the third-party map and geocode
// providers (maps.go, geocode_fetch.go). Both put this server's provider apiKey
// in the request's query string. net/http's default policy follows a redirect to
// any host, and a Location that repeats the query string would carry the key
// there; nothing in the default policy stops that.
//
// The providers' hosts are hardcoded literals, so a cross-host redirect is not
// something a healthy provider sends. This refuses it (and a scheme change, e.g.
// https -> http) and hands the 3xx response back to the caller, whose existing
// "provider returned %d" branch reports it. Same-host redirects are followed as
// before, up to the same 10-hop limit net/http applies by default.
//
// There is deliberately no Client.Timeout: every caller already bounds the call
// with a context deadline (staticMapTimeout, geocodeTimeout).
var providerHTTPClient = &http.Client{CheckRedirect: providerCheckRedirect}

func providerCheckRedirect(req *http.Request, via []*http.Request) error {
	if len(via) >= 10 {
		return http.ErrUseLastResponse
	}
	first := via[0].URL
	if req.URL.Host != first.Host || req.URL.Scheme != first.Scheme {
		return http.ErrUseLastResponse
	}
	return nil
}
