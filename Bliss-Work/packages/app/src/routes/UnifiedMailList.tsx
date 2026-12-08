/*
 * DEFERRED FEATURE — BLISSWORK EXTERNAL MAIL V2
 *
 * Intentionally retained for future Google/Microsoft SSO email integration.
 * External Mail is temporarily disabled.
 *
 * DO NOT DELETE as dead code.
 * Preserve associated components, services, hooks, interfaces and types.
 * Reactivation requires approved External Mail V2 implementation.
 * See docs/architecture/DEFERRED_EXTERNAL_MAIL_V2.md.
 */
import { useEffect, useMemo, useRef, useState } from "react";
import { Link, useSearchParams } from "react-router-dom";
import { Inbox, PenSquare, RefreshCw, Send, Star } from "lucide-react";
import { useInfiniteQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Avatar, EmptyState, IconButton } from "@taskboard/ui";
import type { UnifiedMailItem } from "@taskboard/shared";
import { useRuntime } from "../lib/runtime";
import { extKeys, serverFolder, useExtMail } from "../lib/extMail";
import { useMailSource } from "../lib/extMailPrefs";
import { folderOf, folderSpec, listTime, mailSearch, peerOf } from "../lib/mailView";
import { groupConsecutiveByLabel } from "../lib/groupConsecutive";
import { dayLabel } from "../lib/chatFormat";
import { useMailPrefs } from "../lib/mailPrefs";
import { useUserLabels } from "../lib/userLabel";
import { Tabs } from "../features/Tabs";
import { MailListRow } from "../features/MailListRow";
import { SourceBadge } from "../features/extmail/SourceBadge";

/** Rows below which the next page is pulled without waiting for the scroll sentinel
 *  (the Favorites filter runs over rows already loaded). */
const MIN_VISIBLE = 12;

/**
 * The message column when external mail is in play (source All or External).
 *
 * ── Why this is a separate component rather than a branch inside MailList ────
 * MailList is a feed over `inbox_items` with its own cache keys, optimistic
 * patches, WebSocket reconciliation and per-folder rules. Internal-only mode
 * keeps using it untouched. This list reads GET /mail/unified instead, which
 * merges that same internal mail with external mail server-side and labels every
 * row with its `source`.
 *
 * Pagination is the server's: one opaque cursor carries two independent keysets.
 */
export function UnifiedMailList() {
  const { t } = useTranslation("extmail");
  const { t: tm } = useTranslation("mail");
  const [params] = useSearchParams();
  const folder = folderOf(params);
  const peerId = peerOf(params);
  const { api } = useRuntime();
  const qc = useQueryClient();
  const ext = useExtMail();
  const { source, accountId } = useMailSource(ext.accounts.length > 0);
  const prefs = useMailPrefs();
  const { nameOf } = useUserLabels();
  const [unreadOnly, setUnreadOnly] = useState(false);
  const [search, setSearch] = useState("");
  const [debounced, setDebounced] = useState("");
  const sentinel = useRef<HTMLDivElement>(null);
  const spec = folderSpec(folder);

  useEffect(() => {
    const id = setTimeout(() => setDebounced(search.trim()), 300);
    return () => clearTimeout(id);
  }, [search]);

  const query = { source, folder: serverFolder(folder), accountId: accountId ?? undefined, q: debounced || undefined, unread: unreadOnly };
  const q = useInfiniteQuery({
    queryKey: extKeys.unified(query),
    queryFn: ({ pageParam }) => api.unifiedMail({ ...query, cursor: pageParam || undefined, limit: 30 }),
    initialPageParam: "",
    getNextPageParam: (last) => last.nextCursor ?? undefined,
    // External mail has no push channel: it arrives when a sync lands, so the open
    // list quietly re-checks, and again whenever the window regains focus.
    refetchInterval: 60_000,
    refetchOnWindowFocus: true,
  });

  const items = useMemo(() => q.data?.pages.flatMap((p) => p.items) ?? [], [q.data]);
  const visible = useMemo(
    () =>
      folder === "favorites"
        ? items.filter((it) => (it.source === "EXTERNAL" ? it.isStarred : prefs.isFavorite(it.id)))
        : items,
    [items, folder, prefs],
  );
  const groups = useMemo(() => groupConsecutiveByLabel(visible, (it) => dayLabel(it.at)), [visible]);

  const fetchMore = () => {
    if (q.hasNextPage && !q.isFetchingNextPage) void q.fetchNextPage();
  };
  useEffect(() => {
    const el = sentinel.current;
    if (!el) return;
    const io = new IntersectionObserver((e) => e[0]?.isIntersecting && fetchMore(), { rootMargin: "240px" });
    io.observe(el);
    return () => io.disconnect();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [q.hasNextPage, q.isFetchingNextPage]);
  useEffect(() => {
    if (folder === "favorites" && visible.length < MIN_VISIBLE) fetchMore();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [visible.length, q.hasNextPage, q.isFetchingNextPage]);

  const linkSearch = mailSearch(folder, peerId);
  const isDrafts = folder === "drafts";
  const refresh = () => {
    void qc.invalidateQueries({ queryKey: ["extMail"] });
    void qc.invalidateQueries({ queryKey: ["unifiedInbox"] });
  };

  return (
    <div className="flex h-full flex-col">
      <header className="shrink-0 border-b border-border/60 px-3 py-2.5">
        <div className="flex items-center justify-between gap-2">
          <Tabs
            tabs={[
              { key: "all", label: t("list.all") },
              { key: "unread", label: t("list.unread") },
            ]}
            active={unreadOnly ? "unread" : "all"}
            onChange={(k) => setUnreadOnly(k === "unread")}
          />
          <div className="flex shrink-0 items-center gap-1.5">
            <Link
              to={{ pathname: "/app/mail/compose", search: linkSearch }}
              title={tm("list.newMail.title")}
              className="inline-flex h-8 items-center gap-1.5 rounded-xl bg-gradient-to-br from-brand-from via-brand-mid to-brand-to px-2.5 text-xs font-semibold text-accent-fg shadow-[0_6px_20px_-6px_var(--color-accent)] transition-all hover:brightness-105 active:scale-[0.98]"
            >
              <PenSquare size={14} /> {tm("list.newMail.label")}
            </Link>
            {ext.accounts.some((a) => a.capabilities.send && a.status === "active") && (
              <Link
                to="/app/mail/ext-compose"
                title={t("list.newExternal")}
                aria-label={t("list.newExternal")}
                className="inline-flex h-8 items-center justify-center rounded-xl border border-border bg-surface px-2 text-fg transition-colors hover:bg-surface-2"
              >
                <Send size={14} />
              </Link>
            )}
            <IconButton onClick={refresh} title={tm("list.checkForNewMail")} aria-label={tm("list.checkForNewMail")} className="h-8 w-8">
              <RefreshCw size={15} className={q.isFetching ? "animate-spin" : undefined} />
            </IconButton>
          </div>
        </div>
        <input
          value={search}
          onChange={(e) => setSearch(e.target.value)}
          placeholder={t("list.search")}
          aria-label={t("list.search")}
          maxLength={200}
          className="mt-2 h-8 w-full rounded-lg border border-border bg-surface px-2.5 text-xs text-fg placeholder:text-muted focus:outline-none focus:ring-2 focus:ring-accent/40"
        />
        <div className="mt-2 flex flex-wrap items-center gap-2 text-[11px] text-muted">
          <span className="font-medium text-fg/70">
            {spec.label} · {t(`source.${source}`)}
          </span>
        </div>
      </header>

      <div className="min-h-0 flex-1 overflow-auto px-2 pb-3 pt-1">
        {q.isError && (
          <div className="flex flex-col items-center gap-2 px-6 py-12 text-center">
            <p className="text-sm text-muted">{t("list.loadError")}</p>
            <button type="button" className="text-xs font-medium text-accent" onClick={() => void q.refetch()}>
              {t("list.retry")}
            </button>
          </div>
        )}
        {!q.isLoading && !q.isError && visible.length === 0 && !q.isFetchingNextPage && (
          <EmptyState
            icon={folder === "favorites" ? <Star size={22} /> : <Inbox size={22} />}
            title={t("list.empty")}
            hint={folder === "archive" && source === "internal" ? t("list.archiveInternal") : t("list.emptyHint")}
          />
        )}
        {groups.map((g) => (
          <section key={g.label} className="mb-2">
            <h3 className="sticky top-0 z-10 -mx-2 mb-0.5 bg-surface/80 px-5 py-2 text-[11px] font-semibold uppercase tracking-wide text-muted backdrop-blur">
              {g.label}
            </h3>
            {g.items.map((it) => (
              <UnifiedRow key={`${it.source}:${it.id}`} item={it} search={linkSearch} drafts={isDrafts} nameOf={nameOf} noSubject={t("list.noSubject")} unknown={t("list.unknownSender")} />
            ))}
          </section>
        ))}
        <div ref={sentinel} className="h-4" />
        {q.hasNextPage && (
          <button type="button" onClick={fetchMore} className="mx-auto block py-2 text-[11px] text-muted hover:text-fg">
            {q.isFetchingNextPage ? "…" : t("list.loadMore")}
          </button>
        )}
      </div>
    </div>
  );
}

function UnifiedRow({
  item,
  search,
  drafts,
  nameOf,
  noSubject,
  unknown,
}: {
  item: UnifiedMailItem;
  search: string;
  drafts: boolean;
  nameOf: (id: string | null | undefined, fallback?: string | null) => string;
  noSubject: string;
  unknown: string;
}) {
  const external = item.source === "EXTERNAL";
  const pathname = external
    ? `/app/mail/ext/${item.id}`
    : drafts
      ? `/app/mail/compose/${item.id}`
      : `/app/mail/message/${item.id}`;
  const who = external ? item.from.name || item.from.address || unknown : nameOf(item.peerUserId, item.from.name) || unknown;
  return (
    <MailListRow to={{ pathname, search }}>
      <span aria-hidden className={`mt-3.5 h-2 w-2 shrink-0 rounded-full ${item.isRead ? "bg-transparent" : "bg-unread"}`} />
      <Avatar name={who} />
      <div className="min-w-0 flex-1">
        <div className="flex items-baseline justify-between gap-2">
          <span className={`truncate text-sm ${item.isRead ? "font-medium text-fg/90" : "font-semibold text-fg"}`} title={external ? item.from.address : undefined}>
            {who}
          </span>
          <span className="shrink-0 text-[11px] tabular-nums text-muted">{listTime(item.at)}</span>
        </div>
        <div className={`mt-0.5 truncate text-[13px] ${item.isRead ? "text-fg/80" : "font-semibold text-fg"}`}>{item.subject || noSubject}</div>
        {item.snippet && <div className="mt-0.5 truncate text-xs text-muted">{item.snippet}</div>}
        <div className="mt-1.5 flex items-center gap-1.5">
          <SourceBadge source={item.source} account={item.accountEmail} />
          {item.isStarred && <Star size={11} className="text-warning" fill="currentColor" />}
        </div>
      </div>
    </MailListRow>
  );
}
