import { useEffect, useRef } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import { useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import {
  EventType,
  type ServerEvent,
  type NotificationCreated as NotificationCreatedEvent,
  type CallLifecycle,
  type StickyTaskDTO,
  type ConversationDTO,
  type MessageDTO,
  type ChannelDTO,
  type ChannelMessageDTO,
  type UserDTO,
  type WsEventMeta,
  actionsFor,
  isAdhocCall,
  isConferenceSize,
} from "@taskboard/shared";
import { useRuntime } from "./runtime";
import { useActiveThread } from "./activeThread";
import { announceCallResolution, announceIncomingMeeting, dismissIncomingMeeting } from "./MeetingSession";
import { announceScheduledMeeting } from "./scheduledMeetingNotice";
import { showMeetingEndingNotice } from "./meetingEndingNotice";
import i18n from "../i18n";
import {
  createCoalescedInvalidator,
  type CoalescedInvalidator,
} from "./coalesceInvalidations";
import type { PlatformConfig } from "../platform";
import { useSession } from "../store/session";
import { qk } from "./queryKeys";
import { applyStickyPinChanged } from "./stickyPinState";
import { watchReconnectResync } from "./reconnectResync";
import { isPendingOwnEcho } from "./pendingOwnEcho";
import { noteLivePresence, noteLiveSnapshot } from "./presenceFreshness";
import { notifyRemoteThemePrefsChanged } from "./themeSync";
// Re-exported for back-compat: every existing web import site pulls `qk`
// from here (queryBridge used to define it locally). queryKeys.ts is the
// canonical, platform-neutral source now (apps/mobile imports it directly,
// since it cannot depend on this file's React Router import) — this keeps
// both without migrating every web call site.
export { qk };
import {
  patchInboxOnIgnored,
  patchInboxOnMessage,
  patchOnDismissed,
  patchThreadOnDelivered,
  patchThreadOnMessage,
  patchThreadOnRead,
} from "./inboxPatch";
import { addRealtimeNotification, markNotificationPagesRead } from "./notificationPages";
import { notificationRoute } from "./notificationDestination";
import { openNotificationAt } from "./openNotification";
import { decrementUnreadCount } from "./unreadNotificationCount";

/** qk: canonical query keys. NOTE: `qk.inbox` stays task-only for back-compat
 *  with sticky-widget code; the unified inbox uses `qk.unifiedInbox`. */


/** "Meeting" for a MEETING/DIRECT call, "Channel call" for a CHANNEL one — the
 *  same fallback CallRoom.tsx uses once you're actually in the room, so the
 *  incoming-meeting popup (announceIncomingMeeting) never shows a blank or
 *  undefined title. */
function meetingTitle(e: {
  title?: string;
  scheduledAt?: string;
  participantCount?: number;
  kind: "DIRECT" | "CHANNEL" | "MEETING";
}): string {
  // An ad-hoc call is a call, not a meeting — see isAdhocCall. It is only a
  // CONFERENCE once its roster says so; two seats is a plain call.
  if (isAdhocCall(e)) {
    return (
      e.title ||
      i18n.t(
        e.participantCount !== undefined && isConferenceSize(e.participantCount)
          ? "calls:incomingNotice.conferenceTitle"
          : "calls:incomingNotice.callTitle",
      )
    );
  }
  return (
    e.title ||
    (e.kind === "CHANNEL" ? i18n.t("meetings:view.scope.channelCall") : i18n.t("meetings:detail.kindLabel.meeting"))
  );
}

/**
 * Connects the WebSocket and maps every inbound ServerEvent to a TanStack Query
 * cache patch so all open screens update live. Also mirrors the actionable task
 * list to the Electron sticky bridge when present.
 */
export function WsEventBridge() {
  const qc = useQueryClient();
  const { ws, config, api } = useRuntime();
  // Held in a ref, not a dependency: the effect below is deliberately keyed on
  // orgId alone (it opens the socket), and adding navigate would tear the
  // connection down and back up on every navigation.
  const navigate = useNavigate();
  const navRef = useRef(navigate);
  navRef.current = navigate;
  // Where the user is when a toast is CLICKED, which can be long after the event
  // arrived — so a ref, read at click time, not a value captured with the event.
  const { pathname } = useLocation();
  const pathRef = useRef(pathname);
  pathRef.current = pathname;
  // Re-run the connect/subscribe effect when the active org changes (org switch)
  // so the socket reconnects under the new token and re-subscribes for that org.
  const orgId = useSession((s) => s.user?.orgId);

  useEffect(() => {
    // A burst of events touching the same list costs ONE refetch, not one per
    // event. Created per subscription so it is torn down with the socket.
    const invalidate = createCoalescedInvalidator(qc);

    // Electron relays events from the utilityProcess; web opens its own socket.
    const source = config.eventSource;

    const handle = (e: ServerEvent, meta?: WsEventMeta) => {
      const me = useSession.getState().user?.id;
      /**
       * Everything below still patches the caches from a replayed event — the
       * screens must be correct after a reconnect. What must NOT happen is
       * ANNOUNCING it. The gateway replays up to 200 events on every connect,
       * so without this gate each launch, reload, wake-from-sleep and org
       * switch fired the same wall of "New task: …" toasts and re-pinned the
       * same desktop notes, for things the user dealt with days ago.
       */
      const live = !meta?.replayed;
      const ctx: EventHandlerContext = {
        qc,
        invalidate,
        me,
        live,
        config,
        navigate: navRef.current,
        currentPath: () => pathRef.current,
        api,
      };
      // Pure dispatch: every domain's actual cache-patch/toast/side-effect
      // logic lives in its handler function below (grouped by what the event
      // is ABOUT, not by wire-format similarity), so this switch only routes.
      switch (e.type) {
        case EventType.CallScheduled:
        case EventType.CallParticipantAdded:
        case EventType.CallParticipantLeft:
        case EventType.CallEnded:
        case EventType.CallEndingSoon:
        case EventType.CallStarted:
        case EventType.CallWaiting:
        case EventType.CallRing:
        case EventType.CallDeclined:
        case EventType.CallNoAnswer:
        case EventType.CallMissed:
        case EventType.CallShareStarted:
        case EventType.CallShareStopped:
          handleCallEvent(e, ctx);
          break;
        case EventType.MessageCreated:
        case EventType.ConversationIgnored:
        case EventType.ConversationBlocked:
        case EventType.ConversationUnblocked:
        case EventType.MessageRead:
        case EventType.MessageDelivered:
        case EventType.MessageDismissed:
        case EventType.MessageDeleted:
        case EventType.MessageReaction:
          handleMessageEvent(e, ctx);
          break;
        case EventType.ChannelMemberJoined:
        case EventType.ChannelRenamed:
        case EventType.ChannelMemberRemoved:
        case EventType.ChannelBlocked:
        case EventType.ChannelRoleChanged:
        case EventType.ChannelUnblocked:
        case EventType.ChannelMessageCreated:
        case EventType.ChannelMessageDeleted:
        case EventType.ChannelMessagePinned:
        case EventType.ChannelMessageReaction:
          handleChannelEvent(e, ctx);
          break;
        case EventType.TaskAssigned:
        case EventType.TaskWithdrawn:
        case EventType.TaskAcknowledged:
        case EventType.TaskCompleted:
        case EventType.TaskIgnored:
        case EventType.TaskLeft:
        case EventType.TaskMissed:
        case EventType.TaskReviewed:
        case EventType.TaskCommentCreated:
          handleTaskEvent(e, ctx);
          break;
        case EventType.NotificationCreated:
        case EventType.NotificationRead:
        case EventType.StickyRefresh:
          handleNotificationEvent(e, ctx);
          break;
        case EventType.StickyPinChanged:
          applyStickyPinChanged(e, {
            qc,
            invalidate,
            me,
            hasDesktopBridge: !!config.pinTask,
          });
          break;
        case EventType.IntegrationActivityCreated:
          // Signal-only; this app has no integration activity feed to refresh.
          break;
        case EventType.MailDelivered:
          handleMailEvent(e, ctx);
          break;
        case EventType.PresenceSnapshot:
        case EventType.PresenceOnline:
        case EventType.PresenceOffline:
          handlePresenceEvent(e, ctx);
          break;
        case EventType.UserThemePrefsChanged:
          // Signal-only — another session on this account changed the theme
          // document. Re-pull GET /auth/me right away instead of waiting on
          // ThemeSync's own focus/visibility fallback.
          notifyRemoteThemePrefsChanged();
          break;
      }
    };

    const off = source ? source.subscribe(handle) : ws.on(handle);
    const statusSource = !source
      ? ws
      : source.onStatus
        ? { onStatus: source.onStatus }
        : undefined;
    let ringRecoveryInFlight = false;
    const offResync = statusSource
      ? watchReconnectResync(statusSource, qc, undefined, () => {
          // Recover a ring that started, or is still open, while this client
          // was offline — the gateway's own replay deliberately never
          // re-announces one (see the CallRing case above), so this is the
          // only way a reconnecting client learns about it.
          // One request at a time: a link that keeps dropping reconnects many
          // times a minute, and the answer to the second is the answer to the first.
          if (ringRecoveryInFlight) return;
          ringRecoveryInFlight = true;
          void api
            .myRingingCalls()
            .then((calls) => {
              for (const c of calls) {
                // Same shape the live CallRing case above announces: an ad-hoc
                // call is shown as a call (Accept/Decline, accepted as placed),
                // not as a meeting card with a Video/Voice picker.
                announceIncomingMeeting(
                  c.id,
                  c.title || "",
                  isAdhocCall(c) ? { participantCount: c.participants.length || undefined } : undefined,
                  true,
                );
              }
            })
            .finally(() => {
              ringRecoveryInFlight = false;
            });
        })
      : undefined;

    if (source) source.connect();
    else void ws.connect();

    return () => {
      off();
      offResync?.();
      // Queued invalidations belong to a subscription that no longer exists.
      invalidate.cancel();
      if (!source) ws.close();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [orgId]);

  return null;
}

/**
 * Everything a per-domain event handler below needs out of the `handle`
 * closure: the query client, the coalesced invalidator, the caller's own id,
 * whether this event is live vs. a reconnect replay, the platform config
 * (desktop pin bridge), and the router's navigate function.
 */
interface EventHandlerContext {
  qc: ReturnType<typeof useQueryClient>;
  invalidate: CoalescedInvalidator;
  me: string | undefined;
  live: boolean;
  config: PlatformConfig;
  navigate: ReturnType<typeof useNavigate>;
  /** The router's current path, read when called (see WsEventBridge). */
  currentPath: () => string;
  api: ReturnType<typeof useRuntime>["api"];
}

// ── Calls ─────────────────────────────────────────────────────────────────
// Notifications only — media rides the SFU, not this socket. All five land
// here for anyone on the roster, INCLUDING a participant in another org who
// joined a meeting by link.
function handleCallEvent(e: CallLifecycle, ctx: EventHandlerContext) {
  const { invalidate, me, live } = ctx;
  switch (e.type) {
    case EventType.CallScheduled:
    case EventType.CallParticipantAdded:
    case EventType.CallParticipantLeft:
    case EventType.CallEnded: {
      // Someone joined, left, or the call finished, so who is Busy just
      // changed.
      //
      // Invalidated rather than patched: the event names one call, and the
      // question is "is this person in ANY live call" — which only the
      // server can answer without the client tracking every call it has
      // ever heard about.
      //
      // CallParticipantLeft is what makes an ordinary leave (one that does
      // NOT end the call) flip promptly here too, instead of waiting on
      // the 20s poll in useOnCall — that poll still runs as a
      // reconciliation fallback (same belt-and-suspenders pattern as
      // presence), it just stops being the only mechanism for this case.
      invalidate(qk.onCall);
      invalidate(qk.calls);
      invalidate(qk.call(e.callId));
      // A call that has ENDED has just moved into the Past list, which is a
      // separate paged read that the ["calls"] prefix deliberately does not
      // reach (see qk.callHistory). Only on the end: scheduling one or
      // adding somebody to one changes nothing about what is already over.
      if (e.type === EventType.CallEnded) invalidate(qk.callHistory);
      if (e.channelId) {
        invalidate(qk.channelCalls(e.channelId));
      }
      // Only announce a scheduling someone ELSE did, and never from the
      // reconnect replay — otherwise every launch re-announces old meetings.
      // Raised as a card (features/ScheduledMeetingNotice), not a toast: it
      // carries a time and a way into the meeting.
      if (live && e.type === EventType.CallScheduled && e.actorId !== me) {
        announceScheduledMeeting({
          eventId: e.eventId,
          callId: e.callId,
          title: meetingTitle(e),
          scheduledAt: e.scheduledAt,
        });
      }
      // The call this event is about just ended, or gained a new
      // participant — either way, if IncomingMeetingNotice is still
      // showing an invite for it, that invite is stale: the organizer
      // cancelled, or it was answered on another device/tab/window. A
      // no-op if nothing is currently showing this callId — see
      // onIncomingMeetingDismissed. Not gated on `live`: a popup somehow
      // still open across a reconnect is exactly the case worth clearing.
      // Not for an ad-hoc call's participant_added: it goes to the whole room
      // right behind the ring for the person just added, so it would take the
      // newcomer's own incoming-call card down the moment it appeared.
      if (e.type === EventType.CallEnded || (e.type === EventType.CallParticipantAdded && !isAdhocCall(e))) {
        dismissIncomingMeeting(e.callId);
      }
      break;
    }
    // The host opened a call. Fanned out to the WHOLE roster on purpose —
    // the people in its waiting room need to come in, and the people who
    // have not opened it yet need to know it is under way. Without this the
    // Meetings list went on showing a live meeting under "Upcoming", and
    // its Join button went on asking the server to START a call that was
    // already running, which comes back 403 for everyone but the organiser.
    // Ten minutes left. The server sends it once per scheduled end to everyone
    // currently in the call; the call row is refreshed so the room (and the
    // reconcile in useMeetingEndingNotice) sees the end time the event was about.
    // Never from the reconnect replay: a warning for a meeting that ended hours ago.
    case EventType.CallEndingSoon: {
      invalidate(qk.call(e.callId));
      if (live && e.endsAt) {
        showMeetingEndingNotice({ callId: e.callId, endsAt: e.endsAt, title: e.title });
      }
      break;
    }
    case EventType.CallStarted: {
      invalidate(qk.onCall);
      invalidate(qk.calls);
      invalidate(qk.call(e.callId));
      if (e.channelId) {
        invalidate(qk.channelCalls(e.channelId));
      }
      // Worth interrupting for: it is starting NOW, and the popup is the
      // only thing that reaches someone who is not looking at Meetings.
      // Never from the reconnect replay — that would announce a meeting
      // that started (and ended) hours ago.
      if (live && e.actorId !== me) {
        announceIncomingMeeting(e.callId, meetingTitle(e));
      }
      break;
    }
    // Somebody is sitting in the waiting room. Addressed by the server to
    // the people who could let them in and to nobody else, so this needs no
    // recipient check of its own — but it IS pointless replayed, because the
    // wait it describes is long over.
    case EventType.CallWaiting: {
      invalidate(qk.call(e.callId));
      if (live && e.actorId !== me) {
        announceIncomingMeeting(e.callId, meetingTitle(e));
      }
      break;
    }
    case EventType.CallRing: {
      invalidate(qk.calls);
      // A ring is only meaningful live. Replaying it would ring the user
      // for a call that was answered or abandoned hours ago — a reconnect
      // instead recovers a still-open ring via listMyRingingCalls (see the
      // WS-open handler below).
      if (live && e.actorId !== me) {
        // With somewhere to go: this is how someone pulled into a call in
        // progress, or invited to a meeting that just went live, gets
        // there — "you were added to a call" with no way to join it is a
        // dead end. `ringing: true` is what lets the popup offer a real
        // Decline (and dismiss on the server's own resolution) rather than
        // the plain local-only dismiss a call.started FYI gets.
        announceIncomingMeeting(
          e.callId,
          meetingTitle(e),
          isAdhocCall(e) ? { actorName: e.actorName, participantCount: e.participantCount } : undefined,
          true,
        );
      }
      break;
    }
    // A ring the caller placed was explicitly declined, or simply timed out
    // unanswered — realtime-only, addressed by the server to the INVITER
    // alone (see events.ts's own doc on CallDeclined/CallNoAnswer). Told to
    // CallRoom (which is what is actually waiting on this, for a fresh
    // ad-hoc 1:1 where the caller is still alone in the room) via the same
    // window-event pattern as announceIncomingMeeting — see
    // MeetingSession.announceCallResolution.
    //
    // Also dismisses IncomingMeetingNotice for this callId, defensively:
    // these two events are not actually addressed to the invitee the card
    // would be showing for, but a client that somehow still has a card open
    // for this call (e.g. its own earlier ring, re-announced) should not be
    // left stuck on it either.
    case EventType.CallDeclined:
    case EventType.CallNoAnswer: {
      announceCallResolution(e.callId, {
        reason: e.type === EventType.CallDeclined ? "declined" : "no_answer",
        actorName: e.actorName,
      });
      dismissIncomingMeeting(e.callId);
      break;
    }
    // The durable counterpart, to the INVITEE who missed the ring — a bell
    // notification is what actually tells them (NotificationCreated, handled
    // elsewhere); this only clears a card still open for it, same reasoning
    // as the two cases above.
    case EventType.CallMissed: {
      dismissIncomingMeeting(e.callId);
      break;
    }
    // The room's record of who is sharing. The picture itself arrives on the
    // media connection; this is what a client reads to know a share is in
    // progress before any track of it turns up.
    //
    // Also invalidates the LIST, not just this one call: a row rendered
    // from qk.calls (the Meetings page) or qk.channelCalls (a channel's
    // call history) would read `activeShares` off its own list-query row,
    // which is not the same cache entry as qk.call. Without this, a share
    // that ended could keep showing as active on any such list-built view —
    // a stale "sharing their screen" that no amount of the room's own
    // cleanup could touch, because it was never where that view was
    // reading from.
    case EventType.CallShareStarted:
    case EventType.CallShareStopped: {
      invalidate(qk.calls);
      invalidate(qk.call(e.callId));
      if (e.channelId) {
        invalidate(qk.channelCalls(e.channelId));
      }
      break;
    }
  }
}

// ── DM messaging ─────────────────────────────────────────────────────────
function handleMessageEvent(e: ServerEvent, ctx: EventHandlerContext) {
  const { qc, invalidate, me } = ctx;
  switch (e.type) {
    case EventType.MessageCreated: {
      // This tab's own send is rendered optimistically by the open thread, so
      // skip its echo while that temp row is pending to avoid a duplicate. The
      // same user's message from another tab/device (or a forward / missed-call
      // notice) has no temp row here and is appended like anyone else's; the
      // id check below dedupes it against a row the 201 already swapped in.
      // Either way the conversation list still refreshes.
      if (
        e.senderId !== me ||
        !isPendingOwnEcho(qc.getQueryData<MessageDTO[]>(qk.messages(e.conversationId)), e.senderId, e.body)
      ) {
        qc.setQueryData<MessageDTO[]>(qk.messages(e.conversationId), (prev) => {
          const next = prev ? [...prev] : [];
          if (!next.some((m) => m.id === e.messageId))
            next.push({
              id: e.messageId,
              conversationId: e.conversationId,
              seq: e.seq,
              senderId: e.senderId,
              body: e.body,
              kind: e.kind,
              isForward: e.isForward,
              forwardPlatform: e.forwardPlatform,
              taskId: e.taskId ?? undefined,
              createdAt: e.occurredAt,
            });
          return next.sort((a, b) => a.seq - b.seq);
        });
      }
      // Unified Inbox + open thread page-1 patches (Phase 4).
      if (me) {
        patchInboxOnMessage(qc, e, me);
        patchThreadOnMessage(qc, e);
      }
      // Patch the list row's own preview straight from the event — instant,
      // no refetch round-trip — rather than waiting on the coalesced
      // invalidate below. Runs for BOTH a live-received message and the
      // sender's own echo (this event reaches the sender too, per the skip
      // above), so "You: …" appears the moment a send completes.
      qc.setQueryData<ConversationDTO[]>(qk.conversations, (prev) =>
        (prev ?? []).map((c) =>
          c.id !== e.conversationId
            ? c
            : { ...c, lastMessage: e.body, lastMessageAt: e.occurredAt, lastMessageSenderId: e.senderId, cleared: false },
        ),
      );
      // conversation list refreshes (revive + reorder + unread)
      invalidate(qk.conversations);
      invalidate(qk.unreadCounts);
      // Best-effort: a message in ANY thread might be a task discussion's
      // (task_discussions.thread_id is opaque to this event), so refetch the
      // small bulk list rather than try to resolve which task this is here.
      if (e.threadId) invalidate(qk.taskDiscussions);
      // People sidebar + open per-person feed (all-feed already patched).
      refreshInboxSidebars(invalidate);
      break;
    }
    case EventType.ConversationIgnored: {
      qc.setQueryData<ConversationDTO[]>(qk.conversations, (prev) =>
        (prev ?? []).filter((c) => c.id !== e.conversationId),
      );
      patchInboxOnIgnored(qc, e);
      refreshInboxSidebars(invalidate);
      break;
    }
    case EventType.ConversationBlocked:
    case EventType.ConversationUnblocked: {
      // Fanned out to BOTH members. Patch the block flags on the affected
      // conversation so the composer banner flips instantly (blocker →
      // blockedByMe, peer → blockedByPeer), then reconcile from the server.
      const blocked = e.type === EventType.ConversationBlocked;
      const actor =
        e.type === EventType.ConversationBlocked ? e.blockedBy : e.unblockedBy;
      if (me) {
        qc.setQueryData<ConversationDTO[]>(qk.conversations, (prev) =>
          (prev ?? []).map((c) =>
            c.id !== e.conversationId
              ? c
              : actor === me
                ? { ...c, blockedByMe: blocked }
                : { ...c, blockedByPeer: blocked },
          ),
        );
      }
      invalidate(qk.conversations);
      invalidate(qk.unreadCounts);
      break;
    }
    case EventType.MessageRead: {
      invalidate(qk.conversations);
      invalidate(qk.unreadCounts);
      if (me) patchThreadOnRead(qc, e, me);
      break;
    }
    case EventType.MessageDelivered: {
      patchThreadOnDelivered(qc, e);
      break;
    }
    case EventType.MessageDismissed: {
      patchOnDismissed(qc, e);
      refreshInboxSidebars(invalidate);
      break;
    }
    case EventType.MessageDeleted: {
      // Swap the bubble for a tombstone in place rather than refetching:
      // the body is already gone server-side, so there is nothing to fetch,
      // and a delete the recipient watches happen is the point.
      qc.setQueryData<MessageDTO[]>(qk.messages(e.conversationId), (prev) =>
        (prev ?? []).map((m) =>
          m.id === e.messageId ? { ...m, body: "", deletedForAll: true } : m,
        ),
      );
      // The thread view paginates, so its cache shape differs — let it refetch.
      if (e.threadId) invalidate(qk.threadMessages(e.threadId));
      refreshInboxSidebars(invalidate);
      break;
    }
    case EventType.MessageReaction: {
      // Refetch rather than patch: the tally is per-viewer (`mine` differs
      // between the parties), so the actor's numbers are not ours. Skip our
      // own echo — the mutation already invalidated on success.
      if (e.actorId !== me) {
        invalidate(qk.reactions(e.conversationId));
      }
      break;
    }
  }
}

// ── Channels (membership + channel messages) ────────────────────────────
function handleChannelEvent(e: ServerEvent, ctx: EventHandlerContext) {
  const { qc, invalidate, me, live, navigate } = ctx;
  switch (e.type) {
    case EventType.ChannelMemberJoined: {
      // Routed to the added user only, so this is always about me — but a
      // replayed event from another session's socket is cheap to guard.
      if (e.userId !== me) break;
      // The channel is new to my sidebar; nothing in cache has it yet.
      invalidate(qk.channels);
      invalidate(qk.unreadCounts);
      // It also just left the "channels I could join" directory.
      invalidate(qk.openChannels);
      // No toast here. The live announcement of "X added you to the channel Y"
      // is raised from the persisted CHANNEL_ADDED notification (see
      // handleNotificationEvent), so the toast, the bell row and the desktop
      // popup all name the same server-owned row. A toast from this event too
      // would show the user two for one add.
      break;
    }
    case EventType.ChannelMemberRemoved:
    case EventType.ChannelBlocked: {
      invalidate(qk.channelRoster(e.channelId));
      if (e.userId === me) {
        // It was ME. Drop the channel from my list immediately rather than
        // waiting for a refetch, and if I am standing in it, leave — a
        // channel I can no longer read should not keep rendering as if I
        // could, and the next send would 403 with no explanation.
        qc.setQueryData<ChannelDTO[]>(qk.channels, (prev) =>
          (prev ?? []).filter((c) => c.id !== e.channelId),
        );
        if (live) {
          toast.info(
            e.type === EventType.ChannelBlocked
              ? i18n.t("shell:liveEvents.channelBlocked")
              : i18n.t("shell:liveEvents.channelRemoved"),
          );
        }
        if (window.location.pathname.includes(e.channelId)) {
          navigate("/app/channels");
        }
      }
      invalidate(qk.channels);
      invalidate(qk.unreadCounts);
      invalidate(qk.openChannels);
      break;
    }
    case EventType.ChannelRenamed: {
      // A rename writes no message any more, so the name arrives only through this event.
      invalidate(qk.channels);
      invalidate(qk.openChannels);
      break;
    }
    case EventType.ChannelRoleChanged:
    case EventType.ChannelUnblocked: {
      invalidate(qk.channelRoster(e.channelId));
      // myRole rides ChannelDTO, so the channel list has to refetch for the
      // moderation controls to appear or disappear.
      invalidate(qk.channels);
      invalidate(qk.unreadCounts);
      invalidate(qk.openChannels);
      break;
    }
    case EventType.ChannelMessageCreated: {
      // Skip this tab's own echo while its optimistic temp row is pending
      // (see MessageCreated). Otherwise — including the same user's message
      // from another tab/device — patch the message straight into the cache
      // so it appears instantly (no refetch round-trip); the event already
      // carries every field ChannelMessageDTO needs.
      if (
        e.senderId !== me ||
        !isPendingOwnEcho(qc.getQueryData<ChannelMessageDTO[]>(qk.channelMessages(e.channelId)), e.senderId, e.body)
      ) {
        qc.setQueryData<ChannelMessageDTO[]>(qk.channelMessages(e.channelId), (prev) => {
          const next = prev ? [...prev] : [];
          if (!next.some((m) => m.id === e.messageId))
            next.push({
              id: e.messageId,
              channelId: e.channelId,
              seq: e.seq,
              senderId: e.senderId,
              senderUsername: e.senderUsername,
              senderDisplayName: e.senderDisplayName,
              body: e.body,
              kind: e.kind,
              isForward: e.isForward,
              forwardPlatform: e.forwardPlatform,
              replyToId: e.replyToId,
              taskId: e.taskId,
              createdAt: e.occurredAt,
            });
          return next.sort((a, b) => a.seq - b.seq);
        });
      }
      // Patch the channel list row's preview straight from the event —
      // same reason as MessageCreated above: instant "<Name>: …", and it
      // covers the sender's own echo too. senderDisplayName/senderUsername
      // mirrors how the server itself resolves lastMessageSender.
      qc.setQueryData<ChannelDTO[]>(qk.channels, (prev) =>
        (prev ?? []).map((c) =>
          c.id !== e.channelId
            ? c
            : {
                ...c,
                lastMessage: e.body,
                lastMessageAt: e.occurredAt,
                lastMessageSenderId: e.senderId,
                lastMessageSender: e.senderDisplayName || e.senderUsername,
                cleared: false,
              },
        ),
      );
      invalidate(qk.channels);
      invalidate(qk.unreadCounts);
      if (e.taskId) invalidate(qk.taskDiscussions);
      break;
    }
    case EventType.ChannelMessageDeleted: {
      // Patched, not invalidated. A moderator's delete that members only
      // see after their next refetch is one they may well have
      // screenshotted first; swapping the bubble for a tombstone here makes
      // it immediate. The body is dropped locally too — the server has
      // already stopped sending it, and leaving it in this cache would keep
      // the text on screen until something else evicted it.
      qc.setQueryData<ChannelMessageDTO[]>(qk.channelMessages(e.channelId), (prev) =>
        (prev ?? []).map((m) =>
          m.id === e.messageId ? { ...m, body: "", deletedForAll: true, pinned: false } : m,
        ),
      );
      break;
    }
    case EventType.ChannelMessagePinned: {
      qc.setQueryData<ChannelMessageDTO[]>(qk.channelMessages(e.channelId), (prev) =>
        (prev ?? []).map((m) => (m.id === e.messageId ? { ...m, pinned: e.pinned } : m)),
      );
      break;
    }
    case EventType.ChannelMessageReaction: {
      // Refetch rather than patch: the event carries no counts on purpose
      // (the tally is per-viewer), so there is nothing here to apply. The
      // actor already has the authoritative tally from their own PUT/DELETE
      // response, so skipping their echo avoids a redundant round-trip.
      if (e.actorId !== me) {
        invalidate(qk.channelReactions(e.channelId));
      }
      break;
    }
  }
}

// ── Task lifecycle ───────────────────────────────────────────────────────
function handleTaskEvent(e: ServerEvent, ctx: EventHandlerContext) {
  const { qc, invalidate, me, live, config } = ctx;
  switch (e.type) {
    case EventType.TaskAssigned: {
      if (e.senderId === me) {
        invalidate(qk.sent);
        invalidate(qk.assigned);
      }
      if (e.assigneeId === me) {
        invalidate(qk.assigned);
        invalidate(qk.inbox);
        invalidate(qk.sticky);
        // A task assigned afresh starts PINNED server-side with no pin event of
        // its own, so a cached UNPINNED from the previous assignment is stale.
        invalidate(qk.stickyPinStates);
        // New TASK row lands in the unified inbox / People sidebar.
        invalidate(qk.unifiedInbox);
        refreshInboxSidebars(invalidate);
        if (live)
          toast(i18n.t("tasks:liveEvents.newTask", { title: e.title }), {
            description: i18n.t("tasks:liveEvents.newTaskFrom", { sender: e.senderUsername }),
          });
      }
      // Availability roster: task.* events reach only the sender + assignee
      // (ws-gateway contract.RecipientsOf), so this invalidation is instant
      // feedback for THOSE TWO only. Every other member of the org converges
      // via the 30s poll in useAvailability — that poll is the actual
      // correctness mechanism. Left unguarded so it stays right if routing
      // ever widens.
      invalidate(qk.availability);
      break;
    }
    case EventType.TaskWithdrawn: {
      if (e.senderId === me) {
        invalidate(qk.sent);
        invalidate(qk.assigned);
      }
      if (e.assigneeId === me) {
        clearTaskForMe(qc, invalidate, e.taskId);
        qc.removeQueries({ queryKey: ["taskDetail", e.taskId] });
        invalidate(qk.unifiedInbox);
        refreshInboxSidebars(invalidate);
      }
      invalidate(qk.assigned);
      invalidate(qk.sticky);
      invalidate(qk.inbox);
      invalidate(qk.unifiedInbox);
      invalidate(qk.notifications);
      invalidate(qk.notificationsUnreadCount);
      break;
    }
    case EventType.TaskAcknowledged: {
      if (e.senderId === me && live)
        toast.success(i18n.t("tasks:liveEvents.taskAcknowledgedBy", { assignee: e.assigneeUsername }));
      if (e.assigneeId === me) {
        patchStickyStatus(qc, e.taskId, "ACKNOWLEDGED", e.statusVersion);
        // Auto-pin to the desktop on acknowledge (Electron only; absent on
        // web ⇒ no-op, the task simply lands in the Tasks section). Single
        // chokepoint covering every acknowledge surface (inbox row, task
        // detail, sticky). Locked-until-Complete is enforced by StickyWidget.
        //
        // Gated on `live`: a replayed acknowledge is one the user already
        // dealt with, and re-pinning it made every relaunch repopulate the
        // desktop with notes they had already cleared.
        if (live) autoPinOnAcknowledge(qc, invalidate, config, e.taskId);
        invalidate(qk.unifiedInbox);
        refreshInboxSidebars(invalidate);
      }
      invalidate(qk.sent);
      invalidate(qk.notifications);
      invalidate(qk.notificationsUnreadCount);
      // A status change moves this assignee into or out of the Available
      // roster (see the note on TaskAssigned — push reaches only the two
      // parties; everyone else converges on the poll).
      invalidate(qk.availability);
      break;
    }
    case EventType.TaskCompleted: {
      if (e.senderId === me) {
        if (live) toast.success(i18n.t("tasks:liveEvents.taskCompletedBy", { assignee: e.assigneeUsername }));
        // Sender's inbox row needs to refresh so the row reflects the
        // completion (status badge / hidden state). Without this the
        // allocator only learns via the toast and a stale row stays put.
        invalidate(qk.unifiedInbox);
        refreshInboxSidebars(invalidate);
      }
      if (e.assigneeId === me) {
        clearTaskForMe(qc, invalidate, e.taskId);
        invalidate(qk.unifiedInbox);
        refreshInboxSidebars(invalidate);
      }
      invalidate(qk.sent);
      invalidate(qk.notifications);
      invalidate(qk.notificationsUnreadCount);
      // A status change moves this assignee into or out of the Available
      // roster (see the note on TaskAssigned — push reaches only the two
      // parties; everyone else converges on the poll).
      invalidate(qk.availability);
      break;
    }
    case EventType.TaskIgnored:
    case EventType.TaskLeft: {
      // Allocator gets a live toast + inbox refresh for EVERY outcome (the
      // durable notification arrives separately via NotificationCreated).
      if (e.senderId === me) {
        if (live) {
          const key = e.type === EventType.TaskLeft ? "liveEvents.taskLeftBy" : "liveEvents.taskIgnoredBy";
          toast(i18n.t(`tasks:${key}`, { assignee: e.assigneeUsername }));
        }
        invalidate(qk.unifiedInbox);
        refreshInboxSidebars(invalidate);
      }
      if (e.assigneeId === me) {
        clearTaskForMe(qc, invalidate, e.taskId);
        invalidate(qk.unifiedInbox);
        refreshInboxSidebars(invalidate);
      }
      invalidate(qk.sent);
      invalidate(qk.notifications);
      invalidate(qk.notificationsUnreadCount);
      // A status change moves this assignee into or out of the Available
      // roster (see the note on TaskAssigned — push reaches only the two
      // parties; everyone else converges on the poll).
      invalidate(qk.availability);
      break;
    }
    case EventType.TaskMissed: {
      // The deadline passed before this assignment was completed (task-svc's
      // sweeper; the event reaches only the assignee and the allocator).
      if (e.assigneeId === me) {
        // Out of Allocated to me and the desktop notes, into Missed — patched into
        // the assigned cache so the card moves and the Missed count changes in the
        // same render, then refetched (clearTaskForMe) for the authoritative row.
        clearTaskForMe(qc, invalidate, e.taskId);
        qc.setQueryData<StickyTaskDTO[]>(qk.assigned, (prev) =>
          prev?.map((t) =>
            t.taskId === e.taskId && e.statusVersion >= t.statusVersion
              ? { ...t, myStatus: "MISSED" as const, actions: [], statusVersion: e.statusVersion, missedAt: e.occurredAt }
              : t,
          ),
        );
        if (live) toast(i18n.t("tasks:liveEvents.taskMissed"));
        invalidate(qk.unifiedInbox);
        refreshInboxSidebars(invalidate);
      } else if (e.senderId === me) {
        if (live) toast(i18n.t("tasks:liveEvents.taskMissedBy", { assignee: e.assigneeUsername }));
        invalidate(qk.unifiedInbox);
        refreshInboxSidebars(invalidate);
      }
      invalidate(qk.sent);
      // Acknowledged work stops counting against availability once it is missed.
      invalidate(qk.availability);
      break;
    }
    case EventType.TaskReviewed: {
      // Sender's other devices see the review they left; the assignee sees
      // a review land on their completed task. Refetch the affected surfaces.
      if (e.senderId === me) invalidate(qk.sent);
      if (e.assigneeId === me) {
        invalidate(qk.assigned);
        invalidate(qk.sticky);
        if (live) toast(i18n.t("tasks:liveEvents.taskReviewed", { reviewer: e.reviewerUsername }));
      }
      break;
    }
    case EventType.TaskCommentCreated: {
      // Signal-only (no comment text on the event, see events.ts) — refetch
      // the open thread. Skip the author's own echo: CommentsPanel already
      // applied their own post optimistically from the create response.
      if (e.authorId !== me) {
        invalidate(qk.taskComments(e.taskId));
        if (e.parentCommentId) invalidate(qk.taskCommentReplies(e.taskId, e.parentCommentId));
      }
      break;
    }
  }
}

// ── Notifications + desktop-note repair ──────────────────────────────────

/**
 * The live toast for a CHANNEL_ADDED notification — or CHANNEL_CREATED, the same
 * news for someone a channel was created with. The text is the one the bell shows
 * ("<Actor> added you to the channel <Name>" / "…to the new channel <Name>"),
 * composed by notification-svc.
 * Clicking View opens the channel by the same rule as a click on the bell row:
 * the destination is built from the record's own channelId (never from its text),
 * and it goes there even if the user is in another channel or on another page.
 *
 * `id` makes sonner replace, not stack, a toast it already has for this
 * notification.
 */
function announceChannelAdded(e: NotificationCreatedEvent, { qc, api, navigate, currentPath }: EventHandlerContext) {
  const route = notificationRoute({ kind: e.kind, channelId: e.channelId });
  toast(e.text, {
    id: e.notificationId,
    ...(e.channelId && {
      action: {
        label: i18n.t("common:buttons.view"),
        // The same click the bell row and the desktop popup run: mark read, then go.
        onClick: () => openNotificationAt({ qc, api, navigate, currentPath }, e.notificationId, route),
      },
    }),
  });
}

function handleNotificationEvent(e: ServerEvent, ctx: EventHandlerContext) {
  const { qc, invalidate, me, live, api } = ctx;
  switch (e.type) {
    case EventType.NotificationCreated: {
      if (e.recipientId === me) {
        const notificationPagesLoaded = qc.getQueryData(qk.notifications) !== undefined;
        const isNew = addRealtimeNotification(qc, {
          id: e.notificationId,
          kind: e.kind,
          text: e.text,
          taskId: e.taskId ?? null,
          channelId: e.channelId ?? null,
          conversationId: e.conversationId ?? null,
          messageId: e.messageId ?? null,
          callId: e.callId ?? null,
          read: false,
          createdAt: e.occurredAt,
        });
        // If the bell's first page is still in flight, there is no page to
        // patch yet. Invalidate only that empty/initial query so a racing
        // response cannot strand the just-created persisted notification.
        if (!notificationPagesLoaded) invalidate(qk.notifications);
        invalidate(qk.notificationsUnreadCount);
        // A subscription notice means the entitlement just changed (payment, renewal,
        // suspension...): refresh the rail indicator and the Subscription page.
        if (e.kind === "SUBSCRIPTION_NOTICE") invalidate(qk.subscription);
        // Only a notification this call actually inserted is announced, so a
        // redelivered frame (isNew is false) cannot toast twice, and never from
        // the reconnect replay — "added to a channel" hours ago is not news.
        if (live && isNew && (e.kind === "CHANNEL_ADDED" || e.kind === "CHANNEL_CREATED")) announceChannelAdded(e, ctx);
        const active = useActiveThread.getState().thread;
        const isActiveThread =
          (e.kind === "DM_MESSAGE" && active?.kind === "chat" && active.conversationId === e.conversationId) ||
          (e.kind === "CHANNEL_MESSAGE" && active?.kind === "channel" && active.channelId === e.channelId);
        if (isActiveThread) {
          void api.markNotificationRead(e.notificationId).then(
            () => {
              const { total, tasks } = markNotificationPagesRead(qc, (n) => n.id === e.notificationId);
              decrementUnreadCount(qc, total, tasks);
              invalidate(qk.notificationsUnreadCount);
            },
            () => {},
          );
        }
      }
      break;
    }
    case EventType.NotificationRead: {
      if (e.recipientId !== me) break;
      markNotificationPagesRead(qc, (n) => !e.notificationId || n.id === e.notificationId);
      invalidate(qk.notificationsUnreadCount);
      break;
    }
    case EventType.StickyRefresh: {
      // A repair signal from the desktop-note watchdog, not news: the
      // server believes this user has notes they may never have received,
      // usually because a task.assigned frame was lost to a reconnect or
      // to the gateway's replay window expiring.
      //
      // Deliberately NO toast. The user is not being told anything new —
      // the point is that they should already have seen these — so this
      // refetches quietly and lets the notes appear the way they would
      // have in the first place.
      if (e.assigneeId === me) {
        invalidate(qk.sticky);
        invalidate(qk.inbox);
        invalidate(qk.unifiedInbox);
      }
      break;
    }
  }
}

// ── Mail ──────────────────────────────────────────────────────────────────
function handleMailEvent(e: ServerEvent, ctx: EventHandlerContext) {
  const { invalidate, me, live } = ctx;
  switch (e.type) {
    case EventType.MailDelivered: {
      // Signal-only by design: the event carries no subject or body (see
      // MailDelivered in the shared contract), so there is nothing to patch
      // optimistically — the feed is refetched and renders the new row.
      //
      // Routed to the author too, whose Sent copy needs to appear on their
      // other devices, so this fires for mail the user sent themselves.
      // That is why only the toast is gated on not being the sender: the
      // refetch is wanted in both cases.
      invalidate(qk.unifiedInbox);
      invalidate(qk.inboxPeers);
      invalidate(["inboxPeerFeed"]);
      // Never from the reconnect replay — announcing mail that arrived
      // hours ago as if it just landed is worse than not announcing it.
      if (live && e.senderId !== me) toast(i18n.t("mail:liveEvents.newMailInInbox"));
      break;
    }
  }
}

// ── Live presence ─────────────────────────────────────────────────────────
// Patch the `qk.presence` online-set directly so a teammate's avatar flips
// the instant they connect/disconnect, instead of waiting up to 20s for the
// next poll (which remains as a reconciliation fallback).
function handlePresenceEvent(e: ServerEvent, ctx: EventHandlerContext) {
  const { qc } = ctx;
  switch (e.type) {
    case EventType.PresenceSnapshot: {
      noteLiveSnapshot();
      qc.setQueryData<string[]>(qk.presence, e.online);
      break;
    }
    case EventType.PresenceOnline: {
      noteLivePresence(e.userId);
      qc.setQueryData<string[]>(qk.presence, (prev) =>
        prev?.includes(e.userId) ? prev : [...(prev ?? []), e.userId],
      );
      break;
    }
    case EventType.PresenceOffline: {
      noteLivePresence(e.userId);
      qc.setQueryData<string[]>(qk.presence, (prev) =>
        (prev ?? []).filter((id) => id !== e.userId),
      );
      break;
    }
  }
}

/**
 * Refresh the inbox People sidebar (`qk.inboxPeers`) and any open per-person
 * feed (`["inboxPeerFeed", …]`). The all-feed (`qk.unifiedInbox`) is patched
 * optimistically by the inboxPatch helpers, so it is intentionally left
 * untouched here for message events; task events invalidate it explicitly at
 * their call sites.
 */
function refreshInboxSidebars(invalidate: CoalescedInvalidator) {
  invalidate(qk.inboxPeers);
  invalidate(["inboxPeerFeed"]);
  invalidate(qk.unreadCounts);
}

/**
 * Auto-pin a just-acknowledged task to the desktop (Electron only). Mirrors the
 * manual pin flow in MailTask: writes the authoritative pinned set back into
 * `qk.taskPins` and surfaces a pin refusal. No-op on web (config.pinTask
 * absent) and idempotent on redelivered events (already-pinned ⇒ same set).
 */
function autoPinOnAcknowledge(
  qc: ReturnType<typeof useQueryClient>,
  invalidate: CoalescedInvalidator,
  config: PlatformConfig,
  taskId: string,
) {
  if (!config.pinTask) return;
  void config
    .pinTask(taskId)
    .then((res) => {
      qc.setQueryData<string[]>(qk.taskPins, () => res.pinned);
      if (!res.ok && res.reason === "limit") toast(i18n.t("stickies:toasts.desktopFull"));
    })
    .catch(() => invalidate(qk.taskPins));
}

function patchStickyStatus(
  qc: ReturnType<typeof useQueryClient>,
  taskId: string,
  status: StickyTaskDTO["myStatus"],
  version: number,
) {
  for (const key of [qk.sticky, qk.inbox]) {
    qc.setQueryData<StickyTaskDTO[]>(key, (prev) =>
      (prev ?? []).map((t) =>
        t.taskId === taskId && version >= t.statusVersion
          ? { ...t, myStatus: status, actions: actionsFor(status), statusVersion: version }
          : t,
      ),
    );
  }
}

function removeSticky(qc: ReturnType<typeof useQueryClient>, taskId: string) {
  for (const key of [qk.sticky, qk.inbox]) {
    qc.setQueryData<StickyTaskDTO[]>(key, (prev) =>
      (prev ?? []).filter((t) => t.taskId !== taskId),
    );
  }
}

/**
 * A task assigned to me reached a terminal state (completed/left/ignored). Drop
 * it from the sticky/inbox caches and refresh the assigned-tasks bucket so the
 * in-app card clears even when the action happened on another surface (e.g.
 * completing from a different device). Also optimistically drops the id from the
 * desktop pin set — a plain refetch could race (and lose to) the main-process
 * prune, leaving a stale "Pinned" state.
 */
function clearTaskForMe(
  qc: ReturnType<typeof useQueryClient>,
  invalidate: CoalescedInvalidator,
  taskId: string,
) {
  removeSticky(qc, taskId);
  invalidate(qk.assigned);
  qc.setQueryData<string[]>(qk.taskPins, (prev) =>
    prev ? prev.filter((id) => id !== taskId) : prev,
  );
}
