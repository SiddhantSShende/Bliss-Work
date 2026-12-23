import { useTranslation } from "react-i18next";
import { Card } from "@taskboard/ui";
import { LegalLinks } from "./LegalLinks";

/**
 * Plain-language disclosure for everything that can lead to a purchase (Microsoft Store policy 10.8.4 / MSA-17):
 * who sells, where checkout happens, that paid plans renew until cancelled, how to cancel, what happens when a
 * trial or subscription ends, and where the Terms and Privacy Policy are.
 *
 * It states NO price: BlissWork does not own prices (AEIV prices on its own site, server-side) and the repository
 * holds none, so inventing a figure here would be a false statement. The seller's checkout page shows the price.
 *
 * `seller` is the server's own `billedBy` ("AEIV Global"), the same source the "Billed by" badge uses.
 */
export function BillingDisclosure({ seller }: { seller: string }) {
  const { t } = useTranslation("subscription");
  // The button names come from the same keys the buttons use, so the sentences can never name a button that isn't there.
  const labels = {
    upgrade: t("actions.upgrade"),
    renew: t("actions.renew"),
    addSeats: t("actions.addSeats"),
    manage: t("actions.manage"),
    history: t("actions.history"),
  };
  return (
    <Card className="p-4">
      <section aria-labelledby="billing-disclosure-title" className="space-y-2 text-sm text-muted">
        <h2 id="billing-disclosure-title" className="text-sm font-semibold text-fg">
          {t("disclosure.title")}
        </h2>
        <p>{t("disclosure.seller", { seller })}</p>
        <p>{t("disclosure.checkout", labels)}</p>
        <p>{t("disclosure.renewal")}</p>
        <p>{t("disclosure.cancel", labels)}</p>
        <p>{t("disclosure.afterExpiry")}</p>
        <LegalLinks className="pt-1" />
      </section>
    </Card>
  );
}
