import { useState } from "react";
import { Check, Eye, EyeOff, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Input } from "@taskboard/ui";
import { checkPassword, passwordStrength, STRENGTH_LABEL_KEYS } from "../lib/password";

const BAR = ["bg-danger", "bg-danger", "bg-warning", "bg-accent", "bg-success"];

/** Password input with a live strength meter and the enforced requirements. */
export function PasswordField({
  value,
  onChange,
  show: showRequirements = true,
  ariaLabel,
}: {
  value: string;
  onChange: (v: string) => void;
  show?: boolean;
  /** Accessible name, for a use that is not already inside a `<label>`/`Field`. */
  ariaLabel?: string;
}) {
  const { t } = useTranslation("account");
  const [reveal, setReveal] = useState(false);
  const check = checkPassword(value);
  const { score } = passwordStrength(value);
  const label = t(`account:passwordField.strength.${STRENGTH_LABEL_KEYS[score]}`);

  return (
    <div className="flex flex-col gap-2">
      <div className="relative">
        <Input
          type={reveal ? "text" : "password"}
          value={value}
          onChange={(e) => onChange(e.target.value)}
          placeholder="••••••••"
          // A NEW password: tells the browser/password manager to offer a generated one and to
          // save it, and stops it autofilling the saved current password here (WCAG 1.3.5 / 3.3.8).
          autoComplete="new-password"
          aria-label={ariaLabel}
          className="pr-10"
          required
          minLength={10}
          aria-invalid={value.length > 0 && !check.ok}
          // We draw our own show/hide button below; tell the stylesheet to suppress
          // the browser's native reveal control (Edge) so only one eye is shown.
          data-custom-reveal=""
        />
        <button
          type="button"
          onClick={() => setReveal((r) => !r)}
          className="absolute right-2.5 top-1/2 -translate-y-1/2 rounded-md p-1 text-muted hover:text-fg"
          title={reveal ? t("account:passwordField.hidePassword") : t("account:passwordField.showPassword")}
          aria-label={reveal ? t("account:passwordField.hidePassword") : t("account:passwordField.showPassword")}
          aria-pressed={reveal}
        >
          {reveal ? <EyeOff size={16} aria-hidden /> : <Eye size={16} aria-hidden />}
        </button>
      </div>

      {value.length > 0 && (
        <>
          <div className="flex items-center gap-2">
            <div className="flex h-1.5 flex-1 gap-1">
              {[0, 1, 2, 3].map((i) => (
                <span
                  key={i}
                  className={`flex-1 rounded-bar transition-colors ${
                    i < score ? BAR[score] : "bg-border"
                  }`}
                />
              ))}
            </div>
            <span className="w-14 text-right text-[11px] font-medium text-muted">{label}</span>
          </div>

          {showRequirements && (
            <ul className="flex flex-col gap-0.5 text-[12px]">
              <Req ok={check.minLen}>{t("account:passwordField.requirements.minLength")}</Req>
              <Req ok={check.letter}>{t("account:passwordField.requirements.letter")}</Req>
              <Req ok={check.digit}>{t("account:passwordField.requirements.digit")}</Req>
              <Req ok={check.special}>{t("account:passwordField.requirements.special")}</Req>
            </ul>
          )}
        </>
      )}
    </div>
  );
}

function Req({ ok, children }: { ok: boolean; children: React.ReactNode }) {
  return (
    <li className={`flex items-center gap-1.5 ${ok ? "text-success" : "text-muted"}`}>
      {ok ? <Check size={13} /> : <X size={13} />}
      {children}
    </li>
  );
}
