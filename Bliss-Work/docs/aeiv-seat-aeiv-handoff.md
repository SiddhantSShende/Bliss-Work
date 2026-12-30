# Handoff for the AEIV repository: what AEIV must do to meet the canonical add-seats contract

Written in the BlissWork repository because AEIV is a separate application on another VM that this session could not read or change. This is a
specification and a test list, not AEIV code: nothing of AEIV's backend is copied here, and nothing below has been implemented or verified on
the AEIV side. The matching AEIV-repo report (`docs/blisswork-integration/FINAL_SEAT_REMEDIATION.md`) has **not** been written by this session.

**Audience:** the engineers who own the AEIV repository (a separate application on another VM). **Status (2026-12-30):** unchanged specification; whether AEIV implemented any of it is **Unverified** from this repository. Context: wire contract `aeiv-seat-contract-reconciliation-final.md` section 3, BlissWork's implementation and acknowledgement vocabulary `aeiv-seat-final-remediation.md` sections 4-6, operator view `aeiv-seat-purchase.md`. The acknowledgement table in B is intentionally repeated from the remediation record (section 5) so that this specification can be handed to the AEIV repository on its own; if they differ, section 5 of the remediation record (the code's vocabulary, `events.ack_status`) wins.

Source of truth for both sides: `services/auth-svc/tests/fixtures/aeiv_seat_contract_vectors.json` in the BlissWork repo.
SHA-256 at the time of writing: `2034fa1be2f887e434d646ab27190e626eb0b8565b7b9e09dc8bd59125904e54`. Commit the **identical** file in the AEIV repo
and make AEIV's tests assert it; compare hashes, not filenames.

## A. Emit the full `change_payment` (events.ts / seats.ts)

Verified against the archived AEIV source (base `6834b84`, 2026-12-22 07:56): AEIV already emits `reference`, `status`, `amount_minor`, `currency`,
`operation_id`, `checkout_reference`, `paid_at`, `invoice_number`, `previous_quantity`, `new_quantity`. It does **not** emit:

| Field | Required content |
|---|---|
| `additional_qty` | the seats bought (= the token's `additional_qty` = seat change `addQty`); `new_quantity = previous_quantity + additional_qty` |
| `checkout_request_id` | the `jti` of the hand-over token that **created** the purchase, persisted on the seat change when the token is spent (today the jti is not stored on the seat change) |
| `period_start`, `period_end` | the billing period the buyer paid for (the seat change already stores `periodStart`/`periodEnd` from the quote). Use these, **not** the live subscription row: an emission deferred past a renewal must not attach the next period. The snapshot the change rides on must carry the same period |

Add all of them to `ChangePaymentFacts` and to the `eventProblems` validator (arithmetic, 32-hex `checkout_request_id`, ISO UTC periods).
`paid_at` stays AEIV's recording time (document it; it is not Razorpay's `captured_at`). Remove or restrict `plan()`'s bare quantity
announcement (`qtyChanged && freshSeats.length === 0`) to **decreases**: an evidence-free increase must never be emitted.

## B. Interpret BlissWork's acknowledgement (dispatch.ts)

BlissWork answers every **stored** event with HTTP 200 and `{"received": true}` (a 4xx would park the event as dead). The only statement of
what became of it is the header `X-BlissWork-Event-Status` (+ diagnostic `X-BlissWork-Event-Outcome`). In the archived `dispatch.ts`, `classify()`
treats any 2xx as `delivered` and never reads headers, so a refused seat purchase would be recorded as delivered. Required:

| `X-BlissWork-Event-Status` | Meaning | AEIV outbox behaviour |
|---|---|---|
| `applied` | evidence accepted; for a `change_payment` event the seats were granted by this delivery | delivered |
| `duplicate` | already applied / superseded; nothing granted again | delivered |
| `received` | stored, not applied yet | keep pending; re-deliver later (BlissWork finishes it on re-delivery or on its worker); alert if it persists |
| `conflict` | refused: mismatch | park for investigation; **recoverable** by re-delivering the same event id after the cause is fixed, or by BlissWork's operator reprocess; never by a new event id |
| `orphaned` | no matching organisation / purchase | park and alert |
| `failed` | BlissWork's own failure | retry per the existing back-off policy |

Rules: validate the value against exactly this list; a **missing, empty, unknown or malformed** header on a response to an event carrying
`change_payment` is **not** delivered (treat as `received`/ambiguous and keep pending, alert); non-seat events keep the existing 2xx behaviour
(compatibility) but an explicit `conflict` / `orphaned` / `failed` header on them must also not be recorded as success. HTTP 400/401/410/413/422
stay permanent, 5xx/network/timeout stay retryable. Never mark a seat purchase "completed" from a receipt alone.

## C. Tests AEIV must carry (the BlissWork side has the mirror tests)

HTTP 200 with each of the six statuses; HTTP 500; missing header; empty header; unknown header; malformed body; network timeout; replay of a
`conflict` event id after correction; the golden `change_payment` and the 10+ invalid variants; period substitution (deferred emission);
duplicate event id; same `operation_id` under a new event id; out-of-order `version`; complimentary and unknown organisations.

## D. Cross-system run (needs both real implementations on one machine)

1. BlissWork's real `mint_handover_token` → AEIV's real verifier. **Done here**: 15 variants, results in `docs/aeiv-seat-final-remediation.md` §9.
2. AEIV's real emitter → BlissWork's real receiver → member limit, duplicate delivery, conflict, correction, reprocess, exactly one increase.
   **Not done**: needs the implemented AEIV source and a database for it; the archive on the BlissWork VM is the pre-implementation snapshot.

**Last verified:** 2026-12-30: fixture path and SHA-256 re-computed against the working tree (`2034fa1b…4e54`, unchanged); AEIV-side statements carried from the 2026-12-22 archive.
