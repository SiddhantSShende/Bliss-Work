import type { TFunction } from "i18next";
import { ApiError } from "@taskboard/shared";

/** auth-svc's machine-readable code for a rejected CAPTCHA (routes/captcha_service.py,
 *  rust-services/auth-svc/src/captcha.rs). It travels as `error.code` on a 400. */
export const CAPTCHA_INVALID = "CAPTCHA_INVALID";

/** An auth-svc build that predates `CAPTCHA_INVALID` rejects with a bare 400 and this message. */
const LEGACY_CAPTCHA_MESSAGE = /captcha/i;

function isCaptchaRejection(err: ApiError): boolean {
  if (err.status !== 400) return false;
  return err.domainCode === CAPTCHA_INVALID || (err.domainCode === undefined && LEGACY_CAPTCHA_MESSAGE.test(err.message));
}

export interface CreateOrgFailure {
  title: string;
  description?: string;
}

/** The form fields POST /auth/orgs validates, keyed by the request property the
 *  server names in `details.fields[].loc`. */
const FIELD_LABEL_KEYS: Record<string, string> = {
  orgName: "onboarding.orgNameLabel",
  displayName: "onboarding.yourNameLabel",
  email: "onboarding.emailLabel",
  password: "onboarding.passwordLabel",
};

/** `details.fields` as auth-svc's validation handler sends it (a pydantic-style
 *  list of `{loc, msg, type}`); anything else yields no lines. */
function fieldLines(details: Record<string, unknown> | undefined, t: TFunction): string[] {
  const fields = details?.["fields"];
  if (!Array.isArray(fields)) return [];
  const lines: string[] = [];
  for (const f of fields) {
    if (!f || typeof f !== "object") continue;
    const { loc, msg } = f as { loc?: unknown; msg?: unknown };
    if (typeof msg !== "string" || msg === "") continue;
    const name = Array.isArray(loc) ? loc[loc.length - 1] : undefined;
    const labelKey = typeof name === "string" ? FIELD_LABEL_KEYS[name] : undefined;
    // pydantic prefixes a custom validator's text with "Value error, " — noise to a person.
    const text = msg.replace(/^Value error, /, "");
    lines.push(labelKey ? `${t(labelKey)}: ${text}` : text);
  }
  return lines.slice(0, 4);
}

/**
 * What to tell the person whose "create organization" request failed.
 *
 * Decided from the server's code and status, never from the status alone: a
 * 400 is a CAPTCHA rejection only when it says so (`CAPTCHA_INVALID`, or — for
 * a build that predates the code — the captcha message). Treating every 400 as
 * "incorrect security check" made an unrelated rejection indistinguishable from
 * a mistyped CAPTCHA.
 */
export function describeCreateOrgError(err: unknown, t: TFunction): CreateOrgFailure {
  if (!(err instanceof ApiError)) {
    return { title: t("onboarding.errors.couldNotCreateOrg"), description: err instanceof Error ? err.message : undefined };
  }
  if (isCaptchaRejection(err)) {
    return {
      title: t("onboarding.errors.incorrectSecurityCheckTitle"),
      description: t("onboarding.errors.incorrectSecurityCheckDescription"),
    };
  }
  switch (err.status) {
    case 401:
      return { title: t("login.errors.invalidCredentials") };
    case 409:
      return { title: t("onboarding.errors.orgNameUnavailable") };
    case 422: {
      const lines = fieldLines(err.details, t);
      return { title: t("onboarding.errors.checkDetailsTitle"), description: lines.length ? lines.join("\n") : err.message };
    }
    case 429:
      return {
        title: t("login.errors.tooManyAttemptsTitle"),
        description: t("login.errors.tooManyAttemptsDescription"),
      };
    default:
      return { title: t("onboarding.errors.couldNotCreateOrg"), description: err.message };
  }
}
