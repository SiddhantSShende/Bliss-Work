"""The registry of everything remote configuration may touch.

An identifier that is not listed here CANNOT be configured: schema.py rejects it on write, resolve.py ignores it on
read. That is the whole "explicitly registered capabilities" rule, and it is why this is code rather than a table —
adding a controllable capability is a reviewed change that ships WITH the client code that honours it.

Every id below is wired to something real in packages/app (see the `wired_in` notes). Do not add an id that no client
honours: it would show up in the admin console as a control that does nothing.

Mobile (android/ios) reuses the SAME ids for the modules the mobile app has (chats, tasks, meetings, mail, channels,
members). `module.analytics`, the sub-features and the dashboard widgets are desktop-only: mobile Home is a fixed tile
overview, not the analytics dashboard, so there is nothing for those ids to control there.

NOT registrable, on purpose (the plan's "must not silently disable critical controls"): sign-in, session refresh,
MFA, settings, organisation management, billing/subscription, sign-out, audit logging. They have no id here, so no
revision can name them, and the client navigation for them is not gated.
"""
from __future__ import annotations

import re
from dataclasses import dataclass

SCHEMA_VERSION = 1
SUPPORTED_SCHEMAS = (1,)

# "android" / "ios" are the mobile clients (apps/mobile). "web" and the bare "mobile" are reserved: they are accepted
# (a client that sends them gets the empty configuration, exactly as before) but no feature is registered for them.
PLATFORMS = ("desktop", "web", "mobile", "android", "ios")
# Platforms that may carry their own feature layer / version policy / notice targeting inside a document.
MOBILE_PLATFORMS = ("android", "ios")
TARGET_PLATFORMS = ("desktop", "android", "ios")

# <kind>.<name>[.<sub>] — lower snake segments, 2-4 of them, 64 chars at most. Checked on every id that crosses a
# trust boundary (admin input, stored documents, and — mirrored in the client — the server response).
FEATURE_ID_RE = re.compile(r"^[a-z][a-z0-9_]{0,24}(\.[a-z][a-z0-9_]{0,24}){1,3}$")


@dataclass(frozen=True)
class FeatureDef:
    id: str
    kind: str  # "module" (a navigation section) | "feature" (a capability inside one)
    description: str
    default: bool = True
    # When the client has NO valid configuration (never fetched, or the cache expired) a fail-closed feature is
    # treated as DISABLED regardless of `default`. Reserved for capabilities that should only run once the server
    # has confirmed them. None of the v1 ids needs it — they all exist today and "enabled" is today's behaviour.
    fail_closed: bool = False
    # A child is effectively disabled whenever its parent is, so one kill switch on a module also removes its
    # sub-features without the admin having to remember them.
    parent: str | None = None
    platforms: tuple[str, ...] = ("desktop",)
    wired_in: str = ""
    # Where the MOBILE client (apps/mobile) honours it; empty = not wired on mobile (and so "android"/"ios" are not in
    # `platforms`). Kept separate from `wired_in` so the admin console can show both surfaces.
    wired_in_mobile: str = ""


_ALL = ("desktop", "android", "ios")  # a module that exists in both the desktop and the mobile client

FEATURES: tuple[FeatureDef, ...] = (
    FeatureDef("module.analytics", "module", "Analytics dashboard (landing page)", wired_in="Rail item + /app/analytics routes"),
    FeatureDef(
        "module.mail", "module", "Mail (internal and external mail)",
        platforms=_ALL, wired_in="Rail item + /app/mail routes",
        wired_in_mobile="More > Mail row, Chats 'Mail' segment, Home mail tile, MailList/MailDetail/MailCompose screens",
    ),
    FeatureDef(
        "module.meetings", "module", "Meetings calendar and meeting detail",
        platforms=_ALL, wired_in="Rail item + /app/meetings routes",
        wired_in_mobile="Meetings tab, Home meetings tile",
    ),
    FeatureDef(
        "module.chats", "module", "Direct messages",
        platforms=_ALL, wired_in="Rail item + /app/chats routes",
        wired_in_mobile="Chats tab (direct-message segment), Home chats tile",
    ),
    FeatureDef(
        "module.tasks", "module", "Tasks and projects",
        platforms=_ALL, wired_in="Rail item + /app/tasks routes",
        wired_in_mobile="Tasks tab, Home tasks tile and recent tasks",
    ),
    FeatureDef(
        "module.channels", "module", "Channels",
        platforms=_ALL, wired_in="Rail item + /app/channels routes",
        wired_in_mobile="More > Channels row, Chats 'Channels' segment, Channels screens",
    ),
    FeatureDef(
        "module.members", "module", "Members directory",
        platforms=_ALL, wired_in="Rail item + /app/members routes",
        wired_in_mobile="More > Members row, Members/MemberDetail screens, Home member previews",
    ),
    # DEFERRED FEATURE — BLISSWORK EXTERNAL MAIL V2
    #
    # Intentionally retained for future Google/Microsoft SSO email integration.
    # External Mail is temporarily disabled: this id is registered but OFF by default, so every client without an
    # explicit "on" in its configuration hides it. Do NOT delete this entry or the client code it gates.
    # Reactivation requires approved External Mail V2 implementation — see docs/architecture/DEFERRED_EXTERNAL_MAIL_V2.md.
    FeatureDef(
        "feature.mail.external",
        "feature",
        "Connected external mailboxes (Gmail/Outlook/IMAP) inside Mail (deferred to V2: off by default)",
        default=False,
        parent="module.mail",
        wired_in="/app/mail/ext/*, /app/mail/ext-compose, /app/mail/accounts",
    ),
    FeatureDef(
        "feature.tasks.export",
        "feature",
        "Export Tasks dialog",
        parent="module.tasks",
        wired_in="Tasks page 'Export' action",
    ),
    FeatureDef(
        "feature.members.activity",
        "feature",
        "Organisation member-activity page",
        parent="module.members",
        wired_in="/app/members/activity",
    ),
)

FEATURES_BY_ID: dict[str, FeatureDef] = {f.id: f for f in FEATURES}

# Dashboard widgets on /app/analytics (features/WorkspaceOverview.tsx). Order is the default render order.
DASHBOARD_WIDGETS: tuple[str, ...] = (
    "kpis",
    "projectPerformance",
    "personWorkload",
    "workloadVsCompletion",
    "statusDistribution",
    "statusFlow",
    "activityPulse",
)

# Only these may be marked unavailable per org/global; nothing else on the dashboard is configurable.
NOTICE_SEVERITIES = ("info", "warning")
ENFORCEMENT_MODES = ("notify", "restrict")

# Refresh policy bounds (seconds). The client re-clamps to the same numbers; they are part of the API contract.
TTL_MIN, TTL_MAX, TTL_DEFAULT = 300, 86_400, 900
MAX_STALE_MIN, MAX_STALE_MAX, MAX_STALE_DEFAULT = 3_600, 2_592_000, 604_800  # 1 h .. 30 d, default 7 d


def is_registered(feature_id: str) -> bool:
    return feature_id in FEATURES_BY_ID


def features_for(platform: str) -> list[FeatureDef]:
    return [f for f in FEATURES if platform in f.platforms]
