"""RETIRED: the AEIV-hosted donation hand-over token ("Design 1").

Donations are now owned end to end by BlissWork (billing-svc creates the Razorpay USD order; AEIV only relays the one
Razorpay webhook as signed events, which auth-svc forwards: see events._apply_other and donation_hints). Nothing signs a
donation token or builds an AEIV donation URL any more. This module only remembers the retired event names so historical
`donation.*` rows in billing_events stay recognisable; the `billing_handover_tokens` rows of purpose 'donation'
(migration 0036) are history and are left untouched.
"""
from __future__ import annotations

LEGACY_EVENT_TYPES = frozenset({"donation.paid", "donation.partially_refunded", "donation.refunded", "donation.disputed"})
