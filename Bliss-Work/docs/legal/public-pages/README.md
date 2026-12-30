# Public legal pages (staged sources and published copies)

Audience: engineers and owners preparing the Microsoft Store submission. Purpose: explain where the static privacy/terms/DPA pages come from, how they are checked, how they are published and what is still owed.

**Status (updated 2026-12-30): PUBLISHED ON THE APP HOST per the retirement record; re-verify live.** The staged files in this directory are the verified-verbatim source; identical copies ship from `apps/web/public/{privacy,terms,dpa}/index.html` (tracked), Caddy rewrites `/privacy`, `/terms`, `/dpa` to the trailing-slash form (`infra/caddy/Caddyfile.internal`, "6b) Public legal pages"), and `packages/shared/src/legal.ts` `LEGAL_URLS` points at `https://app.blissworknetwork.com/{privacy,terms,dpa}`. Per [../../operations/RNRTECHS_DOMAIN_RETIREMENT_2026-12-29.md](../../operations/RNRTECHS_DOMAIN_RETIREMENT_2026-12-29.md) §10.4 the three pages were copied into the live `web_dist` volume and returned HTTP 200 with their own content on 2026-12-29. **Live state not re-checked on 2026-12-30 (no network); Unverified today.** Already-shipped clients keep the old apex links, which still have no pages (website owner action). Earlier text in this file (written 2026-12-29 before publication) said "STAGED, nothing deployed"; that is superseded.

## Why these exist

On 2026-12-29 the live marketing site (`https://blissworknetwork.com`) was checked: its bundle defines only the routes `/`, `/about`, `/architect`, `/userflow` and contains **no privacy policy, terms or DPA text**. `/privacy`, `/terms`, `/dpa`, `/security`, `/support` and `/about` all return HTTP 200 with a byte-identical copy of the home page shell. The app host (`https://app.blissworknetwork.com`) does the same for every path, including a nonexistent one. So a Microsoft Store reviewer (or a "returns 200" script) following the privacy link used by every client (`packages/shared/src/legal.ts`) reaches a page that does not contain a privacy policy. Microsoft requires a working privacy-policy URL for an app that handles personal data, so this is a certification risk **independent of the domain retirement**.

## What these files are

`privacy/index.html`, `terms/index.html`, `dpa/index.html` are the reviewed **v2.0 (23 December 2026)** texts in `docs/legal/BlissWork-*.txt`, converted to static HTML by `scripts/legal/render-public-pages.py`. The conversion changes **no wording**: every run checks that the visible text of each page equals the source text character for character (whitespace, rule lines and list markers aside) and aborts otherwise (`--check` re-verifies the staged files; tampering with the renderer was tested and is caught). Pages are plain HTML + inline CSS, no JavaScript, no images, no external requests; one `<h1>`, ordered headings, `lang="en"`, a skip link, labelled navigation, text contrast of at least 7:1. They allow the app's CSP (`style-src 'unsafe-inline'`).

There is **no support page**. The repository contains no approved public support content (see decisions below), and inventing publisher or contact details is not acceptable.

## Owner decisions required before anything is published

1. **Approve publication of the v2.0 texts as written.** (Pages were published on the app host on 2026-12-29 before this approval was recorded here; **OWNER confirmation still outstanding**.) Publishing a privacy policy and terms is a legal commitment (they name AEIV Global Private Limited and describe Windows activity capture, retention, sub-processors). `docs/legal/LEGAL_IDENTITY_AND_STORE_BLOCKERS.md` calls v2.0 the reviewed source text but records that its publication was never done. Counsel/owners must confirm.
2. **Which host is the official legal/website host.** (Resolved in code 2026-12-29: the app host; `LEGAL_URLS` updated. Still open for the marketing apex: the website repository must add the pages or stop being linked.) Your instruction names `https://app.blissworknetwork.com/{privacy,support}`. Today every client links `https://blissworknetwork.com/{privacy,terms,dpa}` (`legal.ts`). Pick one, publish there, and set `LEGAL_URLS` to match (clients ship the value, so changing it needs new builds; keeping the existing apex URLs needs none).
3. **The public contact mailbox.** The v2.0 texts and `legal.ts` name `siddhant.shende@consultrnr.com`, a named individual on a third-party domain. `docs/legal/LEGAL_IDENTITY_AND_STORE_BLOCKERS.md` lists `support@blissworknetwork.com` as a candidate. A support page cannot be written until a support address (and any hours/response commitments) is decided; the privacy and DPA texts would also need that edit and a new version number.
4. **Version/date.** If the text changes for decision 3, bump "Version" and "Last updated" in the source `.txt`, regenerate, and re-approve.

## How to publish or re-publish (each needs explicit approval)

**Option A, on the app host (done 2026-12-29; re-run after any text change).** nginx already uses `try_files $uri $uri/ /index.html`, and the web image copies `apps/web/dist` (which includes `public/`) into the container, so a real directory wins over the single-page-app fallback and `/privacy` redirects to `/privacy/`:

```bash
cd Bliss-Work
python3 scripts/legal/render-public-pages.py --check
cp -r docs/legal/public-pages/privacy docs/legal/public-pages/terms docs/legal/public-pages/dpa apps/web/public/
# build + release the web image the normal way (a production deploy: needs approval), then verify:
curl -sI https://app.blissworknetwork.com/privacy/ | head -1     # expect 200
curl -s  https://app.blissworknetwork.com/privacy/ | grep -c '<h1>BlissWork Privacy Policy</h1>'   # expect 1
cmp <(curl -s https://app.blissworknetwork.com/privacy/) <(curl -s https://app.blissworknetwork.com/nonexistent-xyz)   # must DIFFER
```

The app host sends `X-Robots-Tag: noindex` (by design, it is an authenticated app); that is acceptable for Partner Center but means search engines will not list these pages.

**Option B, on the marketing host.** Copy the three directories into the site root of the host that serves `https://blissworknetwork.com` (a shared nginx edge, not operated from this repository) and verify the same three checks. If its config has a single-page-app fallback it must be `try_files $uri $uri/ /index.html`. The website's own repository should then add the pages to its source so the next deploy does not remove them.

## Verification still owed after publishing

Each URL returns 200 with its own content over HTTPS (not the shell), keyboard navigation and a screen-reader pass, then enter the URLs in Partner Center. Do not enter a URL there before it passes.

## Regeneration and drift guards

`python3 scripts/legal/render-public-pages.py --check` (run 2026-12-30: "3 page(s) current and text-identical to the sources"). `scripts/check_retired_domains_test.py` (CI job `retired-domains` in `.github/workflows/ci.yml`) fails if the staged pages are stale or not verbatim, if the `apps/web/public` copies differ, or if a client legal link stops pointing at a page that exists. A text change needs: edit `docs/legal/BlissWork-*.txt` (bump Version/Last updated), regenerate, copy to `apps/web/public/`, release the web image.

## Related documentation

[../LEGAL_IDENTITY_AND_STORE_BLOCKERS.md](../LEGAL_IDENTITY_AND_STORE_BLOCKERS.md) (owner decisions, I-5 contact mailbox, I-7 URLs) · [../../operations/MICROSOFT_STORE_READINESS.md](../../operations/MICROSOFT_STORE_READINESS.md) · [../../operations/RNRTECHS_DOMAIN_RETIREMENT_2026-12-29.md](../../operations/RNRTECHS_DOMAIN_RETIREMENT_2026-12-29.md).

Last verified 2026-12-30 (repository state; live site not reachable from this work).
