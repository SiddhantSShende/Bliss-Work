package httpapi

import (
	"strings"
	"testing"
)

func TestParseRegisterDevice(t *testing.T) {
	tok := strings.Repeat("a", 60)
	ok := `{"deviceId":"device-12345","token":"` + tok + `","platform":"Android","appVersion":"0.1.0"}`
	got, err := parseRegisterDevice(strings.NewReader(ok))
	if err != nil {
		t.Fatalf("valid registration rejected: %v", err)
	}
	if got.Platform != "android" || got.Token != tok || got.DeviceID != "device-12345" {
		t.Fatalf("parsed = %+v (platform must be normalised to lower case)", got)
	}

	bad := map[string]string{
		"not json":         `nope`,
		"empty":            `{}`,
		"short device id":  `{"deviceId":"x","token":"` + tok + `","platform":"android"}`,
		"short token":      `{"deviceId":"device-12345","token":"abc","platform":"android"}`,
		"token has space":  `{"deviceId":"device-12345","token":"` + strings.Repeat("a", 30) + ` ` + strings.Repeat("b", 30) + `","platform":"android"}`,
		"huge token":       `{"deviceId":"device-12345","token":"` + strings.Repeat("a", 5000) + `","platform":"android"}`,
		"unsupported os":   `{"deviceId":"device-12345","token":"` + tok + `","platform":"ios"}`,
		"missing platform": `{"deviceId":"device-12345","token":"` + tok + `"}`,
		"long version":     `{"deviceId":"device-12345","token":"` + tok + `","platform":"android","appVersion":"` + strings.Repeat("1", 100) + `"}`,
	}
	for name, body := range bad {
		if _, err := parseRegisterDevice(strings.NewReader(body)); err == nil {
			t.Errorf("%s: accepted, want a 400", name)
		}
	}
}

func TestRegistrationIgnoresAnyUserOrOrgInTheBody(t *testing.T) {
	// Identity comes from the verified JWT only. A body that tries to name a
	// different user must not be able to carry that through the parser.
	tok := strings.Repeat("a", 60)
	body := `{"deviceId":"device-12345","token":"` + tok + `","platform":"android","userId":"someone-else","orgId":"other-org"}`
	req, err := parseRegisterDevice(strings.NewReader(body))
	if err != nil {
		t.Fatal(err)
	}
	if strings.Contains(strings.ToLower(strings.Join([]string{req.DeviceID, req.Token, req.Platform, req.AppVersion}, "|")), "someone-else") {
		t.Fatal("body userId leaked into the registration")
	}
}
