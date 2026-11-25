package entitle

import "testing"

// External mail is paid-only: the plan is derived from the BILLING entitlement,
// never from the retired orgs.plan field.
func TestPlanFromEntitlement(t *testing.T) {
	cases := []struct {
		name string
		in   OrgEntitlement
		want string
	}{
		{"paid with access", OrgEntitlement{Plan: "free", SubscriptionType: "PAID", Access: true}, "enterprise"},
		{"complimentary with access", OrgEntitlement{Plan: "free", SubscriptionType: "COMPLIMENTARY", Access: true}, "enterprise"},
		{"lower case type", OrgEntitlement{Plan: "free", SubscriptionType: "paid", Access: true}, "enterprise"},
		{"trial", OrgEntitlement{Plan: "enterprise", SubscriptionType: "TRIAL", Access: true}, "free"},
		{"paid but no access", OrgEntitlement{Plan: "enterprise", SubscriptionType: "PAID", Access: false}, "free"},
		{"paid but suspended", OrgEntitlement{Plan: "enterprise", SubscriptionType: "PAID", Access: true, Suspended: true}, "free"},
		{"unknown type", OrgEntitlement{Plan: "enterprise", SubscriptionType: "OTHER", Access: true}, "free"},
		{"old auth-svc keeps the legacy plan field", OrgEntitlement{Plan: "enterprise"}, "enterprise"},
		{"old auth-svc free", OrgEntitlement{Plan: "free"}, "free"},
	}
	for _, c := range cases {
		if got := PlanFromEntitlement(c.in); got != c.want {
			t.Errorf("%s: got %q want %q", c.name, got, c.want)
		}
	}
}

// With no free provider, even Outlook needs the paid plan.
func TestNoFreeProvidersMeansEveryProviderNeedsPaid(t *testing.T) {
	c := &Checker{FreeProviders: []string{}}
	for _, p := range []string{"microsoft", "gmail", "imap"} {
		if c.isFree(p) {
			t.Errorf("%s must not be free when FreeProviders is empty", p)
		}
	}
	if !(&Checker{}).isFree("microsoft") {
		t.Error("nil FreeProviders keeps the documented default (microsoft)")
	}
}
