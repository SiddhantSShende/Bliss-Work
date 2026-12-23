import { Trans, useTranslation } from "react-i18next";
import { LEGAL_URLS } from "@taskboard/shared";

/**
 * Public legal documents, reachable without signing in (MSA-14 / Store policy
 * 10.5.1): rendered by AuthLayout under every signed-out screen and by Settings.
 *
 * Plain anchors on purpose. In a browser `target="_blank"` opens a tab; in the
 * Electron build the main process turns the same click into
 * `shell.openExternal` after the https-only allow-list
 * (apps/desktop/src/main/harden.ts `setWindowOpenHandler`), so the app window
 * is never navigated away. The visually hidden suffix tells screen-reader users
 * the link leaves the app.
 */
const linkClass = "font-medium text-accent-ink hover:underline focus-visible:underline";

function LegalAnchor({ href, children }: { href: string; children?: React.ReactNode }) {
  const { t } = useTranslation("legal");
  return (
    <a href={href} target="_blank" rel="noopener noreferrer" className={linkClass}>
      {children}{" "}
      <span className="sr-only">{t("links.opensInBrowser")}</span>
    </a>
  );
}

/** Privacy Policy + Terms of Service as a labelled navigation landmark. */
export function LegalLinks({ className }: { className?: string }) {
  const { t } = useTranslation("legal");
  return (
    <nav aria-label={t("nav.label")} className={className}>
      <ul className="flex flex-wrap items-center justify-center gap-x-4 gap-y-1 text-xs text-muted">
        <li>
          <LegalAnchor href={LEGAL_URLS.privacyPolicy}>{t("links.privacyPolicy")}</LegalAnchor>
        </li>
        <li>
          <LegalAnchor href={LEGAL_URLS.termsOfService}>{t("links.termsOfService")}</LegalAnchor>
        </li>
      </ul>
    </nav>
  );
}

/** "By continuing you agree to …" sentence for the screens that create an account. */
export function SignupLegalNotice({ className }: { className?: string }) {
  return (
    <p className={className ?? "text-center text-xs text-muted"}>
      <Trans
        i18nKey="legal:agreement"
        components={{
          terms: <LegalAnchor href={LEGAL_URLS.termsOfService} />,
          privacy: <LegalAnchor href={LEGAL_URLS.privacyPolicy} />,
        }}
      />
    </p>
  );
}
