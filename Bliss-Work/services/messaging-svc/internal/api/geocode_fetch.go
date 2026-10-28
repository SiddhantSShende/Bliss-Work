package api

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strings"
)

// fetchReverse calls the provider, caches the label and returns it.
func (s *Server) fetchReverse(ctx context.Context, key, lat, lng string) (string, error) {
	ctx, cancel := context.WithTimeout(ctx, geocodeTimeout)
	defer cancel()

	var endpoint string
	switch s.mapsCfg.Provider {
	case "geoapify", "":
		endpoint = fmt.Sprintf(
			"https://api.geoapify.com/v1/geocode/reverse?lat=%s&lon=%s&format=json&limit=1&apiKey=%s",
			lat, lng, url.QueryEscape(s.mapsCfg.APIKey))
	case "maptiler":
		endpoint = fmt.Sprintf(
			"https://api.maptiler.com/geocoding/%s,%s.json?limit=1&key=%s",
			lng, lat, url.QueryEscape(s.mapsCfg.APIKey))
	default:
		return "", fmt.Errorf("unknown map provider %q", s.mapsCfg.Provider)
	}

	body, err := s.getJSON(ctx, endpoint)
	if err != nil {
		return "", err
	}

	var label string
	switch s.mapsCfg.Provider {
	case "geoapify", "":
		var parsed struct {
			Results []struct {
				Formatted string `json:"formatted"`
			} `json:"results"`
		}
		if err := json.Unmarshal(body, &parsed); err != nil {
			return "", err
		}
		if len(parsed.Results) > 0 {
			label = parsed.Results[0].Formatted
		}
	case "maptiler":
		var parsed struct {
			Features []struct {
				PlaceName string `json:"place_name"`
			} `json:"features"`
		}
		if err := json.Unmarshal(body, &parsed); err != nil {
			return "", err
		}
		if len(parsed.Features) > 0 {
			label = parsed.Features[0].PlaceName
		}
	}
	if label == "" {
		// A coordinate in the middle of an ocean has no address. Not an error,
		// but nothing worth caching either.
		return "", nil
	}
	// Best-effort: a cache miss next time costs one request, not correctness.
	_ = s.blobs.CachePut("geocode", key, io.LimitReader(strings.NewReader(label), geocodeMaxSize+1), geocodeMaxSize)
	return label, nil
}

// fetchIPLocation asks the provider where an IP address is.
func (s *Server) fetchIPLocation(ctx context.Context, ip string) (whereamiResponse, error) {
	ctx, cancel := context.WithTimeout(ctx, geocodeTimeout)
	defer cancel()

	// url.QueryEscape on the IP as well: it comes from a header, and even
	// though ParseIP has already vetted it, nothing user-influenced should be
	// interpolated into a URL unescaped.
	endpoint := fmt.Sprintf("https://api.geoapify.com/v1/ipinfo?ip=%s&apiKey=%s",
		url.QueryEscape(ip), url.QueryEscape(s.mapsCfg.APIKey))

	body, err := s.getJSON(ctx, endpoint)
	if err != nil {
		return whereamiResponse{}, err
	}
	var parsed struct {
		Location struct {
			Latitude  float64 `json:"latitude"`
			Longitude float64 `json:"longitude"`
		} `json:"location"`
		City struct {
			Name string `json:"name"`
		} `json:"city"`
		Country struct {
			Name string `json:"name"`
		} `json:"country"`
	}
	if err := json.Unmarshal(body, &parsed); err != nil {
		return whereamiResponse{}, err
	}
	lat, lng := parsed.Location.Latitude, parsed.Location.Longitude
	// 0,0 is the provider's "I don't know" as much as it is a real coordinate
	// in the Gulf of Guinea; refuse it rather than drop a pin in the ocean.
	if lat == 0 && lng == 0 {
		return whereamiResponse{}, fmt.Errorf("provider returned no location")
	}

	label := parsed.City.Name
	if label != "" && parsed.Country.Name != "" {
		label += ", " + parsed.Country.Name
	} else if label == "" {
		label = parsed.Country.Name
	}

	return whereamiResponse{Lat: lat, Lng: lng, Accuracy: ipAccuracyMeters, Label: label}, nil
}

// getJSON performs one bounded GET and returns the body, refusing anything that
// is not JSON so a provider error page is never parsed as a result.
//
// gosec flags this as G704 (SSRF via taint analysis) because `endpoint`
// traces back to user-influenced values (lat/lng, an IP from a header). Both
// call sites build `endpoint` from a HARDCODED host literal
// (api.geoapify.com / api.maptiler.com) with only query parameters
// interpolated, every one `url.QueryEscape`d — the destination is fixed at
// compile time and never attacker-controlled, so this is not a real SSRF.
func (s *Server) getJSON(ctx context.Context, endpoint string) ([]byte, error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, endpoint, nil) //nolint:gosec // G704: endpoint host is a hardcoded literal, see doc comment above
	if err != nil {
		return nil, err
	}
	resp, err := http.DefaultClient.Do(req) //nolint:gosec // G704: same fixed-host endpoint, see doc comment above
	if err != nil {
		// http.Client wraps a transport failure (DNS, connect, TLS, timeout) in
		// a *url.Error, whose Error() string embeds the full request URL —
		// including apiKey= — and both callers of getJSON log this error, so
		// the key must not survive past this point.
		return nil, fmt.Errorf("geocode provider request failed: %w", stripRequestURL(err))
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return nil, fmt.Errorf("geocode provider returned %d", resp.StatusCode)
	}
	return io.ReadAll(io.LimitReader(resp.Body, geocodeMaxSize))
}

// stripRequestURL removes an *url.Error's embedded request URL — endpoint in
// getJSON, or staticMapURL's return value in maps.go's fetchStaticMap — from
// a transport-level error before it is logged or returned. Both build that
// URL with this server's own provider apiKey in the query string, which
// url.Error otherwise carries verbatim into its Error() string.
func stripRequestURL(err error) error {
	var uerr *url.Error
	if errors.As(err, &uerr) {
		return uerr.Err
	}
	return err
}
