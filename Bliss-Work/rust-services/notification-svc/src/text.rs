//! What the bell says: notification text builders, ported from `internal/consumer/*.go`.
//!
//! STATUS: written without a compiler; never compiled or executed.

use crate::events::{
    BillingNoticeEvent, CallLifecycle, KIND_CALL_ADDED, KIND_CALL_MISSED, KIND_MEETING_CANCELLED,
    KIND_MEETING_INVITE, KIND_MEETING_SCHEDULED, KIND_MEETING_STARTED, KIND_MEETING_UPDATED,
    KIND_ORG_DELETE_CANCELLED, KIND_ORG_DELETE_EXPIRING, KIND_ORG_DELETE_REQUESTED, OrgDeleteEvent,
    TYPE_CALL_ENDED, TYPE_CALL_MISSED, TYPE_CALL_RING, TYPE_CALL_SCHEDULED, TYPE_CALL_STARTED,
    TYPE_ORG_DELETE_CANCELLED, TYPE_ORG_DELETE_EXPIRING,
};
use crate::rfc3339;

/// Postgres `text` and `jsonb` cannot hold U+0000 (Go also replaces invalid UTF-8, which a Rust `String`
/// cannot contain).
pub fn sanitize_text(s: &str) -> String {
    if s.contains('\0') {
        s.replace('\0', "")
    } else {
        s.to_owned()
    }
}

pub fn task_assigned_text(sender: &str, title: &str) -> String {
    let sender = if sender.is_empty() { "Someone" } else { sender };
    if title.is_empty() {
        format!("New task from {sender}")
    } else {
        format!("New task from {sender}: {title}")
    }
}

pub fn channel_added_text(actor: &str, channel: &str) -> String {
    if !actor.is_empty() && !channel.is_empty() {
        return format!("{actor} added you to the channel {channel}");
    }
    if !actor.is_empty() {
        return format!("{actor} added you to a channel");
    }
    if channel.is_empty() {
        return "You were added to a channel".to_owned();
    }
    format!("You were added to #{channel}")
}

pub fn channel_renamed_text(actor: &str, old: &str, new: &str) -> String {
    let actor = if actor.is_empty() { "A member" } else { actor };
    format!("{actor} renamed \"{old}\" to \"{new}\"")
}

pub fn channel_created_text(actor: &str, channel: &str) -> String {
    let actor = if actor.is_empty() { "Someone" } else { actor };
    if channel.is_empty() {
        format!("{actor} added you to a new channel")
    } else {
        format!("{actor} added you to the new channel {channel}")
    }
}

pub fn message_preview(body: &str) -> String {
    let body = sanitize_text(body);
    let body = body.split('\u{1f}').next().unwrap_or("");
    let body = body.trim();
    if body.is_empty() {
        return "Sent an attachment".to_owned();
    }
    let runes: Vec<char> = body.chars().collect();
    if runes.len() > 140 {
        let mut out: String = runes[..139].iter().collect();
        out.push('…');
        return out;
    }
    body.to_owned()
}

pub fn message_text(sender: &str, body: &str) -> String {
    if sender.is_empty() {
        format!("New message: {}", message_preview(body))
    } else {
        format!("{sender}: {}", message_preview(body))
    }
}

pub fn channel_message_text(sender: &str, channel: &str, body: &str) -> String {
    let channel = if channel.is_empty() {
        "a channel".to_owned()
    } else {
        format!("#{channel}")
    };
    if sender.is_empty() {
        format!("New message in {channel}: {}", message_preview(body))
    } else {
        format!("{sender} in {channel}: {}", message_preview(body))
    }
}

fn call_event_text(what: &str, title: &str, scheduled_at: &str) -> String {
    let title = if title.is_empty() { "Meeting" } else { title };
    if scheduled_at.is_empty() {
        format!("{what}: {title}")
    } else {
        format!("{what}: {title} · {scheduled_at}")
    }
}

fn call_notification_text(title: &str, scheduled_at: &str) -> String {
    let title = if title.is_empty() { "Meeting" } else { title };
    if scheduled_at.is_empty() {
        format!("Meeting invitation: {title}")
    } else {
        format!("Meeting scheduled: {title} · {scheduled_at}")
    }
}

fn conference_added_text(actor: &str) -> String {
    if actor.is_empty() {
        "You were added to a conference call".to_owned()
    } else {
        format!("{actor} added you to a conference call")
    }
}

fn adhoc_ring_text(actor: &str, participants: i64) -> String {
    if participants != 2 {
        return conference_added_text(actor);
    }
    if actor.is_empty() {
        "You have an incoming call".to_owned()
    } else {
        format!("{actor} is calling you")
    }
}

fn missed_call_text(inviter: &str) -> String {
    if inviter.is_empty() {
        "You missed a call".to_owned()
    } else {
        format!("You missed a call from {inviter}")
    }
}

/// `callNotice`: (kind, text, links_call); an empty kind means "say nothing".
pub fn call_notice(ev: &CallLifecycle) -> (&'static str, String, bool) {
    match ev.type_.as_str() {
        TYPE_CALL_SCHEDULED => {
            if ev.change == "updated" {
                (
                    KIND_MEETING_UPDATED,
                    call_event_text("Meeting updated", &ev.title, &ev.scheduled_at),
                    true,
                )
            } else {
                (
                    KIND_MEETING_SCHEDULED,
                    call_notification_text(&ev.title, &ev.scheduled_at),
                    true,
                )
            }
        }
        TYPE_CALL_RING => {
            if ev.kind == "DIRECT" && ev.scheduled_at.is_empty() {
                (
                    KIND_CALL_ADDED,
                    adhoc_ring_text(&ev.actor_name, ev.participant_count),
                    true,
                )
            } else {
                (
                    KIND_MEETING_INVITE,
                    call_notification_text(&ev.title, &ev.scheduled_at),
                    true,
                )
            }
        }
        TYPE_CALL_STARTED => {
            if ev.status != "LIVE" {
                return ("", String::new(), false);
            }
            (
                KIND_MEETING_STARTED,
                call_event_text("Meeting started", &ev.title, ""),
                true,
            )
        }
        TYPE_CALL_ENDED => {
            if ev.status != "CANCELLED" {
                return ("", String::new(), false);
            }
            (
                KIND_MEETING_CANCELLED,
                call_event_text("Meeting cancelled", &ev.title, &ev.scheduled_at),
                false,
            )
        }
        TYPE_CALL_MISSED => (KIND_CALL_MISSED, missed_call_text(&ev.actor_name), false),
        _ => ("", String::new(), false),
    }
}

/// `fmtWhen`: `2 January 2006` of an RFC 3339 instant, or the fallback when it does not parse.
fn fmt_when(iso: &str, fallback: &str) -> String {
    rfc3339::parse(iso).map_or_else(|| fallback.to_owned(), |p| rfc3339::format_day(p.unix))
}

pub fn billing_notice_text(ev: &BillingNoticeEvent) -> String {
    let org = if ev.org_name.is_empty() {
        "Your organization"
    } else {
        ev.org_name.as_str()
    };
    let end = fmt_when(&ev.period_end, "the end of the period");
    let trial = fmt_when(&ev.trial_ends_at, "the end of the trial");
    let suspend = fmt_when(&ev.suspend_at, "soon");
    let del = fmt_when(&ev.delete_at, "the scheduled date");
    match ev.kind.as_str() {
        "TRIAL_STARTED" => format!("Your 7-day free trial has started. {org} can use BlissWork free until {trial}."),
        "TRIAL_FINAL_DAY" => format!("Your trial ends within 24 hours ({trial}). Upgrade in Settings → Subscription to keep going."),
        "TRIAL_EXPIRED" => format!("Your trial has ended. {org} will be suspended on {suspend} unless you upgrade."),
        "PAYMENT_SUCCEEDED" => {
            if ev.renewal {
                format!("Renewal payment received. {org} is active until {end}.")
            } else {
                format!("Payment received. {org} is active until {end}.")
            }
        }
        "RENEWAL_REMINDER" => format!("Your subscription renews on {end}."),
        "RENEWAL_DUE" => format!("Your renewal is due. {org} will be suspended on {suspend} if payment is not received."),
        "PAYMENT_FAILED" => "A payment failed. Update your payment method in Settings → Subscription to avoid suspension.".to_owned(),
        "SUSPENDED" => format!("{org} is suspended. Renew in Settings → Subscription; your data will be deleted on {del} otherwise."),
        "DELETION_WARNING" => format!("Final warning: {org} will be permanently deleted on {del} unless the subscription is renewed."),
        "REACTIVATED" => format!("The subscription for {org} is active again."),
        "CANCELLATION_SCHEDULED" => format!("Your subscription will end on {end}. It keeps working until then."),
        "REFUNDED" => "A refund was issued. Details are in billing history.".to_owned(),
        "OVER_LIMIT" => "You have more active members than seats. No new members can be invited until you add seats or deactivate members.".to_owned(),
        _ => "There is an update to your subscription.".to_owned(),
    }
}

pub fn org_delete_text(ev: &OrgDeleteEvent, ownerless: bool) -> (&'static str, String) {
    let name = if ev.org_name.is_empty() {
        "Your organization"
    } else {
        ev.org_name.as_str()
    };
    let when = rfc3339::parse(&ev.purge_after).map_or_else(
        || "the end of the grace period".to_owned(),
        |p| rfc3339::format_day_time(p.unix),
    );
    match ev.type_.as_str() {
        TYPE_ORG_DELETE_CANCELLED => (
            KIND_ORG_DELETE_CANCELLED,
            format!("The deletion of {name} was cancelled. Nothing will be deleted."),
        ),
        TYPE_ORG_DELETE_EXPIRING => {
            if ownerless {
                (
                    KIND_ORG_DELETE_EXPIRING,
                    format!(
                        "{name} is scheduled for permanent deletion on {when} and has no owner on record. Contact support if this is unexpected."
                    ),
                )
            } else {
                (
                    KIND_ORG_DELETE_EXPIRING,
                    format!(
                        "{name} will be permanently deleted on {when} — less than 48 hours from now. Cancel it in Settings → Organization to keep it."
                    ),
                )
            }
        }
        _ => {
            if ownerless {
                (
                    KIND_ORG_DELETE_REQUESTED,
                    format!("{name} is scheduled for permanent deletion on {when}."),
                )
            } else {
                (
                    KIND_ORG_DELETE_REQUESTED,
                    format!(
                        "{name} will be permanently deleted on {when} unless you cancel it in Settings → Organization."
                    ),
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_cuts_at_unit_separator_trims_and_truncates_by_characters() {
        assert_eq!(message_preview("  hi \u{1f}hidden"), "hi");
        assert_eq!(message_preview("   "), "Sent an attachment");
        assert_eq!(message_preview("a\0b"), "ab");
        let long = "é".repeat(200);
        let p = message_preview(&long);
        assert_eq!(p.chars().count(), 140);
        assert!(p.ends_with('…'));
        assert_eq!(message_preview(&"x".repeat(140)).chars().count(), 140);
    }

    #[test]
    fn texts_match_the_legacy_wording() {
        assert_eq!(task_assigned_text("", ""), "New task from Someone");
        assert_eq!(task_assigned_text("ann", "Ship"), "New task from ann: Ship");
        assert_eq!(channel_added_text("", ""), "You were added to a channel");
        assert_eq!(channel_added_text("", "ops"), "You were added to #ops");
        assert_eq!(
            channel_message_text("", "", "hi"),
            "New message in a channel: hi"
        );
        assert_eq!(channel_message_text("bo", "ops", "hi"), "bo in #ops: hi");
        assert_eq!(message_text("", "hi"), "New message: hi");
        assert_eq!(
            channel_renamed_text("", "a", "b"),
            "A member renamed \"a\" to \"b\""
        );
    }

    #[test]
    fn call_notices_follow_the_legacy_table() {
        let mut ev = CallLifecycle {
            type_: TYPE_CALL_RING.to_owned(),
            kind: "DIRECT".to_owned(),
            actor_name: "Ann".to_owned(),
            participant_count: 2,
            ..Default::default()
        };
        assert_eq!(
            call_notice(&ev),
            (KIND_CALL_ADDED, "Ann is calling you".to_owned(), true)
        );
        ev.participant_count = 0;
        assert_eq!(call_notice(&ev).1, "Ann added you to a conference call");
        ev.type_ = TYPE_CALL_STARTED.to_owned();
        assert_eq!(call_notice(&ev).0, "");
        ev.type_ = TYPE_CALL_ENDED.to_owned();
        ev.status = "CANCELLED".to_owned();
        ev.title = "Standup".to_owned();
        assert_eq!(
            call_notice(&ev),
            (
                KIND_MEETING_CANCELLED,
                "Meeting cancelled: Standup".to_owned(),
                false
            )
        );
        ev.type_ = TYPE_CALL_MISSED.to_owned();
        assert_eq!(
            call_notice(&ev),
            (
                KIND_CALL_MISSED,
                "You missed a call from Ann".to_owned(),
                false
            )
        );
    }

    #[test]
    fn billing_and_deletion_texts_format_dates_in_utc() {
        let ev = BillingNoticeEvent {
            kind: "RENEWAL_REMINDER".to_owned(),
            period_end: "2026-12-01T00:00:00Z".to_owned(),
            ..Default::default()
        };
        assert_eq!(
            billing_notice_text(&ev),
            "Your subscription renews on 1 December 2026."
        );
        let ev = BillingNoticeEvent {
            kind: "TRIAL_STARTED".to_owned(),
            trial_ends_at: "bad".to_owned(),
            ..Default::default()
        };
        assert!(billing_notice_text(&ev).ends_with("until the end of the trial."));
        let ev = OrgDeleteEvent {
            type_: TYPE_ORG_DELETE_CANCELLED.to_owned(),
            ..Default::default()
        };
        assert_eq!(
            org_delete_text(&ev, false).1,
            "The deletion of Your organization was cancelled. Nothing will be deleted."
        );
    }
}
