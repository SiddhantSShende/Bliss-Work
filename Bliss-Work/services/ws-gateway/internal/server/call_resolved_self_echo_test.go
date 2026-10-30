package server

// Multi-device call sync: call.accept/call.decline are addressed to the PEER
// only, so a second device belonging to the user who just accepted/declined
// never learned the ring was resolved — it kept ringing until timeout and the
// call could be recorded as missed even though it was answered. handleCallFrame
// now also echoes a call.resolved frame to the acting user's OWN other
// sessions. Drives the real dispatcher + hub, same rig as
// relay_frame_limits_test.go.

import (
	"context"
	"encoding/json"
	"io"
	"log/slog"
	"testing"

	"github.com/google/uuid"

	"github.com/task-board/ws-gateway/internal/auth"
	"github.com/task-board/ws-gateway/internal/hub"
	"github.com/task-board/ws-gateway/internal/signal"
)

func TestCallAccept_EchoesResolvedToCallersOwnOtherSessions(t *testing.T) {
	h := hub.New()
	log := slog.New(slog.NewTextHandler(io.Discard, nil))
	srv := &Server{hub: h, signal: signal.New(h, everyoneOnline{}, noBlocks{}, nil, log), log: log}

	callerID, calleeID, orgID := uuid.NewString(), uuid.NewString(), uuid.NewString()
	callID := uuid.NewString()

	// The callee is logged in on two devices (web + desktop): both get a
	// connection registered under the same userID, exactly as call.invite's
	// existing fan-out already relies on.
	web := hub.NewConn(calleeID, uuid.NewString(), "")
	desktop := hub.NewConn(calleeID, uuid.NewString(), "")
	if !h.Add(web, 0, 0) || !h.Add(desktop, 0, 0) {
		t.Fatal("register callee sessions")
	}
	caller := hub.NewConn(callerID, uuid.NewString(), "")
	if !h.Add(caller, 0, 0) {
		t.Fatal("register caller")
	}

	// Web accepts the ring and tells the caller.
	sess := &session{}
	sess.claims.Store(&auth.Claims{UserID: calleeID, OrgID: orgID, Username: "web-session"})
	frame, err := json.Marshal(map[string]any{"type": "call.accept", "toUserId": callerID, "callId": callID})
	if err != nil {
		t.Fatal(err)
	}
	srv.handleClientFrame(context.Background(), web, sess, frame)

	// The caller gets the ordinary call.accept.
	callerFrames := drainCh(t, caller.Send)
	if len(callerFrames) != 1 || callerFrames[0]["type"] != "call.accept" {
		t.Fatalf("caller frames = %#v, want exactly one call.accept", callerFrames)
	}

	// Desktop — the accepting user's OWN other session — must be told the
	// ring it is still showing was just resolved, so it stops ringing instead
	// of timing out into a false missed call.
	desktopFrames := drainCh(t, desktop.Send)
	if len(desktopFrames) != 1 {
		t.Fatalf("desktop frames = %#v, want exactly one call.resolved echo", desktopFrames)
	}
	got := desktopFrames[0]
	if got["type"] != "call.resolved" || got["callId"] != callID || got["reason"] != "call.accept" {
		t.Fatalf("desktop echo = %#v, want call.resolved for callId=%s reason=call.accept", got, callID)
	}

	// Web's OWN connection must not receive its own echo redundantly beyond
	// what it already knows locally — it did not queue anything further to
	// itself here since Fanout targets the callee's registered conns and web
	// is one of them; assert it got exactly the self-echo too (harmless no-op
	// client-side, since its local status is no longer "incoming").
	webFrames := drainCh(t, web.Send)
	if len(webFrames) != 1 || webFrames[0]["type"] != "call.resolved" {
		t.Fatalf("web (acting) frames = %#v, want its own self-echo (ignored client-side)", webFrames)
	}
}

func TestCallDecline_EchoesResolvedToDeclinerOwnOtherSessions(t *testing.T) {
	h := hub.New()
	log := slog.New(slog.NewTextHandler(io.Discard, nil))
	srv := &Server{hub: h, signal: signal.New(h, everyoneOnline{}, noBlocks{}, nil, log), log: log}

	callerID, calleeID, orgID := uuid.NewString(), uuid.NewString(), uuid.NewString()
	callID := uuid.NewString()

	desktop := hub.NewConn(calleeID, uuid.NewString(), "")
	mobile := hub.NewConn(calleeID, uuid.NewString(), "")
	if !h.Add(desktop, 0, 0) || !h.Add(mobile, 0, 0) {
		t.Fatal("register callee sessions")
	}
	caller := hub.NewConn(callerID, uuid.NewString(), "")
	if !h.Add(caller, 0, 0) {
		t.Fatal("register caller")
	}

	sess := &session{}
	sess.claims.Store(&auth.Claims{UserID: calleeID, OrgID: orgID, Username: "desktop-session"})
	frame, err := json.Marshal(map[string]any{"type": "call.decline", "toUserId": callerID, "callId": callID})
	if err != nil {
		t.Fatal(err)
	}
	srv.handleClientFrame(context.Background(), desktop, sess, frame)

	mobileFrames := drainCh(t, mobile.Send)
	if len(mobileFrames) != 1 || mobileFrames[0]["type"] != "call.resolved" || mobileFrames[0]["reason"] != "call.decline" {
		t.Fatalf("mobile (sibling) frames = %#v, want call.resolved reason=call.decline", mobileFrames)
	}
}

func drainCh(t *testing.T, ch chan []byte) []map[string]any {
	t.Helper()
	var out []map[string]any
	for {
		select {
		case raw := <-ch:
			var m map[string]any
			if err := json.Unmarshal(raw, &m); err != nil {
				t.Fatal(err)
			}
			out = append(out, m)
		default:
			return out
		}
	}
}
