package api

import (
	"crypto/sha256"
	"encoding/hex"
	"fmt"
	"io"
	"net"
	"net/http"
	"strconv"
	"time"

	"golang.org/x/sync/singleflight"

	mw "github.com/task-board/messaging-svc/internal/middleware"
)

// ─────────────────────────────────────────────────────────────────────────────
// Naming and finding a shared location.
//
// Two endpoints, both siblings of staticMap and built on the same three rules:
// the provider is called from the SERVER (so the API key stays off the client
// and the user's IP never reaches the provider), the answer is cached by a
// rounded key (so a whole org sharing one pin costs one upstream call), and
// EVERY failure is a 204 rather than a 5xx, because both features are garnish
// on something that already works.
//
//   GET /maps/reverse?lat&lng  → {"label": "12 Rue Foo, Paris"} | 204
//   GET /maps/whereami         → {"lat":…, "lng":…, "accuracy":…, "label":…} | 204
//
// ── Why reverse geocoding exists ─────────────────────────────────────────────
// LocationEnvelope has always had a `label`, and both the bubble and the Apple
// Maps deep link render it — but nothing ever SET it, so every shared location
// read "Shared location" and the Maps link carried no place name. On Apple
// platforms that is the entire difference between a tagged pin and a bare
// coordinate.
//
// ── Why whereami exists ──────────────────────────────────────────────────────
// Chromium's navigator.geolocation needs a network location provider, and
// Electron ships without the Google API key that one requires. macOS and
// Windows have OS-level providers to fall back on; a Linux desktop has neither,
// so getCurrentPosition simply fails there. A coarse IP fix is a far better
// answer than "Couldn't determine your location" — as long as it is HONEST
// about being coarse, which is what the large `accuracy` is for.
//
// The upstream calls (fetchReverse/fetchIPLocation/getJSON) live in
// geocode_fetch.go.
// ─────────────────────────────────────────────────────────────────────────────

const (
	geocodeTimeout = 5 * time.Second
	geocodeMaxSize = 64 << 10 // a formatted address is a few hundred bytes
	// City-level is the best an IP lookup can honestly claim. The client sends
	// this as the envelope's accuracy so the bubble renders "±25 km" rather
	// than implying GPS precision.
	ipAccuracyMeters = 25000
)

// geoFlight collapses concurrent misses for the same key into one upstream call.
var geoFlight singleflight.Group

// reverseGeocode names a coordinate, or answers 204 when it cannot.
func (s *Server) reverseGeocode(w http.ResponseWriter, r *http.Request) {
	if s.mapsCfg.APIKey == "" {
		w.WriteHeader(http.StatusNoContent)
		return
	}

	// Same SSRF boundary as staticMap: only re-formatted numbers reach the
	// upstream URL, never a user-supplied string.
	lat, ok := parseCoord(r.URL.Query().Get("lat"), 90)
	if !ok {
		writeErrR(w, r, http.StatusBadRequest, "lat must be between -90 and 90")
		return
	}
	lng, ok := parseCoord(r.URL.Query().Get("lng"), 180)
	if !ok {
		writeErrR(w, r, http.StatusBadRequest, "lng must be between -180 and 180")
		return
	}

	// 4 decimals (~11 m) rather than the tile cache's 5: a street address does
	// not change over a metre, and the coarser key means more shared hits.
	latS := strconv.FormatFloat(lat, 'f', 4, 64)
	lngS := strconv.FormatFloat(lng, 'f', 4, 64)
	sum := sha256.Sum256(fmt.Appendf(nil, "rev|%s|%s|%s", s.mapsCfg.Provider, latS, lngS))
	key := hex.EncodeToString(sum[:])

	if label, ok := s.cachedLabel(key); ok {
		writeLabel(w, label)
		return
	}

	v, err, _ := geoFlight.Do(key, func() (any, error) {
		return s.fetchReverse(r.Context(), key, latS, lngS)
	})
	if err != nil {
		s.log.Warn("reverse geocode unavailable", "err", err,
			"request_id", mw.RequestIDFromContext(r.Context()))
		w.WriteHeader(http.StatusNoContent)
		return
	}
	label, _ := v.(string)
	if label == "" {
		w.WriteHeader(http.StatusNoContent)
		return
	}
	writeLabel(w, label)
}

type whereamiResponse struct {
	Lat      float64 `json:"lat"`
	Lng      float64 `json:"lng"`
	Accuracy int     `json:"accuracy"`
	Label    string  `json:"label,omitempty"`
}

// whereami resolves the CALLER's approximate position from their IP address.
//
// The lookup is keyed on the caller's own IP, so unlike the other two endpoints
// its result is per-user and deliberately NOT shared across an org.
func (s *Server) whereami(w http.ResponseWriter, r *http.Request) {
	// Only Geoapify offers IP geolocation; MapTiler has no equivalent, and an
	// unconfigured deployment has nothing at all.
	if s.mapsCfg.APIKey == "" || (s.mapsCfg.Provider != "geoapify" && s.mapsCfg.Provider != "") {
		w.WriteHeader(http.StatusNoContent)
		return
	}

	ip := mw.ClientIP(r)
	// A private or loopback peer means we are behind an unexpected hop, or this
	// is a dev machine. Either way the provider would answer about our own data
	// centre, which is worse than answering nothing.
	if parsed := net.ParseIP(ip); parsed == nil || !parsed.IsGlobalUnicast() || parsed.IsPrivate() {
		w.WriteHeader(http.StatusNoContent)
		return
	}

	sum := sha256.Sum256([]byte("ip|" + ip))
	key := hex.EncodeToString(sum[:])

	v, err, _ := geoFlight.Do(key, func() (any, error) {
		return s.fetchIPLocation(r.Context(), ip)
	})
	if err != nil {
		s.log.Warn("ip location unavailable", "err", err,
			"request_id", mw.RequestIDFromContext(r.Context()))
		w.WriteHeader(http.StatusNoContent)
		return
	}
	out, ok := v.(whereamiResponse)
	if !ok {
		w.WriteHeader(http.StatusNoContent)
		return
	}
	// Private: this is one user's location, not a shared tile.
	w.Header().Set("Cache-Control", "private, no-store")
	writeJSON(w, http.StatusOK, out)
}

// ── helpers ──────────────────────────────────────────────────────────────────

func writeLabel(w http.ResponseWriter, label string) {
	w.Header().Set("Cache-Control", "public, max-age=86400")
	writeJSON(w, http.StatusOK, map[string]string{"label": label})
}

// cachedLabel reads a previously resolved label out of the blob cache.
func (s *Server) cachedLabel(key string) (string, bool) {
	f, err := s.blobs.CacheGet("geocode", key)
	if err != nil {
		return "", false
	}
	defer f.Close()
	b, err := io.ReadAll(io.LimitReader(f, geocodeMaxSize))
	if err != nil || len(b) == 0 {
		return "", false
	}
	return string(b), true
}
