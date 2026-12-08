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
import { Globe2, Building2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Badge } from "@taskboard/ui";
import type { MailSource } from "@taskboard/shared";

/**
 * The mark that tells BlissWork's own mail from a connected mailbox's.
 *
 * Driven by the server's `source`, which is decided by where a message was
 * stored — not by looking at its addresses — so a message from a colleague that
 * arrived through an external account is still, correctly, External.
 */
export function SourceBadge({
  source,
  account,
  compact = false,
}: {
  source: MailSource;
  /** The connected mailbox's address, shown for External. */
  account?: string;
  compact?: boolean;
}) {
  const { t } = useTranslation("extmail");
  const external = source === "EXTERNAL";
  const label = external ? t("badge.external") : t("badge.internal");
  return (
    <Badge
      tone={external ? "warning" : "accent"}
      title={external && account ? `${label} · ${account}` : label}
      data-source={source}
    >
      {external ? <Globe2 size={10} /> : <Building2 size={10} />}
      {!compact && label}
      {external && account && !compact && <span className="max-w-[9rem] truncate font-normal opacity-80">· {account}</span>}
    </Badge>
  );
}
