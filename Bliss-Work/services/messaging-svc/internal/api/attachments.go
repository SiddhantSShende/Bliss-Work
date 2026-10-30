package api

import (
	"bytes"
	"errors"
	"io"
	"net/http"
	"strconv"

	"github.com/task-board/messaging-svc/internal/auth"
	"github.com/task-board/messaging-svc/internal/blob"
	"github.com/task-board/messaging-svc/internal/media"
	"github.com/task-board/messaging-svc/internal/store"
)

// multipartOverhead is the slack allowed above the file cap for the multipart
// framing (boundaries, part headers, the filename). Without it a file of
// exactly MaxBytes would be rejected by its own envelope.
const multipartOverhead = 64 << 10

// uploadAttachment stores one file and returns its metadata.
//
// The ORDER of the steps below is load-bearing and should not be rearranged:
// every cheap rejection happens before we agree to read a large body. In
// particular, authorizing AFTER the upload would let any authenticated user
// make us spool 100 MB to disk on a channel they cannot post to, repeatedly, for
// free — a denial-of-service against the volume rather than against the CPU.
func (s *Server) uploadAttachment(w http.ResponseWriter, r *http.Request) {
	clearBodyDeadlines(w)
	claims, _ := auth.FromContext(r.Context())

	// ── 1. Destination, from the QUERY STRING ────────────────────────────────
	// Deliberately not a form field: form fields arrive interleaved with the
	// file part, so reading them first would mean either buffering the upload
	// or making authorization depend on the client's chosen part ordering.
	scope := r.URL.Query().Get("scope")
	scopeID := r.URL.Query().Get("scopeId")
	if !store.ValidAttachmentScope(scope) || !validUUID(scopeID) {
		writeErrR(w, r, http.StatusBadRequest, "scope and scopeId are required")
		return
	}

	role := r.URL.Query().Get("role")
	if role == "" {
		role = store.RoleFile
	}
	if role != store.RoleFile && role != store.RoleThumb {
		writeErrR(w, r, http.StatusBadRequest, "invalid role")
		return
	}
	parentID := r.URL.Query().Get("parentId")
	if parentID != "" && !validUUID(parentID) {
		writeErrR(w, r, http.StatusBadRequest, "invalid parentId")
		return
	}

	// ── 2. Authorize BEFORE reading a single byte ────────────────────────────
	if err := s.store.AuthorizeAttachmentScope(r.Context(), claims.OrgID, claims.UserID, scope, scopeID); err != nil {
		s.mapErrR(w, r, err)
		return
	}

	// ── 3. Per-org rolling quota ─────────────────────────────────────────────
	// The filesystem has no per-tenant quota, so this is the only thing between
	// one org and a full volume for everybody.
	if s.mediaCfg.OrgDailyBytes > 0 {
		used, err := s.store.OrgMediaBytesLast24h(r.Context(), claims.OrgID)
		if err != nil {
			s.mapErrR(w, r, err)
			return
		}
		if used >= s.mediaCfg.OrgDailyBytes {
			writeAPIError(w, r, http.StatusRequestEntityTooLarge, CodePayloadTooLarge,
				"daily upload limit reached for this workspace")
			return
		}
	}

	// ── 4. Hard cap the body ─────────────────────────────────────────────────
	// This route is deliberately OUTSIDE the router's 1 MiB group: nesting a
	// large MaxBytesReader inside a small one does not widen it.
	r.Body = http.MaxBytesReader(w, r.Body, s.mediaCfg.MaxBytes+multipartOverhead)

	// ── 5. Stream the multipart body ─────────────────────────────────────────
	// MultipartReader, never ParseMultipartForm: the latter buffers parts into
	// memory and then into os.TempDir(), which in production is a RAM-backed
	// tmpfs inside a memory-capped container — a 100 MB upload would OOM-kill
	// the service.
	mr, err := r.MultipartReader()
	if err != nil {
		writeErrR(w, r, http.StatusBadRequest, "expected a multipart body")
		return
	}

	var (
		filename string
		declared string
		part     io.ReadCloser
	)
	for {
		p, err := mr.NextPart()
		if errors.Is(err, io.EOF) {
			break
		}
		if err != nil {
			s.mediaBodyError(w, r, err)
			return
		}
		if p.FormName() == "file" {
			filename = p.FileName()
			declared = p.Header.Get("Content-Type")
			part = p
			break
		}
		_ = p.Close()
	}
	if part == nil {
		writeErrR(w, r, http.StatusBadRequest, "missing 'file' part")
		return
	}
	defer part.Close()

	// ── 6. Sniff the type from the BYTES, not the client's claim ─────────────
	// See internal/media.Sniff: a declared Content-Type is an unauthenticated
	// assertion, and "declare image/png, upload HTML" is the stored-XSS attack.
	head := make([]byte, 512)
	n, err := io.ReadFull(part, head)
	if err != nil && !errors.Is(err, io.EOF) && !errors.Is(err, io.ErrUnexpectedEOF) {
		s.mediaBodyError(w, r, err)
		return
	}
	head = head[:n]
	mime := media.Sniff(head, declared, filename)

	// ── 7. Stream to disk, hashing as we go ──────────────────────────────────
	sha, size, err := s.blobs.WriteStream(
		claims.OrgID,
		io.MultiReader(bytes.NewReader(head), part),
		s.mediaCfg.MaxBytes,
	)
	if err != nil {
		s.mediaBodyError(w, r, err)
		return
	}
	storagePath, err := s.blobs.RelPath(claims.OrgID, sha)
	if err != nil {
		s.mapErrR(w, r, err)
		return
	}

	// ── 8. Record it (expiring until committed) ──────────────────────────────
	att, err := s.store.CreateAttachment(r.Context(), store.NewAttachment{
		OrgID:       claims.OrgID,
		UploaderID:  claims.UserID,
		Scope:       scope,
		ScopeID:     scopeID,
		Role:        role,
		ParentID:    parentID,
		SHA256:      sha,
		MIME:        mime,
		SizeBytes:   size,
		Filename:    media.SanitizeFilename(filename),
		StoragePath: storagePath,
		Width:       queryInt(r, "width"),
		Height:      queryInt(r, "height"),
		DurationMS:  queryInt(r, "durationMs"),
		TTL:         s.mediaCfg.UploadTTL,
		BlobPresent: func() bool { return s.blobPresent(claims.OrgID, sha) },
	})
	if err != nil {
		// The blob is already on disk. Leave it: it is content-addressed, so a
		// retry reuses it, and the reaper cannot see it because no row points at
		// it — an orphaned blob with no row is swept by the same GC pass that
		// handles uncommitted rows.
		s.mapErrR(w, r, err)
		return
	}

	writeJSON(w, http.StatusCreated, att)
}

// blobPresent reports whether the blob for (org, sha) can still be opened.
func (s *Server) blobPresent(orgID, sha string) bool {
	rd, err := s.blobs.Open(orgID, sha)
	if err != nil {
		return false
	}
	_ = rd.Close()
	return true
}

// mediaBodyError maps upload failures. Size overruns must surface as 413, not
// 400 or 500 — the client shows a "too large" message and a 5xx would look like
// our fault and trigger a retry of a request that can never succeed.
func (s *Server) mediaBodyError(w http.ResponseWriter, r *http.Request, err error) {
	var maxErr *http.MaxBytesError
	if errors.Is(err, blob.ErrTooLarge) || errors.As(err, &maxErr) {
		writeAPIError(w, r, http.StatusRequestEntityTooLarge, CodePayloadTooLarge,
			"file exceeds the maximum upload size")
		return
	}
	if errors.Is(err, blob.ErrBadKey) {
		writeErrR(w, r, http.StatusBadRequest, "invalid upload")
		return
	}
	s.mapErrR(w, r, err)
}

// queryInt reads an optional non-negative integer hint. These are display-only
// layout hints (see the migration); a malformed value is ignored rather than
// rejected, because failing an upload over a cosmetic field would be silly.
func queryInt(r *http.Request, key string) *int {
	raw := r.URL.Query().Get(key)
	if raw == "" {
		return nil
	}
	v, err := strconv.Atoi(raw)
	if err != nil || v < 0 || v > 1<<30 {
		return nil
	}
	return &v
}
