package httpapi

import (
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"strings"

	"github.com/task-board/notification-svc/internal/auth"
	"github.com/task-board/notification-svc/internal/push"
)

const maxDeviceBody = 8 << 10 // a registration is a few hundred bytes

// registerDeviceRequest is what the mobile app posts after it obtains (or
// refreshes) its FCM registration token.
type registerDeviceRequest struct {
	DeviceID   string `json:"deviceId"`
	Token      string `json:"token"`
	Platform   string `json:"platform"`
	AppVersion string `json:"appVersion"`
}

// parseRegisterDevice validates a registration. Kept pure so it is unit-tested
// without a database. Identity (user and org) is NEVER read from the body — the
// caller supplies it from the verified JWT.
func parseRegisterDevice(body io.Reader) (registerDeviceRequest, error) {
	var req registerDeviceRequest
	dec := json.NewDecoder(io.LimitReader(body, maxDeviceBody))
	if err := dec.Decode(&req); err != nil {
		return req, errors.New("invalid JSON body")
	}
	req.DeviceID = strings.TrimSpace(req.DeviceID)
	req.Token = strings.TrimSpace(req.Token)
	req.Platform = strings.ToLower(strings.TrimSpace(req.Platform))
	req.AppVersion = strings.TrimSpace(req.AppVersion)
	switch {
	case len(req.DeviceID) < 8 || len(req.DeviceID) > 128:
		return req, errors.New("deviceId must be 8-128 characters")
	case len(req.Token) < 20 || len(req.Token) > 4096 || strings.ContainsAny(req.Token, " \t\r\n"):
		return req, errors.New("token is not a valid FCM registration token")
	case req.Platform != "android":
		return req, errors.New("platform must be \"android\"")
	case len(req.AppVersion) > 64:
		return req, errors.New("appVersion is too long")
	}
	return req, nil
}

// handleRegisterDevice stores the caller's FCM token. It is an upsert, so the app
// can call it on every launch and on every token refresh.
func (s *Server) handleRegisterDevice(w http.ResponseWriter, r *http.Request) {
	claims, ok := auth.FromContext(r.Context())
	if !ok {
		writeError(w, http.StatusUnauthorized, "unauthorized")
		return
	}
	req, err := parseRegisterDevice(http.MaxBytesReader(w, r.Body, maxDeviceBody))
	if err != nil {
		writeError(w, http.StatusBadRequest, err.Error())
		return
	}
	if err := s.devices.Register(r.Context(), push.Device{
		OrgID: claims.OrgID, UserID: claims.UserID, DeviceID: req.DeviceID,
		Token: req.Token, Platform: req.Platform, AppVersion: req.AppVersion,
	}); err != nil {
		s.log.Error("register device failed", "error", err)
		writeError(w, http.StatusInternalServerError, "internal error")
		return
	}
	enabled := s.pushEnabled.Load()
	s.log.Info("push device registered", "userId", claims.UserID, "platform", req.Platform, "appVersion", req.AppVersion, "pushEnabled", enabled)
	// A stored token proves nothing about delivery: without an FCM service account nothing is ever
	// sent. Tell the app, so it keeps announcing messages itself instead of waiting for a push.
	w.Header().Set("Content-Type", "application/json")
	_ = json.NewEncoder(w).Encode(map[string]bool{"pushEnabled": enabled})
}

// handleUnregisterDevice removes the caller's registration (sign-out). It only
// ever deletes rows owned by the caller.
func (s *Server) handleUnregisterDevice(w http.ResponseWriter, r *http.Request) {
	claims, ok := auth.FromContext(r.Context())
	if !ok {
		writeError(w, http.StatusUnauthorized, "unauthorized")
		return
	}
	var req struct {
		DeviceID string `json:"deviceId"`
		Token    string `json:"token"`
	}
	if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, maxDeviceBody)).Decode(&req); err != nil {
		writeError(w, http.StatusBadRequest, "invalid JSON body")
		return
	}
	req.DeviceID, req.Token = strings.TrimSpace(req.DeviceID), strings.TrimSpace(req.Token)
	if req.DeviceID == "" && req.Token == "" {
		writeError(w, http.StatusBadRequest, "deviceId or token is required")
		return
	}
	if _, err := s.devices.Unregister(r.Context(), claims.UserID, req.DeviceID, req.Token); err != nil {
		s.log.Error("unregister device failed", "error", err)
		writeError(w, http.StatusInternalServerError, "internal error")
		return
	}
	// Idempotent: removing a registration that is already gone is success.
	w.WriteHeader(http.StatusNoContent)
}
