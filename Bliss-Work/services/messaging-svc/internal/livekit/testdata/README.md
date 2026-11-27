# Real LiveKit payloads

Captured on 2026-11-26 from a throwaway `livekit-server` v1.13.5 (the version production pins) on loopback, with real
`server-sdk-go` participants — not hand-written. The scenarios, in order: host and guest join; the host disconnects deliberately and
reconnects a second later (the client's scheduled token refresh); the guest process is `kill -9`'d (SFU detected it after 20.3 s);
the host leaves (`room_finished` arrived 19.55 s later, `departureTimeout: 20`).

What they pin down, which the lifecycle fix depends on and which was previously assumed:

* `createdAt` is a QUOTED int64 in unix seconds; participant `state` is the enum NAME (`ACTIVE`, `DISCONNECTED`).
* On a deliberate refresh reconnect, `participant_left` (old sid) is delivered BEFORE `participant_joined` (new sid).
* `ListParticipants` of a room that no longer exists is `200 {"participants":[]}`, not an error.

Same files, byte for byte, in `rust-services/messaging-svc/tests/fixtures/` (the contract script checks they are identical).
The throwaway server's TURN password was removed from `room_finished`. Keys used: `APIfixturekey` / a public test secret.
