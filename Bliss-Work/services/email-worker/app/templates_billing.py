"""Subscription notices (kind -> subject, title, lead, note).

Billing is handled by AEIV Global; these emails only report status and point the
admin at the subscription page, from which every action hands over to AEIV. No
prices or plan details are stated here (BlissWork does not hold them)."""
from __future__ import annotations

from .templates import _action_email, _format_when

_FALLBACK = "your organization"


def _w(v: str | None, default: str) -> str:
    return _format_when(v) if v else default


def render_billing_notice_email(*, kind: str, org_name: str, facts: dict, web_origin: str) -> tuple[str, str, str]:
    """Return (subject, text_body, html_body)."""
    org = org_name or _FALLBACK
    end = _w(facts.get("periodEnd"), "the end of the current period")
    trial_end = _w(facts.get("trialEndsAt"), "the end of the trial")
    suspend = _w(facts.get("suspendAt"), "soon")
    delete = _w(facts.get("deleteAt"), "the scheduled date")
    limit = facts.get("memberLimit")
    button, url = "Open subscription", web_origin.rstrip("/") + "/app/settings/billing"

    table: dict[str, tuple[str, str, str, str]] = {
        "TRIAL_STARTED": (
            "Your BlissWork trial has started",
            "Your 7-day free trial has started",
            f"{org} can use BlissWork free for 7 days, with up to {limit or 9} members. The trial ends on {trial_end}.",
            "You can upgrade at any time from the subscription page. Billing is handled by AEIV Global."),
        "TRIAL_FINAL_DAY": (
            "Your BlissWork trial ends within 24 hours",
            "Your trial ends within 24 hours",
            f"The free trial for {org} ends on {trial_end}.",
            "Upgrade now to keep your workspace running without interruption."),
        "TRIAL_EXPIRED": (
            "Your BlissWork trial has ended",
            "Your trial has ended",
            f"The free trial for {org} has ended. Access continues for a short recovery period and the workspace will be "
            f"suspended on {suspend} unless you upgrade.",
            "Your data is kept until the deletion date shown on the subscription page."),
        "PAYMENT_SUCCEEDED": (
            "Your BlissWork payment was received",
            "Payment received",
            f"Thank you. {org} is active" + (f" with {limit} members" if limit else "") + f" until {end}.",
            "Invoices are available from the subscription page (billing history)."),
        "RENEWAL_REMINDER": (
            "Your BlissWork subscription renews soon",
            "Your subscription renews soon",
            f"The subscription for {org} is due for renewal on {end}.",
            "No action is needed if payment is set up with AEIV Global. You can review or change it from the subscription page."),
        "RENEWAL_DUE": (
            "Your BlissWork subscription renewal is due",
            "Renewal due",
            f"The paid period for {org} ended on {end} and we have not yet received the renewal. Access continues for a short "
            f"recovery period; the workspace will be suspended on {suspend} if payment is not received.",
            "If you have just paid, no action is needed: confirmation can take a few minutes."),
        "PAYMENT_FAILED": (
            "A BlissWork payment failed",
            "Payment failed",
            f"The latest payment for {org} did not go through. Please update your payment method with AEIV Global to avoid suspension.",
            "Use Manage on the subscription page to update payment details."),
        "SUSPENDED": (
            "Your BlissWork workspace is suspended",
            "Your workspace is suspended",
            f"{org} has been suspended because the subscription was not renewed. Members cannot access it, and your data will be "
            f"permanently deleted on {delete} unless the subscription is renewed.",
            "Owners and administrators can still sign in to renew. Renewing restores everything exactly as it was."),
        "DELETION_WARNING": (
            "Final warning: your BlissWork data will be deleted",
            "Final warning before deletion",
            f"{org} will be permanently deleted on {delete} — within 24 hours — unless the subscription is renewed.",
            "After that the workspace and everything in it cannot be recovered."),
        "REACTIVATED": (
            "Your BlissWork subscription is active again",
            "Subscription reactivated",
            f"The subscription for {org} is active again.",
            "Everything is exactly as you left it."),
        "CANCELLATION_SCHEDULED": (
            "Your BlissWork subscription will end",
            "Cancellation scheduled",
            f"The subscription for {org} will end on {end}. It keeps working until then.",
            "You can renew at any time from the subscription page."),
        "REFUNDED": (
            "A BlissWork refund was issued",
            "Refund issued",
            f"A refund was issued for {org}. Access is unchanged unless you hear otherwise from us.",
            "Details are in billing history on the subscription page."),
        "OVER_LIMIT": (
            "Your BlissWork workspace has more members than seats",
            "More members than seats",
            f"{org} now has more active members than its {limit if limit is not None else 'purchased'} seats. Nobody has been removed, "
            "but no new members can be invited until you add seats or deactivate members.",
            "Use Upgrade to add seats, or deactivate members from Settings."),
        # Platform owner only
        "PLATFORM_REFUND": ("[BlissWork] Refund recorded", "Refund recorded",
                            f"AEIV reported a refund for {org}. No state was changed automatically; a human decides.", "See the billing_events inbox."),
        "PLATFORM_CONFLICT": ("[BlissWork] Billing conflict — possible double charge", "Subscription conflict",
                              f"AEIV announced a second live subscription for {org}. The stored entitlement was not changed. "
                              f"Stored: {facts.get('storedSubscription')}; incoming: {facts.get('incomingSubscription')}.",
                              "Check whether the customer was charged twice."),
        "PLATFORM_ORPHAN": ("[BlissWork] AEIV event for an unknown organization", "Unknown organization",
                            f"AEIV sent an event for organization reference {facts.get('reference')} which does not exist here.",
                            "Check the AEIV configuration and the billing_events inbox."),
    }
    subject, title, lead, note = table.get(kind, ("BlissWork subscription update", "Subscription update",
                                                  f"There is an update to the subscription for {org}.", ""))
    text, html = _action_email(title=title, lead=lead, button=button, url=url, note=note)
    return subject, text, html
