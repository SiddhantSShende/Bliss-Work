// Package delivery owns the gateway-side translation of client `message.ack`
// frames into POSTs against messaging-svc's internal /delivered endpoint.
//
// Design rationale (Phase 5):
//
//   - The gateway must NOT become a Kafka producer (that would force it to
//     carry its own outbox + DB to preserve exactly-once semantics). Instead
//     we forward the ack to messaging-svc, which already has an outbox, and
//     let it emit the canonical MessageDelivered event from there.
//
//   - We batch acks per (recipient, sender, thread) over a 500 ms window so a
//     receiver who just opened a thread with 50 unread messages doesn't fire
//     50 HTTP calls — one call carries an array of messageIds.
//
//   - The dispatcher is owned by the Server (one instance per process) and is
//     drained on shutdown by closing its context.
package delivery

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"log/slog"
	"net/http"
	"sync"
	"time"

	"github.com/google/uuid"
	"github.com/task-board/shared-backoff"
	"github.com/task-board/ws-gateway/internal/httpx"
	"github.com/task-board/ws-gateway/internal/metrics"
	"github.com/task-board/ws-gateway/internal/safego"
)

// flushInterval bounds the per-recipient batching window.
const flushInterval = 500 * time.Millisecond

// httpTimeout caps a single ack POST so a slow messaging-svc can't pin the
// dispatcher goroutine forever. This is the PER-ATTEMPT timeout (enforced by
// http.Client.Timeout); the retry loop below can make up to maxAttempts of
// these back-to-back, plus short backoff sleeps in between.
const httpTimeout = 5 * time.Second

// Retry policy for a single batch POST. The delivered status is a best-effort
// UX signal, so we want a *bounded* number of cheap retries to ride out a
// transient blip (a redeploy, a brief GC pause in messaging-svc) without ever
// blocking the dispatcher's flush loop for long.
const (
	// maxAttempts is the total number of POST attempts (1 initial + 2 retries).
	maxAttempts = 3
)

// retryPolicy is capped exponential with full jitter (shared/backoff), sized
// short for this dispatcher: 100ms base doubling to a 1s ceiling, since a
// blocked flush loop is the cost of a slow backoff and the delivered status
// is best-effort UX, not correctness.
var retryPolicy = backoff.Policy{Base: 100 * time.Millisecond, Max: 1 * time.Second}

// Circuit breaker. When messaging-svc is sustainedly down, retrying every
// batch wastes the full retry budget (and up to maxAttempts*httpTimeout of
// wall-clock) on a call we already know will fail. After cbThreshold
// consecutive failures we OPEN the breaker and fail-fast (drop immediately,
// no HTTP, no retries) for cbCooldown; the first flush after the cooldown is
// a half-open trial that either closes the breaker (success) or re-opens it.
const (
	cbThreshold = 5
	cbCooldown  = 10 * time.Second
)

// maxPendingPerRecipient bounds the per-recipient pending set. A misbehaving
// or compromised client could otherwise spew thousands of fake messageIds per
// second; the per-frame cap (64) is not enough on its own. New ids beyond the
// cap are silently dropped — losing a "delivered" status is a soft failure.
const maxPendingPerRecipient = 1024

// maxIDsPerPost is messaging-svc's per-request cap on messageIds
// (internal_delivery.go truncates anything beyond it and still answers 204), so
// a larger pending set is sent as several POSTs instead of losing the tail.
const maxIDsPerPost = 256

// maxParallelFlushes bounds how many recipients' batches flushDue POSTs at the
// same time, so one slow recipient's retry budget (up to
// maxAttempts*httpTimeout) no longer serialises every other recipient's flush.
const maxParallelFlushes = 8

// Dispatcher batches delivery acks per recipient and ships them to messaging-svc.
type Dispatcher struct {
	baseURL string
	token   string
	client  *http.Client
	log     *slog.Logger

	mu      sync.Mutex
	pending map[string]*batch // key = recipientUserId

	// cbMu guards the circuit-breaker counters. Kept separate from mu so a POST
	// in flight never holds the lock that Ack() needs to enqueue new acks.
	cbMu        sync.Mutex
	cbFailures  int       // consecutive failed flushes
	cbOpenUntil time.Time // breaker is open (fail-fast) until this instant
}

type batch struct {
	recipientID string
	msgIDs      map[string]struct{} // dedupe within a window
	first       time.Time
}

// New constructs a Dispatcher. Caller MUST call Run(ctx) once.
func New(baseURL, token string, log *slog.Logger) *Dispatcher {
	return &Dispatcher{
		baseURL: baseURL,
		token:   token,
		client:  httpx.NewClient(httpTimeout),
		log:     log,
		pending: make(map[string]*batch),
	}
}

// Run drives the periodic flush; returns when ctx is done.
func (d *Dispatcher) Run(ctx context.Context) {
	ticker := time.NewTicker(flushInterval / 2)
	defer ticker.Stop()
	for {
		select {
		case <-ctx.Done():
			// Use a fresh context for the shutdown drain so an already-done
			// parent doesn't immediately abort the final HTTP call.
			d.flushAll(context.Background())
			return
		case <-ticker.C:
			d.flushDue(ctx)
		}
	}
}

// Ack queues a (recipient, messageId) pair for the next flush. Safe to call
// from multiple goroutines. Ids that are not UUIDs are dropped here: messaging-svc
// 400s a whole batch on one bad id, so a single garbage id from a client would
// otherwise fail every other ack batched with it.
func (d *Dispatcher) Ack(recipientID, messageID string) {
	if !isUUID(recipientID) || !isUUID(messageID) {
		return
	}
	d.mu.Lock()
	defer d.mu.Unlock()
	b, ok := d.pending[recipientID]
	if !ok {
		b = &batch{recipientID: recipientID, msgIDs: make(map[string]struct{}), first: time.Now()}
		d.pending[recipientID] = b
	}
	if len(b.msgIDs) >= maxPendingPerRecipient {
		return
	}
	b.msgIDs[messageID] = struct{}{}
}

func (d *Dispatcher) flushDue(ctx context.Context) {
	d.mu.Lock()
	due := make([]*batch, 0)
	for k, b := range d.pending {
		if time.Since(b.first) >= flushInterval {
			due = append(due, b)
			delete(d.pending, k)
		}
	}
	d.mu.Unlock()

	// Send concurrently (bounded) so one recipient's retries/timeouts don't
	// hold up everyone else's acks. Waiting keeps ticks from overlapping.
	sem := make(chan struct{}, maxParallelFlushes)
	var wg sync.WaitGroup
	for _, b := range due {
		sem <- struct{}{}
		wg.Add(1)
		go func(b *batch) {
			defer wg.Done()
			defer func() { <-sem }()
			safego.Guard(d.log, "ws-gateway.delivery-flush", func() { d.send(ctx, b) })
		}(b)
	}
	wg.Wait()
}

func (d *Dispatcher) flushAll(ctx context.Context) {
	d.mu.Lock()
	all := make([]*batch, 0, len(d.pending))
	for k, b := range d.pending {
		all = append(all, b)
		delete(d.pending, k)
	}
	d.mu.Unlock()
	for _, b := range all {
		d.send(ctx, b)
	}
}

type ackBody struct {
	RecipientID string   `json:"recipientId"`
	MessageIDs  []string `json:"messageIds"`
}

// send POSTs the batch to messaging-svc's internal endpoint with a bounded
// retry. Phase 5's delivered status is a best-effort UX signal, so we retry a
// transient failure a few times (exponential backoff + jitter, total bounded)
// and, on final failure, drop the batch and log — exactly the original
// behavior, just after exhausting the retry budget. A sustained outage trips
// the circuit breaker so subsequent flushes fail-fast instead of each burning
// the full budget. If a single batch is ultimately dropped, the worst case is
// a stuck "Sent" badge until the recipient calls /read (which flips to "Seen").
func (d *Dispatcher) send(ctx context.Context, b *batch) {
	ids := make([]string, 0, len(b.msgIDs))
	for id := range b.msgIDs {
		ids = append(ids, id)
	}
	// messaging-svc silently truncates a request to maxIDsPerPost ids, so send
	// the rest as further requests rather than dropping them.
	for start := 0; start < len(ids); start += maxIDsPerPost {
		end := start + maxIDsPerPost
		if end > len(ids) {
			end = len(ids)
		}
		d.sendChunk(ctx, b.recipientID, ids[start:end])
	}
}

func (d *Dispatcher) sendChunk(ctx context.Context, recipientID string, ids []string) {
	payload, err := json.Marshal(ackBody{RecipientID: recipientID, MessageIDs: ids})
	if err != nil {
		return
	}

	// Fail fast while the breaker is open: messaging-svc is (recently) down,
	// so don't spend httpTimeout*maxAttempts only to drop the batch anyway.
	if d.breakerOpen() {
		metrics.StageTerminalTotal.WithLabelValues(metrics.StageAckPost).Inc()
		d.log.Warn("delivery ack skipped: circuit open", "recipient", recipientID, "count", len(ids))
		return
	}

	url := fmt.Sprintf("%s/internal/messages/delivered", d.baseURL)
	reqID := requestIDFromContext(ctx)

	var lastErr error
	retryable := false
	for attempt := 1; attempt <= maxAttempts; attempt++ {
		retryable, err = d.postOnce(ctx, url, payload, reqID)
		if err == nil {
			d.recordSuccess()
			return
		}
		lastErr = err
		// A non-retryable error (e.g. 4xx other than 429, or a malformed
		// request) won't get better by retrying — stop and fall through to the
		// drop-and-log path below.
		if !retryable || attempt == maxAttempts {
			break
		}
		// Backoff before the next attempt. Abort early if the dispatcher's
		// context is cancelled (shutdown) so we don't delay the drain.
		if !retryPolicy.Sleep(ctx.Done(), attempt) {
			break
		}
	}

	// A non-retryable failure (a 4xx other than 429) means messaging-svc is up
	// and rejected this particular request; it says nothing about the service's
	// health, so it must not count toward the breaker (otherwise a handful of
	// rejected batches would drop everyone's acks for cbCooldown).
	if retryable {
		d.recordFailure()
	}
	metrics.StageTerminalTotal.WithLabelValues(metrics.StageAckPost).Inc()
	d.log.Warn("delivery ack POST failed after retries",
		"recipient", recipientID, "count", len(ids), "attempts", maxAttempts, "retryable", retryable, "err", lastErr)
}

func isUUID(s string) bool {
	_, err := uuid.Parse(s)
	return err == nil
}

// postOnce performs a single POST attempt. It returns (retryable, err): err is
// nil on a 2xx; otherwise retryable reports whether a retry could plausibly
// succeed (transport errors, 429, and 5xx are retryable; other 4xx are not).
func (d *Dispatcher) postOnce(ctx context.Context, url string, payload []byte, reqID string) (retryable bool, err error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, url, bytes.NewReader(payload))
	if err != nil {
		return false, err
	}
	req.Header.Set("Content-Type", "application/json")
	if d.token != "" {
		req.Header.Set("X-Internal-Token", d.token)
	}
	if reqID != "" {
		req.Header.Set("X-Request-Id", reqID)
	}
	started := time.Now()
	resp, err := d.client.Do(req)
	metrics.AckPostDurationSeconds.Observe(time.Since(started).Seconds())
	if err != nil {
		metrics.StageError(metrics.StageAckPost, err)
		// Don't retry once the context is done (shutdown / parent cancel) —
		// there is no point and the drain should finish promptly.
		return ctx.Err() == nil, err
	}
	defer resp.Body.Close()
	if resp.StatusCode >= 400 {
		metrics.StageError(metrics.StageAckPost, fmt.Errorf("status %d", resp.StatusCode))
		retry := resp.StatusCode >= 500 || resp.StatusCode == http.StatusTooManyRequests
		return retry, fmt.Errorf("delivery ack non-2xx: status %d", resp.StatusCode)
	}
	return false, nil
}

// breakerOpen reports whether the circuit breaker is currently open (fail-fast).
func (d *Dispatcher) breakerOpen() bool {
	d.cbMu.Lock()
	defer d.cbMu.Unlock()
	return !d.cbOpenUntil.IsZero() && time.Now().Before(d.cbOpenUntil)
}

// recordSuccess closes the breaker and resets the failure counter.
func (d *Dispatcher) recordSuccess() {
	d.cbMu.Lock()
	d.cbFailures = 0
	d.cbOpenUntil = time.Time{}
	d.cbMu.Unlock()
}

// recordFailure counts a fully-failed flush and opens the breaker once the
// consecutive-failure threshold is crossed.
func (d *Dispatcher) recordFailure() {
	d.cbMu.Lock()
	d.cbFailures++
	if d.cbFailures >= cbThreshold {
		d.cbOpenUntil = time.Now().Add(cbCooldown)
		// Half-open after the cooldown: reset the counter to threshold-1 so the
		// next single failure re-opens immediately rather than needing a fresh
		// run of cbThreshold failures.
		d.cbFailures = cbThreshold - 1
	}
	d.cbMu.Unlock()
}

// CtxRequestID is the context key under which callers may stash an
// X-Request-Id for the dispatcher to forward onto its outbound POST. Batches
// normally flush from the Run loop's context (which carries no request id), so
// propagation is best-effort: if the key is absent the header is simply
// omitted, exactly as before.
type ctxKey struct{}

// CtxRequestID is the exported context key for the forwarded request id.
var CtxRequestID = ctxKey{}

func requestIDFromContext(ctx context.Context) string {
	if v, ok := ctx.Value(CtxRequestID).(string); ok {
		return v
	}
	return ""
}
