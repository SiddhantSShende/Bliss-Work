//! Subscription notices (kind -> subject, title, lead, note): the Rust port of `app/templates_billing.py`.
//!
//! Billing is handled by AEIV Global; these mails only report status and point the admin at the subscription
//! page. No prices or plan details are stated (BlissWork does not hold them).
//!
//! The four timestamps the texts can mention are formatted by the caller through PostgreSQL
//! ([`crate::ports::TimeOps::format_when`]) and arrive in [`BillingWhen`] with the legacy defaults applied.
//!
//! STATUS: written without a compiler; never compiled or executed.

use serde_json::Value;

use crate::pyval::{Event, py_str, truthy};
use crate::templates::action_email;

const FALLBACK_ORG: &str = "your organization";

/// The already formatted (or defaulted) dates: `_w(facts.get(k), default)`.
#[derive(Clone, Debug)]
pub struct BillingWhen {
    pub end: String,
    pub trial_end: String,
    pub suspend: String,
    pub delete: String,
}

pub const DEFAULT_END: &str = "the end of the current period";
pub const DEFAULT_TRIAL_END: &str = "the end of the trial";
pub const DEFAULT_SUSPEND: &str = "soon";
pub const DEFAULT_DELETE: &str = "the scheduled date";

/// `(fact key, default)` for each of the four dates, in [`BillingWhen`] field order.
pub const WHEN_FIELDS: [(&str, &str); 4] = [
    ("periodEnd", DEFAULT_END),
    ("trialEndsAt", DEFAULT_TRIAL_END),
    ("suspendAt", DEFAULT_SUSPEND),
    ("deleteAt", DEFAULT_DELETE),
];

fn fact(facts: &Event, key: &str) -> String {
    facts.get(key).map_or_else(|| "None".to_owned(), py_str)
}

/// `(subject, text_body, html_body)`.
pub fn render_billing_notice_email(
    kind: &str,
    org_name: &str,
    facts: &Event,
    whens: &BillingWhen,
    web_origin: &str,
    support_email: &str,
) -> (String, String, String) {
    let org = if org_name.is_empty() {
        FALLBACK_ORG
    } else {
        org_name
    };
    let end = &whens.end;
    let trial_end = &whens.trial_end;
    let suspend = &whens.suspend;
    let delete = &whens.delete;
    let limit: Option<&Value> = facts.get("memberLimit");
    let limit_truthy = limit.is_some_and(truthy);
    let limit_s = limit.map_or_else(String::new, py_str);
    let button = "Open subscription";
    let url = format!("{}/app/settings/billing", web_origin.trim_end_matches('/'));

    let nine = if limit_truthy {
        limit_s.clone()
    } else {
        "9".to_owned()
    };
    let with_members = if limit_truthy {
        format!(" with {limit_s} members")
    } else {
        String::new()
    };
    let seats = match limit {
        Some(v) if !v.is_null() => py_str(v),
        _ => "purchased".to_owned(),
    };

    let (subject, title, lead, note): (String, String, String, String) = match kind {
        "TRIAL_STARTED" => (
            "Your BlissWork trial has started".into(),
            "Your 7-day free trial has started".into(),
            format!("{org} can use BlissWork free for 7 days, with up to {nine} members. The trial ends on {trial_end}."),
            "You can upgrade at any time from the subscription page. Billing is handled by AEIV Global.".into(),
        ),
        "TRIAL_FINAL_DAY" => (
            "Your BlissWork trial ends within 24 hours".into(),
            "Your trial ends within 24 hours".into(),
            format!("The free trial for {org} ends on {trial_end}."),
            "Upgrade now to keep your workspace running without interruption.".into(),
        ),
        "TRIAL_EXPIRED" => (
            "Your BlissWork trial has ended".into(),
            "Your trial has ended".into(),
            format!("The free trial for {org} has ended. Access continues for a short recovery period and the workspace will be suspended on {suspend} unless you upgrade."),
            "Your data is kept until the deletion date shown on the subscription page.".into(),
        ),
        "PAYMENT_SUCCEEDED" => (
            "Your BlissWork payment was received".into(),
            "Payment received".into(),
            format!("Thank you. {org} is active{with_members} until {end}."),
            "Invoices are available from the subscription page (billing history).".into(),
        ),
        "RENEWAL_REMINDER" => (
            "Your BlissWork subscription renews soon".into(),
            "Your subscription renews soon".into(),
            format!("The subscription for {org} is due for renewal on {end}."),
            "No action is needed if payment is set up with AEIV Global. You can review or change it from the subscription page.".into(),
        ),
        "RENEWAL_DUE" => (
            "Your BlissWork subscription renewal is due".into(),
            "Renewal due".into(),
            format!("The paid period for {org} ended on {end} and we have not yet received the renewal. Access continues for a short recovery period; the workspace will be suspended on {suspend} if payment is not received."),
            "If you have just paid, no action is needed: confirmation can take a few minutes.".into(),
        ),
        "PAYMENT_FAILED" => (
            "A BlissWork payment failed".into(),
            "Payment failed".into(),
            format!("The latest payment for {org} did not go through. Please update your payment method with AEIV Global to avoid suspension."),
            "Use Manage on the subscription page to update payment details.".into(),
        ),
        "SUSPENDED" => (
            "Your BlissWork workspace is suspended".into(),
            "Your workspace is suspended".into(),
            format!("{org} has been suspended because the subscription was not renewed. Members cannot access it, and your data will be permanently deleted on {delete} unless the subscription is renewed."),
            "Owners and administrators can still sign in to renew. Renewing restores everything exactly as it was.".into(),
        ),
        "DELETION_WARNING" => (
            "Final warning: your BlissWork data will be deleted".into(),
            "Final warning before deletion".into(),
            format!("{org} will be permanently deleted on {delete} \u{2014} within 24 hours \u{2014} unless the subscription is renewed."),
            "After that the workspace and everything in it cannot be recovered.".into(),
        ),
        "REACTIVATED" => (
            "Your BlissWork subscription is active again".into(),
            "Subscription reactivated".into(),
            format!("The subscription for {org} is active again."),
            "Everything is exactly as you left it.".into(),
        ),
        "CANCELLATION_SCHEDULED" => (
            "Your BlissWork subscription will end".into(),
            "Cancellation scheduled".into(),
            format!("The subscription for {org} will end on {end}. It keeps working until then."),
            "You can renew at any time from the subscription page.".into(),
        ),
        "REFUNDED" => (
            "A BlissWork refund was issued".into(),
            "Refund issued".into(),
            format!("A refund was issued for {org}. Access is unchanged unless you hear otherwise from us."),
            "Details are in billing history on the subscription page.".into(),
        ),
        "OVER_LIMIT" => (
            "Your BlissWork workspace has more members than seats".into(),
            "More members than seats".into(),
            format!("{org} now has more active members than its {seats} seats. Nobody has been removed, but no new members can be invited until you add seats or deactivate members."),
            "Use Upgrade to add seats, or deactivate members from Settings.".into(),
        ),
        // Platform owner only
        "PLATFORM_REFUND" => (
            "[BlissWork] Refund recorded".into(),
            "Refund recorded".into(),
            format!("AEIV reported a refund for {org}. No state was changed automatically; a human decides."),
            "See the billing_events inbox.".into(),
        ),
        "PLATFORM_CONFLICT" => (
            "[BlissWork] Billing conflict \u{2014} possible double charge".into(),
            "Subscription conflict".into(),
            format!(
                "AEIV announced a second live subscription for {org}. The stored entitlement was not changed. Stored: {}; incoming: {}.",
                fact(facts, "storedSubscription"),
                fact(facts, "incomingSubscription")
            ),
            "Check whether the customer was charged twice.".into(),
        ),
        "PLATFORM_ORPHAN" => (
            "[BlissWork] AEIV event for an unknown organization".into(),
            "Unknown organization".into(),
            format!(
                "AEIV sent an event for organization reference {} which does not exist here.",
                fact(facts, "reference")
            ),
            "Check the AEIV configuration and the billing_events inbox.".into(),
        ),
        _ => (
            "BlissWork subscription update".into(),
            "Subscription update".into(),
            format!("There is an update to the subscription for {org}."),
            String::new(),
        ),
    };
    let (text, html) = action_email(&title, &lead, button, &url, &note, support_email);
    (subject, text, html)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn whens() -> BillingWhen {
        BillingWhen {
            end: "1 December 2026 at 00:00 UTC".into(),
            trial_end: "8 November 2026 at 00:00 UTC".into(),
            suspend: DEFAULT_SUSPEND.into(),
            delete: DEFAULT_DELETE.into(),
        }
    }

    fn facts(v: Value) -> Event {
        v.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn trial_started_says_seven_days_and_the_end_date() {
        let (subject, text, _) = render_billing_notice_email(
            "TRIAL_STARTED",
            "Acme",
            &facts(json!({"memberLimit": 9})),
            &whens(),
            "https://app/",
            "s@x.co",
        );
        assert_eq!(subject, "Your BlissWork trial has started");
        assert!(text.contains(
            "7 days, with up to 9 members. The trial ends on 8 November 2026 at 00:00 UTC."
        ));
        assert!(text.contains("https://app/app/settings/billing"));
    }

    #[test]
    fn unknown_kind_and_missing_org_fall_back() {
        let (subject, text, _) = render_billing_notice_email(
            "WAT",
            "",
            &facts(json!({})),
            &whens(),
            "https://app",
            "s@x.co",
        );
        assert_eq!(subject, "BlissWork subscription update");
        assert!(text.contains("There is an update to the subscription for your organization."));
    }

    #[test]
    fn platform_conflict_prints_python_none_for_missing_facts() {
        let (_, text, _) = render_billing_notice_email(
            "PLATFORM_CONFLICT",
            "Acme",
            &facts(json!({"storedSubscription": "s1"})),
            &whens(),
            "https://app",
            "s@x.co",
        );
        assert!(text.contains("Stored: s1; incoming: None."));
    }

    #[test]
    fn no_email_ever_states_a_price() {
        for k in [
            "TRIAL_STARTED",
            "PAYMENT_SUCCEEDED",
            "RENEWAL_DUE",
            "OVER_LIMIT",
            "REFUNDED",
        ] {
            let (_, text, _) = render_billing_notice_email(
                k,
                "Acme",
                &facts(json!({"memberLimit": 5})),
                &whens(),
                "https://app",
                "s@x.co",
            );
            assert!(!text.contains('$') && !text.contains('\u{20b9}'), "{k}");
        }
    }
}
