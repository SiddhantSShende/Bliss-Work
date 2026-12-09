package store

// GO-01 (2026-12-09): meeting CONTENT — transcript chat, shared notes, recording —
// needs a tie to the meeting, not just membership of the hosting org.
//
//	allowed:  roster (incl. a cross-org guest), organizer (even if no longer on the
//	          roster), org_admin of the HOSTING org
//	refused:  any other member of the hosting org; an org_admin of a DIFFERENT org
//	          (the flag describes the caller's own org); other orgs entirely

import (
	"context"
	"errors"
	"testing"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
)

func seedReadyRecording(t *testing.T, s *Store, m endedMeeting) string {
	t.Helper()
	id := uuid.Must(uuid.NewV7()).String()
	err := s.withBypass(context.Background(), func(tx pgx.Tx) error {
		_, err := tx.Exec(context.Background(), `
			INSERT INTO call_recordings (id, call_id, org_id, egress_id, status, storage_key, size_bytes)
			VALUES ($1, $2, $3, $4, 'READY', 'rec/key', 10)`,
			id, m.id, m.hostOrg, "egress-"+id)
		return err
	})
	if err != nil {
		t.Fatalf("seed recording: %v", err)
	}
	return id
}

// makeColleagueOrganizer makes `colleague` the organizer without being on the
// roster — the "organizer who left / was removed" case.
func makeColleagueOrganizer(t *testing.T, s *Store, m endedMeeting) {
	t.Helper()
	err := s.withBypass(context.Background(), func(tx pgx.Tx) error {
		_, err := tx.Exec(context.Background(), `UPDATE calls SET created_by = $2 WHERE id = $1`, m.id, m.colleague)
		return err
	})
	if err != nil {
		t.Fatalf("make organizer: %v", err)
	}
}

func TestMeetingContentAccess(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	m := seedEndedMeeting(t, s)
	recID := seedReadyRecording(t, s, m)
	if _, err := s.AppendCallChat(ctx, m.hostOrg, m.host, m.id, "", "line", 0); err != nil {
		t.Fatalf("seed chat: %v", err)
	}
	if _, err := s.AppendCallNote(ctx, m.hostOrg, m.host, m.id, "", "note", 0); err != nil {
		t.Fatalf("seed note: %v", err)
	}
	otherOrgAdmin := uuid.Must(uuid.NewV7()).String()
	otherOrg := uuid.Must(uuid.NewV7()).String()

	type who struct {
		name         string
		org, user    string
		admin, allow bool
	}
	cases := []who{
		{"organizer on roster", m.hostOrg, m.host, false, true},
		{"cross-org guest on roster", m.guestOrg, m.guest, false, true},
		{"org_admin of hosting org, not on roster", m.hostOrg, m.colleague, true, true},
		{"ordinary hosting-org member, not on roster", m.hostOrg, m.colleague, false, false},
		// An admin claim from some OTHER org must not unlock this org's meeting.
		{"org_admin of a different org", otherOrg, otherOrgAdmin, true, false},
		{"ordinary member of a different org", otherOrg, uuid.Must(uuid.NewV7()).String(), false, false},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			chat, errChat := s.ListCallChat(ctx, c.org, c.user, m.id, "", 50, c.admin)
			notes, errNotes := s.ListCallNotes(ctx, c.org, c.user, m.id, "", 50, c.admin)
			rec, errRec := s.RecordingForCall(ctx, c.org, c.user, m.id, c.admin)
			play, errPlay := s.RecordingForPlayback(ctx, c.org, c.user, recID, c.admin)
			if c.allow {
				if errChat != nil || errNotes != nil || errRec != nil || errPlay != nil {
					t.Fatalf("want allowed; chat=%v notes=%v rec=%v play=%v", errChat, errNotes, errRec, errPlay)
				}
				if len(chat.Items) != 1 || len(notes.Items) != 1 || rec.ID != recID || play.ID != recID {
					t.Fatalf("allowed but wrong content: chat=%d notes=%d rec=%v play=%v",
						len(chat.Items), len(notes.Items), rec, play)
				}
				return
			}
			if !errors.Is(errChat, ErrForbidden) || !errors.Is(errNotes, ErrForbidden) {
				t.Errorf("transcript: chat=%v notes=%v, want ErrForbidden", errChat, errNotes)
			}
			if !errors.Is(errRec, ErrNoRecording) || !errors.Is(errPlay, ErrNoRecording) {
				t.Errorf("recording: link=%v playback=%v, want ErrNoRecording (indistinguishable from none)", errRec, errPlay)
			}
		})
	}
}

// The organizer keeps access after leaving the roster: the person who ran the
// meeting is not locked out of its record because their seat row went away.
func TestOrganizerOffRosterStillReadsMeetingContent(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	m := seedEndedMeeting(t, s)
	recID := seedReadyRecording(t, s, m)
	if _, err := s.AppendCallChat(ctx, m.hostOrg, m.host, m.id, "", "line", 0); err != nil {
		t.Fatalf("seed chat: %v", err)
	}
	makeColleagueOrganizer(t, s, m) // colleague is organizer, NOT on the roster

	if _, err := s.ListCallChat(ctx, m.hostOrg, m.colleague, m.id, "", 50, false); err != nil {
		t.Errorf("organizer transcript read: %v", err)
	}
	if _, err := s.RecordingForCall(ctx, m.hostOrg, m.colleague, m.id, false); err != nil {
		t.Errorf("organizer recording: %v", err)
	}
	if _, err := s.RecordingForPlayback(ctx, m.hostOrg, m.colleague, recID, false); err != nil {
		t.Errorf("organizer playback: %v", err)
	}
	// ...and the ex-organizer (now merely on the roster as host) is unaffected.
	if _, err := s.ListCallChat(ctx, m.hostOrg, m.host, m.id, "", 50, false); err != nil {
		t.Errorf("roster host read: %v", err)
	}
}

// Playback is re-checked on every hit: a signed link for someone whose seat is
// gone stops working at the next request, not at token expiry.
func TestPlaybackReauthorizesWhenRosterSeatIsRemoved(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	m := seedEndedMeeting(t, s)
	recID := seedReadyRecording(t, s, m)
	if _, err := s.RecordingForPlayback(ctx, m.guestOrg, m.guest, recID, false); err != nil {
		t.Fatalf("guest playback before removal: %v", err)
	}
	err := s.withBypass(ctx, func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `DELETE FROM call_participants WHERE call_id = $1 AND user_id = $2`, m.id, m.guest)
		return err
	})
	if err != nil {
		t.Fatalf("remove seat: %v", err)
	}
	if _, err := s.RecordingForPlayback(ctx, m.guestOrg, m.guest, recID, false); !errors.Is(err, ErrNoRecording) {
		t.Errorf("playback after seat removal: err = %v, want ErrNoRecording", err)
	}
}
