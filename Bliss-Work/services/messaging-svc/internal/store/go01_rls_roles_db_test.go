package store

// GO-01 round 3 — migration 0053, tested AT THE DATABASE under the real application role
// (messaging_user: NOSUPERUSER, NOBYPASSRLS; lifecycleStore refuses anything else), with raw
// SQL so the application layer cannot be what makes it pass.
//
// "Actors" below are the app.* settings a request transaction would carry:
//   host          roster HOST, hosting org
//   guest         roster PARTICIPANT, OTHER org (cross-org guest)
//   organizer-off created_by of the call but not on the roster
//   admin         hosting-org org_admin, not on the roster (app.org_admin = on)
//   colleague     ordinary hosting-org member, not on the roster
//   foreignAdmin  org_admin of ANOTHER org presenting the host's call id
//   chanMember    member of the CHANNEL call's channel, not on the roster

import (
	"context"
	"crypto/sha256"
	"errors"
	"fmt"
	"os"
	"strings"
	"testing"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
	"github.com/task-board/messaging-svc/migrations"
)

type rlsWorld struct {
	m            endedMeeting
	recID        string
	organizerOff string
	chanMember   string
	channelID    string
	channelCall  string
	otherOrg     string
	otherUser    string
}

func seedRLSWorld(t *testing.T, s *Store) rlsWorld {
	t.Helper()
	ctx := context.Background()
	w := rlsWorld{m: seedEndedMeeting(t, s)}
	w.recID = seedReadyRecording(t, s, w.m)
	w.organizerOff = uuid.Must(uuid.NewV7()).String()
	w.chanMember = uuid.Must(uuid.NewV7()).String()
	w.channelID = uuid.Must(uuid.NewV7()).String()
	w.channelCall = uuid.Must(uuid.NewV7()).String()
	w.otherOrg = uuid.Must(uuid.NewV7()).String()
	w.otherUser = uuid.Must(uuid.NewV7()).String()
	if _, err := s.AppendCallChat(ctx, w.m.hostOrg, w.m.host, w.m.id, "", "chat line", 0); err != nil {
		t.Fatalf("seed chat: %v", err)
	}
	if _, err := s.AppendCallNote(ctx, w.m.hostOrg, w.m.host, w.m.id, "", "a note", 0); err != nil {
		t.Fatalf("seed note: %v", err)
	}
	// A second hosting-org call organised by `organizerOff`, who is NOT on its roster.
	err := s.withBypass(ctx, func(tx pgx.Tx) error {
		if _, err := tx.Exec(ctx, `UPDATE calls SET created_by = $2 WHERE id = $1`, w.m.id, w.organizerOff); err != nil {
			return err
		}
		// organizer-off is the organizer of the main meeting now; the host stays on the roster.
		if _, err := tx.Exec(ctx, `INSERT INTO channels (id, org_id, name, created_by) VALUES ($1,$2,'general',$3)`,
			w.channelID, w.m.hostOrg, w.m.host); err != nil {
			return err
		}
		for _, u := range []string{w.m.host, w.chanMember} {
			if _, err := tx.Exec(ctx, `INSERT INTO channel_members (channel_id, org_id, user_id) VALUES ($1,$2,$3)`,
				w.channelID, w.m.hostOrg, u); err != nil {
				return err
			}
		}
		_, err := tx.Exec(ctx, `
			INSERT INTO calls (id, org_id, kind, channel_id, title, created_by, scheduled_at, status)
			VALUES ($1, $2, 'CHANNEL', $3, 'standup', $4, now() + interval '1 hour', 'SCHEDULED')`,
			w.channelCall, w.m.hostOrg, w.channelID, w.m.host)
		return err
	})
	if err != nil {
		t.Fatalf("seed rls world: %v", err)
	}
	return w
}

type actor struct {
	name  string
	org   string
	user  string
	admin bool
}

func (w rlsWorld) actors() map[string]actor {
	return map[string]actor{
		"host":         {"host", w.m.hostOrg, w.m.host, false},
		"guest":        {"guest", w.m.guestOrg, w.m.guest, false},
		"organizerOff": {"organizerOff", w.m.hostOrg, w.organizerOff, false},
		"admin":        {"admin", w.m.hostOrg, w.m.colleague, true},
		"colleague":    {"colleague", w.m.hostOrg, w.m.colleague, false},
		"foreignAdmin": {"foreignAdmin", w.otherOrg, w.otherUser, true},
		"foreignUser":  {"foreignUser", w.otherOrg, w.otherUser, false},
		"chanMember":   {"chanMember", w.m.hostOrg, w.chanMember, false},
	}
}

// asActor runs fn in a transaction carrying exactly the settings a request would, then ROLLS BACK
// so a test's DML never persists.
func asActor(t *testing.T, s *Store, a actor, fn func(tx pgx.Tx)) {
	t.Helper()
	ctx := context.Background()
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = tx.Rollback(ctx) }()
	if err := setCallerGUC(ctx, tx, a.org, a.user); err != nil {
		t.Fatal(err)
	}
	if a.admin {
		if _, err := tx.Exec(ctx, `SELECT set_config('app.org_admin', 'on', true)`); err != nil {
			t.Fatal(err)
		}
	}
	fn(tx)
}

func go01Count(t *testing.T, tx pgx.Tx, q string, args ...any) int {
	t.Helper()
	var n int
	if err := tx.QueryRow(context.Background(), `SELECT count(*) FROM (`+q+`) x`, args...).Scan(&n); err != nil {
		t.Fatalf("%s: %v", q, err)
	}
	return n
}

// SELECT matrix: who can read which table's rows.
func TestGO01_RLS_SelectMatrix(t *testing.T) {
	s := lifecycleStore(t)
	w := seedRLSWorld(t, s)

	type tbl struct{ name, q string }
	tbls := []tbl{
		{"calls(meeting)", `SELECT 1 FROM calls WHERE id = '` + w.m.id + `'`},
		{"calls(channel call)", `SELECT 1 FROM calls WHERE id = '` + w.channelCall + `'`},
		{"call_recordings", `SELECT 1 FROM call_recordings WHERE call_id = '` + w.m.id + `'`},
		{"call_chat_messages", `SELECT 1 FROM call_chat_messages WHERE call_id = '` + w.m.id + `'`},
		{"call_notes", `SELECT 1 FROM call_notes WHERE call_id = '` + w.m.id + `'`},
	}
	// want[actor][table] = rows visible (the seeds hold exactly one row per table).
	want := map[string][]int{
		//             meeting chanCall rec chat note
		"host":         {1, 1, 1, 1, 1}, // roster HOST; creator of the channel call
		"guest":        {1, 0, 1, 1, 1}, // cross-org roster guest: the meeting and its content, nothing else
		"organizerOff": {1, 0, 1, 1, 1}, // organizer without a roster seat
		"admin":        {1, 1, 1, 1, 1}, // hosting-org admin (app.org_admin)
		"colleague":    {0, 0, 0, 0, 0}, // the reported GO-01 case: same org, not involved
		"foreignAdmin": {0, 0, 0, 0, 0}, // an admin of a DIFFERENT org gets nothing
		"foreignUser":  {0, 0, 0, 0, 0},
		"chanMember":   {0, 1, 0, 0, 0}, // channel member sees (and may join) the channel call row only
	}
	for who, exp := range want {
		a := w.actors()[who]
		t.Run(who, func(t *testing.T) {
			asActor(t, s, a, func(tx pgx.Tx) {
				for i, tb := range tbls {
					if got := go01Count(t, tx, tb.q); got != exp[i] {
						t.Errorf("%s as %s: %d rows, want %d", tb.name, who, got, exp[i])
					}
				}
			})
		})
	}
}

// Without the admin setting, the admin's USER is just a colleague — the flag, not the identity, is the grant,
// and it only counts for the hosting org.
func TestGO01_RLS_AdminFlagOnlyCountsForTheHostingOrg(t *testing.T) {
	s := lifecycleStore(t)
	w := seedRLSWorld(t, s)
	noFlag := w.actors()["admin"]
	noFlag.admin = false
	asActor(t, s, noFlag, func(tx pgx.Tx) {
		if n := go01Count(t, tx, `SELECT 1 FROM call_recordings`); n != 0 {
			t.Errorf("same user without app.org_admin saw %d recordings, want 0", n)
		}
	})
	// A forged flag with the WRONG org: app.org_id is not the call's host org.
	asActor(t, s, w.actors()["foreignAdmin"], func(tx pgx.Tx) {
		if n := go01Count(t, tx, `SELECT 1 FROM calls`); n != 0 {
			t.Errorf("foreign admin saw %d calls, want 0", n)
		}
	})
}

// Write paths. INSERT/UPDATE/DELETE on the content tables are server-only except a roster member's OWN transcript line.
func TestGO01_RLS_WritesAreNarrow(t *testing.T) {
	s := lifecycleStore(t)
	w := seedRLSWorld(t, s)
	ctx := context.Background()
	w2 := w.actors()

	insertChat := func(tx pgx.Tx, sender string) error {
		_, err := tx.Exec(ctx, `
			INSERT INTO call_chat_messages (id, call_id, org_id, sender_id, client_entry_id, body_enc, sent_at)
			VALUES ($1, $2, $3, $4, 'x', '\x00'::bytea, now())`,
			uuid.Must(uuid.NewV7()).String(), w.m.id, w.m.hostOrg, sender)
		return err
	}
	// Roster member, own line: allowed (the unchanged 0029 write rule).
	asActor(t, s, w2["host"], func(tx pgx.Tx) {
		if err := insertChat(tx, w.m.host); err != nil {
			t.Errorf("roster member inserting own line: %v", err)
		}
	})
	// Roster member, someone else's name: refused.
	asActor(t, s, w2["host"], func(tx pgx.Tx) {
		if err := insertChat(tx, w.m.guest); err == nil {
			t.Error("roster member inserted a line in another user's name")
		}
	})
	// Organizer / admin who were not in the meeting cannot write into its record.
	for _, who := range []string{"organizerOff", "admin", "colleague"} {
		asActor(t, s, w2[who], func(tx pgx.Tx) {
			if err := insertChat(tx, w2[who].user); err == nil {
				t.Errorf("%s (not on the roster) inserted a transcript line", who)
			}
		})
	}
	// UPDATE and DELETE on content: nobody under a request identity, not even a roster member / the organizer / the admin.
	for _, who := range []string{"host", "guest", "organizerOff", "admin"} {
		asActor(t, s, w2[who], func(tx pgx.Tx) {
			for _, q := range []string{
				`UPDATE call_chat_messages SET body_enc = '\x01'::bytea`,
				`DELETE FROM call_chat_messages`,
				`UPDATE call_notes SET body_enc = '\x01'::bytea`,
				`DELETE FROM call_notes`,
				`UPDATE call_recordings SET status = 'FAILED'`,
				`DELETE FROM call_recordings`,
			} {
				ct, err := tx.Exec(ctx, q)
				if err == nil && ct.RowsAffected() != 0 {
					t.Errorf("%s: %q changed %d rows, want 0", who, q, ct.RowsAffected())
				}
			}
		})
	}
	// Recording INSERT is server-only.
	asActor(t, s, w2["host"], func(tx pgx.Tx) {
		_, err := tx.Exec(ctx, `
			INSERT INTO call_recordings (id, call_id, org_id, egress_id, status)
			VALUES ($1, $2, $3, 'e', 'READY')`, uuid.Must(uuid.NewV7()).String(), w.m.id, w.m.hostOrg)
		if err == nil {
			t.Error("a request identity inserted a call_recordings row")
		}
	})
	// calls: an unrelated colleague can neither update nor delete the meeting row; a roster member can still update it
	// (the application guards WHO may) but never move it to another org.
	asActor(t, s, w2["colleague"], func(tx pgx.Tx) {
		for _, q := range []string{`UPDATE calls SET title = 'hijack'`, `DELETE FROM calls`} {
			ct, err := tx.Exec(ctx, q)
			if err == nil && ct.RowsAffected() != 0 {
				t.Errorf("colleague: %q changed %d rows, want 0", q, ct.RowsAffected())
			}
		}
	})
	asActor(t, s, w2["host"], func(tx pgx.Tx) {
		if _, err := tx.Exec(ctx, `UPDATE calls SET org_id = $1 WHERE id = $2`, w.otherOrg, w.m.id); err == nil {
			t.Error("host moved a call to another org (WITH CHECK must stay org-only)")
		}
	})
	// INSERT calls: hosting org only.
	asActor(t, s, w2["foreignUser"], func(tx pgx.Tx) {
		_, err := tx.Exec(ctx, `
			INSERT INTO calls (id, org_id, kind, title, created_by, status) VALUES ($1,$2,'MEETING','x',$3,'SCHEDULED')`,
			uuid.Must(uuid.NewV7()).String(), w.m.hostOrg, w.otherUser)
		if err == nil {
			t.Error("a foreign-org identity inserted a call into the host org")
		}
	})
}

// The application surfaces, end to end, under the real role: metadata, listing, transcript, notes, playback, presence.
func TestGO01_RLS_ApplicationSurfaces(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	w := seedRLSWorld(t, s)
	// ListMyCalls needs the call listed as a normal meeting: keep it SCHEDULED/ENDED within window — it is ENDED 2h ago.

	// Call metadata.
	if _, err := s.GetCallAs(ctx, w.m.hostOrg, w.m.host, w.m.id, nil); err != nil {
		t.Errorf("roster GetCall: %v", err)
	}
	if _, err := s.GetCallAs(ctx, w.m.guestOrg, w.m.guest, w.m.id, nil); err != nil {
		t.Errorf("cross-org guest GetCall: %v", err)
	}
	if _, err := s.GetCallAs(ctx, w.m.hostOrg, w.organizerOff, w.m.id, nil); err != nil {
		t.Errorf("organizer GetCall: %v", err)
	}
	if _, err := s.GetCallAs(ctx, w.m.hostOrg, w.m.colleague, w.m.id, []string{"org_admin"}); err != nil {
		t.Errorf("hosting-org admin GetCall: %v", err)
	}
	if _, err := s.GetCallAs(ctx, w.m.hostOrg, w.m.colleague, w.m.id, []string{"member"}); !errors.Is(err, ErrForbidden) {
		t.Errorf("unrelated member GetCall: err=%v, want ErrForbidden", err)
	}
	if _, err := s.GetCall(ctx, w.m.hostOrg, w.m.colleague, w.m.id); !errors.Is(err, ErrForbidden) {
		t.Errorf("GetCall without roles for an unrelated member: err=%v, want ErrForbidden", err)
	}
	if _, err := s.GetCallAs(ctx, w.otherOrg, w.otherUser, w.m.id, []string{"org_admin"}); !errors.Is(err, ErrForbidden) {
		t.Errorf("foreign org admin GetCall: err=%v, want ErrForbidden", err)
	}

	// Call listing.
	if cs, err := s.ListMyCalls(ctx, w.m.hostOrg, w.m.host, 50); err != nil || len(cs) != 1 {
		t.Errorf("ListMyCalls(host): n=%d err=%v, want the one meeting", len(cs), err)
	}
	if cs, err := s.ListMyCalls(ctx, w.m.hostOrg, w.m.colleague, 50); err != nil || len(cs) != 0 {
		t.Errorf("ListMyCalls(colleague): n=%d err=%v, want none", len(cs), err)
	}
	if cs, err := s.ListChannelCalls(ctx, w.m.hostOrg, w.chanMember, w.channelID, 50); err != nil || len(cs) != 1 {
		t.Errorf("ListChannelCalls(channel member): n=%d err=%v, want the channel call", len(cs), err)
	}

	// Transcript + notes + playback (the store layer: refusals are indistinguishable from "none").
	if p, err := s.ListCallChat(ctx, w.m.hostOrg, w.organizerOff, w.m.id, "", 50, false); err != nil || len(p.Items) != 1 {
		t.Errorf("organizer transcript: err=%v", err)
	}
	if p, err := s.ListCallNotes(ctx, w.m.hostOrg, w.m.colleague, w.m.id, "", 50, true); err != nil || len(p.Items) != 1 {
		t.Errorf("admin notes: err=%v", err)
	}
	if _, err := s.ListCallNotes(ctx, w.m.hostOrg, w.m.colleague, w.m.id, "", 50, false); !errors.Is(err, ErrForbidden) {
		t.Errorf("colleague notes: err=%v, want ErrForbidden", err)
	}
	if _, err := s.RecordingForPlayback(ctx, w.m.hostOrg, w.chanMember, w.recID, false); !errors.Is(err, ErrNoRecording) {
		t.Errorf("channel member (not an attendee) playback: err=%v, want ErrNoRecording", err)
	}
	if _, err := s.RecordingForPlayback(ctx, w.m.guestOrg, w.m.guest, w.recID, false); err != nil {
		t.Errorf("guest playback: %v", err)
	}

	// Org-wide "busy" presence survives (it runs under bypass, scoped by org).
	if _, err := s.OnCallUserIDs(ctx, w.m.hostOrg); err != nil {
		t.Errorf("OnCallUserIDs: %v", err)
	}
}

// StartCall by a hosting-org admin who is on neither the roster nor the channel still works — the admin setting is
// what lets them see the row the application then authorises them to start.
func TestGO01_RLS_AdminCanStartACallTheyAreNotOn(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	w := seedRLSWorld(t, s)
	admin := uuid.Must(uuid.NewV7()).String()
	// A scheduled meeting hosted by `host` with a roster of one (host).
	callID := uuid.Must(uuid.NewV7()).String()
	if err := s.withBypass(ctx, func(tx pgx.Tx) error {
		if _, err := tx.Exec(ctx, `
			INSERT INTO calls (id, org_id, kind, title, created_by, scheduled_at, status)
			VALUES ($1,$2,'MEETING','planning',$3, now() + interval '1 hour','SCHEDULED')`,
			callID, w.m.hostOrg, w.m.host); err != nil {
			return err
		}
		_, err := tx.Exec(ctx, `INSERT INTO call_participants (call_id, user_id, org_id, role) VALUES ($1,$2,$3,'HOST')`,
			callID, w.m.host, w.m.hostOrg)
		return err
	}); err != nil {
		t.Fatal(err)
	}
	if _, _, _, err := s.StartCall(ctx, w.m.hostOrg, admin, callID, []string{"member"}); !errors.Is(err, ErrForbidden) {
		t.Errorf("ordinary member StartCall: err=%v, want ErrForbidden", err)
	}
	if _, _, _, err := s.StartCall(ctx, w.m.hostOrg, admin, callID, []string{"org_admin"}); err != nil {
		t.Errorf("hosting-org admin StartCall: %v", err)
	}
}

// 0053 is idempotent, and its rollback file restores the 0015/0024/0029 behaviour exactly (org-wide read).
func TestMigration0053IsIdempotentAndItsRollbackRestoresThePreviousState(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	up, err := migrations.FS.ReadFile("0053_call_content_authz.sql")
	if err != nil {
		t.Fatalf("read embedded 0053: %v", err)
	}
	down, err := os.ReadFile("../../rollback/0053_call_content_authz_down.sql")
	if err != nil {
		t.Fatalf("read rollback file: %v", err)
	}
	if !strings.Contains(string(down), "schema_migrations") {
		t.Fatal("the rollback file must also clear the ledger row")
	}

	tx, err := s.pool.Begin(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = tx.Rollback(ctx) }()
	if _, err := tx.Exec(ctx, `SELECT set_config('app.bypass_rls', 'on', true)`); err != nil {
		t.Fatal(err)
	}
	policies := func() map[string]int {
		rows, err := tx.Query(ctx, `
			SELECT tablename, count(*) FROM pg_policies WHERE schemaname = current_schema()
			  AND tablename IN ('calls','call_recordings','call_chat_messages','call_notes')
			GROUP BY tablename`)
		if err != nil {
			t.Fatal(err)
		}
		defer rows.Close()
		m := map[string]int{}
		for rows.Next() {
			var n string
			var c int
			if err := rows.Scan(&n, &c); err != nil {
				t.Fatal(err)
			}
			m[n] = c
		}
		return m
	}
	for i := 0; i < 2; i++ {
		if _, err := tx.Exec(ctx, string(up)); err != nil {
			t.Fatalf("re-run of 0053 #%d: %v", i+1, err)
		}
	}
	after := policies()
	if after["calls"] != 4 || after["call_recordings"] != 4 || after["call_chat_messages"] != 4 || after["call_notes"] != 4 {
		t.Fatalf("after 0053: policies = %v, want 4 per table", after)
	}
	if _, err := tx.Exec(ctx, `CREATE TABLE IF NOT EXISTS schema_migrations (filename text PRIMARY KEY, checksum text NOT NULL, applied_at timestamptz NOT NULL DEFAULT now())`); err != nil {
		t.Fatal(err)
	}
	if _, err := tx.Exec(ctx, string(down)); err != nil {
		t.Fatalf("rollback: %v", err)
	}
	back := policies()
	if back["calls"] != 1 || back["call_recordings"] != 1 || back["call_chat_messages"] != 1 || back["call_notes"] != 1 {
		t.Fatalf("after rollback: policies = %v, want the single original policy per table", back)
	}
	var fn bool
	if err := tx.QueryRow(ctx, `SELECT EXISTS (SELECT 1 FROM pg_proc WHERE proname = 'bw_call_reader')`).Scan(&fn); err != nil || fn {
		t.Fatalf("bw_call_reader should be gone after rollback (exists=%v err=%v)", fn, err)
	}
	if _, err := tx.Exec(ctx, string(up)); err != nil {
		t.Fatalf("re-apply after rollback: %v", err)
	}
	if again := policies(); again["calls"] != 4 {
		t.Fatalf("after re-apply: policies = %v", again)
	}
}

// ── What 0053 deliberately does NOT cover (round 4 investigation) ─────────────────────────────────────────────
// The five tables below still carry an ORG-scoped policy. They hold attendance/schedule METADATA, not meeting
// content (chat, notes, recording). This test pins the CURRENT exposure so it is a recorded, reviewable fact
// rather than an assumption, and so a future tightening migration has to update it consciously.
// Cross-organisation isolation is asserted as a hard requirement for every one of them.
func TestGO01_RemainingOrgScopedMeetingMetadata_Characterisation(t *testing.T) {
	s := lifecycleStore(t)
	w := seedRLSWorld(t, s)
	ctx := context.Background()
	err := s.withBypass(ctx, func(tx pgx.Tx) error {
		seeds := []struct{ name, sql string; args []any }{
			{"stint", `INSERT INTO call_participant_stints (call_id, user_id, org_id, call_org_id, joined_at) VALUES ($1,$2,$3,$3,now())`, []any{w.m.id, w.m.host, w.m.hostOrg}},
			{"screenshare", `INSERT INTO call_screenshares (id, call_id, user_id, org_id, source) VALUES ($4,$1,$2,$3,'SCREEN')`, []any{w.m.id, w.m.host, w.m.hostOrg, uuid.Must(uuid.NewV7()).String()}},
			{"invite", `INSERT INTO call_invites (id, call_id, org_id, token_hash, created_by, expires_at) VALUES ($4,$1,$2,decode($5,'hex'),$3, now()+interval '1 day')`, []any{w.m.id, w.m.hostOrg, w.m.host, uuid.Must(uuid.NewV7()).String(), "aabbccdd"}},
			{"series", `INSERT INTO call_series (id, org_id, created_by, title, time_zone, first_start_at, frequency, weekdays) VALUES ($1,$2,$3,'weekly-board-review','UTC', now(),'WEEKLY','{0}')`, []any{uuid.Must(uuid.NewV7()).String(), w.m.hostOrg, w.m.host}},
		}
		for _, sd := range seeds {
			if _, err := tx.Exec(ctx, sd.sql, sd.args...); err != nil {
				return fmt.Errorf("seed %s: %w", sd.name, err)
			}
		}
		return nil
	})
	if err != nil {
		t.Fatalf("seed: %v", err)
	}
	tables := []string{"call_participants", "call_participant_stints", "call_screenshares", "call_invites", "call_series"}
	// colleague = same org, not involved in the meeting; foreign* = another org entirely.
	for _, tb := range tables {
		for _, who := range []string{"colleague"} {
			asActor(t, s, w.actors()[who], func(tx pgx.Tx) {
				n := go01Count(t, tx, `SELECT 1 FROM `+tb)
				t.Logf("EXPOSURE (documented, not fixed): %-24s visible to an uninvolved same-org member: %d row(s)", tb, n)
				if n == 0 {
					t.Errorf("%s now hides rows from a same-org colleague: a tightening landed — update this test, the plan and the register", tb)
				}
			})
		}
		for _, who := range []string{"foreignAdmin", "foreignUser"} {
			asActor(t, s, w.actors()[who], func(tx pgx.Tx) {
				if n := go01Count(t, tx, `SELECT 1 FROM `+tb); n != 0 {
					t.Errorf("CROSS-ORG LEAK: %s visible to %s: %d row(s)", tb, who, n)
				}
			})
		}
	}
}

// ── Boot behaviour (round 4) ─────────────────────────────────────────────────────────────────────────────────
// What production will actually do: a messaging-svc replica starts, Migrate() runs every pending file in ONE transaction under an
// advisory lock, and 0053 is the only one pending. State "production before the release" is reproduced by running the rollback file
// (policies as of 0052, ledger row removed) on a populated database; then the REAL Migrate() is the thing under test.
func TestMigrate0053_BootPathOnAnExistingDeploymentIsOrderedConcurrencySafeAndKeepsData(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	w := seedRLSWorld(t, s)
	down, err := os.ReadFile("../../rollback/0053_call_content_authz_down.sql")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = s.Migrate(context.Background()) }) // leave the shared test database at the latest schema whatever happens

	// "production before the release": the ledger lists every shipped file except 0053 (as production's does), policies are as of 0052.
	// (Store.Migrate cannot bootstrap an EMPTY database — see calls_lifecycle_db_test.go — so the ledger is written the way a long-running
	// deployment already has it: one row per applied file with its real checksum.)
	entries, err := migrations.FS.ReadDir(".")
	if err != nil {
		t.Fatal(err)
	}
	if err := s.withBypass(ctx, func(tx pgx.Tx) error {
		if _, e := tx.Exec(ctx, `CREATE TABLE IF NOT EXISTS schema_migrations (filename text PRIMARY KEY, checksum text NOT NULL, applied_at timestamptz NOT NULL DEFAULT now())`); e != nil {
			return e
		}
		for _, en := range entries {
			if en.IsDir() || !strings.HasSuffix(en.Name(), ".sql") || strings.HasPrefix(en.Name(), "0053") {
				continue
			}
			b, e := migrations.FS.ReadFile(en.Name())
			if e != nil {
				return e
			}
			if _, e := tx.Exec(ctx, `INSERT INTO schema_migrations (filename, checksum) VALUES ($1,$2) ON CONFLICT (filename) DO UPDATE SET checksum = EXCLUDED.checksum`,
				en.Name(), fmt.Sprintf("%x", sha256.Sum256(b))); e != nil {
				return e
			}
		}
		_, e := tx.Exec(ctx, string(down))
		return e
	}); err != nil {
		t.Fatalf("reproduce the pre-release state: %v", err)
	}
	asActor(t, s, w.actors()["colleague"], func(tx pgx.Tx) {
		if n := go01Count(t, tx, `SELECT 1 FROM call_recordings`); n == 0 {
			t.Fatalf("precondition: before 0053 an uninvolved colleague should still see the recording (that is the bug); saw %d", n)
		}
	})
	var ledgerBefore int
	_ = s.withBypass(ctx, func(tx pgx.Tx) error {
		return tx.QueryRow(ctx, `SELECT count(*) FROM schema_migrations WHERE filename LIKE '0053%'`).Scan(&ledgerBefore)
	})
	if ledgerBefore != 0 {
		t.Fatalf("ledger still lists 0053 after rollback: %d", ledgerBefore)
	}

	// two replicas booting at the same moment: the advisory lock must serialise them, neither may fail
	errs := make(chan error, 2)
	for i := 0; i < 2; i++ {
		go func() { errs <- s.Migrate(ctx) }()
	}
	for i := 0; i < 2; i++ {
		if e := <-errs; e != nil {
			t.Fatalf("concurrent boot #%d failed: %v", i+1, e)
		}
	}
	var ledger int
	var sum string
	if err := s.withBypass(ctx, func(tx pgx.Tx) error {
		return tx.QueryRow(ctx, `SELECT count(*), coalesce(max(checksum),'') FROM schema_migrations WHERE filename LIKE '0053%'`).Scan(&ledger, &sum)
	}); err != nil || ledger != 1 || sum == "" {
		t.Fatalf("0053 must be recorded exactly once after two concurrent boots: n=%d sum=%q err=%v", ledger, sum, err)
	}
	// data survived, and the policy now bites
	asActor(t, s, w.actors()["colleague"], func(tx pgx.Tx) {
		if n := go01Count(t, tx, `SELECT 1 FROM call_recordings`); n != 0 {
			t.Errorf("after the boot migration an uninvolved colleague still sees %d recording(s)", n)
		}
	})
	asActor(t, s, w.actors()["host"], func(tx pgx.Tx) {
		if n := go01Count(t, tx, `SELECT 1 FROM call_recordings`); n != 1 {
			t.Errorf("the host lost access to their meeting's recording: %d", n)
		}
	})
	// a third boot is a no-op
	if err := s.Migrate(ctx); err != nil {
		t.Fatalf("third boot: %v", err)
	}
	// a tampered ledger checksum for an already-applied file must stop the boot (fail loudly), never silently re-run
	if err := s.withBypass(ctx, func(tx pgx.Tx) error {
		_, e := tx.Exec(ctx, `UPDATE schema_migrations SET checksum = 'tampered' WHERE filename LIKE '0053%'`)
		return e
	}); err != nil {
		t.Fatal(err)
	}
	if err := s.Migrate(ctx); err == nil || !strings.Contains(err.Error(), "checksum changed") {
		t.Fatalf("a checksum mismatch must abort the boot with a clear error, got: %v", err)
	}
	if err := s.withBypass(ctx, func(tx pgx.Tx) error {
		_, e := tx.Exec(ctx, `UPDATE schema_migrations SET checksum = $1 WHERE filename LIKE '0053%'`, sum)
		return e
	}); err != nil {
		t.Fatal(err)
	}
}
