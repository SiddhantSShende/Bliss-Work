package entitle

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strings"
	"time"
)

// ErrOrgGone means auth-svc does not know the org (deleted).
var ErrOrgGone = errors.New("org not found")

// AuthClient reads an org's entitlement from auth-svc's internal API
// (GET /internal/v1/orgs/{id}/entitlement, X-Internal-Token).
type AuthClient struct {
	BaseURL string
	Token   string
	HTTP    *http.Client
}

// Configured reports whether the client can be used.
func (c *AuthClient) Configured() bool { return c != nil && c.BaseURL != "" && c.Token != "" }

// OrgEntitlement is auth-svc's answer.
type OrgEntitlement struct {
	Plan      string `json:"plan"`
	Suspended bool   `json:"suspended"`
	// SubscriptionType is auth-svc's billing entitlement (TRIAL | PAID |
	// COMPLIMENTARY) and Access whether the org may use the product right now.
	// Empty/false from an auth-svc that predates these fields.
	SubscriptionType string `json:"subscriptionType"`
	Access           bool   `json:"access"`
}

// PlanFromEntitlement is the plan the external-mail rules are evaluated against.
//
// External mail is a PAID feature: an org has it only while its billing
// entitlement is PAID or COMPLIMENTARY, grants access, and is not suspended.
// auth-svc's `plan` field (orgs.plan) is retired and stays "free" for every org
// under the AEIV billing model, so it must not decide this. An auth-svc that
// predates subscriptionType leaves it empty; that falls back to the legacy field.
// Anything not clearly paid is "free" (fail closed).
func PlanFromEntitlement(e OrgEntitlement) string {
	t := strings.ToUpper(strings.TrimSpace(e.SubscriptionType))
	if t == "" {
		return e.Plan
	}
	if (t == "PAID" || t == "COMPLIMENTARY") && e.Access && !e.Suspended {
		return "enterprise"
	}
	return "free"
}

// Get fetches the entitlement of one org.
func (c *AuthClient) Get(ctx context.Context, orgID string) (OrgEntitlement, error) {
	var out OrgEntitlement
	hc := c.HTTP
	if hc == nil {
		hc = &http.Client{Timeout: 5 * time.Second}
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodGet,
		strings.TrimRight(c.BaseURL, "/")+"/internal/v1/orgs/"+url.PathEscape(orgID)+"/entitlement", nil)
	if err != nil {
		return out, err
	}
	req.Header.Set("X-Internal-Token", c.Token)
	resp, err := hc.Do(req)
	if err != nil {
		return out, fmt.Errorf("auth-svc: %w", err)
	}
	defer resp.Body.Close()
	body, _ := io.ReadAll(io.LimitReader(resp.Body, 64<<10))
	switch resp.StatusCode {
	case http.StatusOK:
	case http.StatusNotFound:
		return out, ErrOrgGone
	default:
		return out, fmt.Errorf("auth-svc: http %d", resp.StatusCode)
	}
	if err := json.Unmarshal(body, &out); err != nil || out.Plan == "" {
		return OrgEntitlement{}, errors.New("auth-svc: malformed entitlement reply")
	}
	return out, nil
}
