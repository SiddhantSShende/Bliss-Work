package consumer

import (
	"context"
	"log/slog"
	"time"

	"github.com/segmentio/kafka-go"

	"github.com/task-board/shared-kafkaauth"
)

// ── Why this file exists ─────────────────────────────────────────────────────
// A kafka-go consumer-group reader that subscribes to a topic which does not
// exist on the broker is handed EMPTY ASSIGNMENTS for every topic in the group —
// not just the missing one — and logs nothing at ERROR. Production auto-create
// is off, and billing.events.v1 (added to the group on 2026-10-21) was never put
// in infra/kafka/create-topics.sh, so from then on this service answered HTTP
// perfectly while consuming nothing: no task, DM, channel or meeting
// notification was created for a month, with lag growing on every partition and
// nothing in the logs.
//
// The topic is now created by create-topics.sh. This is the second line of
// defence: one absent topic must cost only that topic's events, loudly, and
// never silence every other notification.

const (
	// topicProbeAttempts x topicProbeDelay bounds how long New waits for the
	// broker to answer a metadata request before subscribing blind.
	topicProbeAttempts = 5
	topicProbeDelay    = 2 * time.Second
	// missingTopicRecheck is how often a dropped topic is looked for again.
	missingTopicRecheck = 30 * time.Second
)

// splitSubscribable partitions wanted into the topics the broker has and the ones
// it lacks, preserving order. When NOTHING wanted exists it returns wanted
// unchanged: an empty subscription is not a useful degraded mode, and the
// reader's own retry behaviour is what the service had before this guard.
func splitSubscribable(wanted []string, existing map[string]bool) (use, missing []string) {
	for _, t := range wanted {
		if existing[t] {
			use = append(use, t)
		} else {
			missing = append(missing, t)
		}
	}
	if len(use) == 0 {
		return wanted, nil
	}
	return use, missing
}

// brokerTopics lists every topic the cluster knows, via the same dialer (TLS/SASL
// included) the reader uses.
func brokerTopics(ctx context.Context, brokers []string) (map[string]bool, error) {
	dialer := kafkaauth.Dialer()
	if dialer == nil {
		dialer = kafka.DefaultDialer
	}
	var lastErr error
	for _, b := range brokers {
		conn, err := dialer.DialContext(ctx, "tcp", b)
		if err != nil {
			lastErr = err
			continue
		}
		parts, err := conn.ReadPartitions()
		_ = conn.Close()
		if err != nil {
			lastErr = err
			continue
		}
		out := make(map[string]bool, len(parts))
		for _, p := range parts {
			out[p.Topic] = true
		}
		return out, nil
	}
	return nil, lastErr
}

// resolveSubscription decides which of wanted this process can safely join the
// group with. If the broker cannot be asked at all it subscribes to everything,
// exactly as before this guard existed.
func resolveSubscription(brokers, wanted []string, log *slog.Logger) (use, missing []string) {
	for attempt := 1; attempt <= topicProbeAttempts; attempt++ {
		ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		existing, err := brokerTopics(ctx, brokers)
		cancel()
		if err == nil {
			use, missing = splitSubscribable(wanted, existing)
			if len(missing) > 0 {
				log.Error("kafka topics missing — subscribing without them; their events are NOT being consumed. "+
					"Create them (infra/kafka/create-topics.sh); this process restarts itself once they appear",
					"missing", missing, "subscribed", use)
			}
			return use, missing
		}
		if attempt < topicProbeAttempts {
			time.Sleep(topicProbeDelay)
			continue
		}
		log.Warn("could not verify kafka topics; subscribing to all", "error", err)
	}
	return wanted, nil
}

// watchMissingTopics runs only when resolveSubscription dropped something. Once a
// dropped topic exists it calls stop — the same graceful-exit-and-restart path
// every other unrecoverable condition here takes (see runBatch) — because a
// running kafka-go group reader never re-reads its subscription.
func (c *Consumer) watchMissingTopics(ctx context.Context) {
	ticker := time.NewTicker(missingTopicRecheck)
	defer ticker.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-ticker.C:
		}
		probe, cancel := context.WithTimeout(ctx, 5*time.Second)
		existing, err := brokerTopics(probe, c.brokers)
		cancel()
		if err != nil {
			continue
		}
		for _, t := range c.missingTopics {
			if existing[t] {
				c.log.Warn("a missing kafka topic now exists; restarting to subscribe to it", "topic", t)
				c.stop()
				return
			}
		}
	}
}
