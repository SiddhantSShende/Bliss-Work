package durable

import (
	"context"
	"errors"
	"log/slog"
	"time"

	"github.com/task-board/ws-gateway/internal/metrics"
)

// AnnounceParking states, once at startup, whether unwritable replay-outbox writes
// can be parked, and checks the topic they would be parked on. A non-nil error
// means the process must not start (the caller exits).
//
// Disabled (empty topic) is a supported configuration but not a quiet one: it
// restores the behaviour where a recipient whose write can never succeed holds its
// partition's offset indefinitely, so it is logged at WARN and exported as
// ws_fanout_parking_enabled == 0 (alert WSGatewayParkingDisabled).
//
// A missing topic would otherwise be discovered by the first write that needs it —
// possibly days later, mid-incident. Failing the start is the loud, early version
// of the same fact. A broker that cannot be asked right now is not a missing
// topic: the consumer's own connection reports that.
func AnnounceParking(log *slog.Logger, brokers []string, topic string, after time.Duration) error {
	if topic == "" {
		metrics.ParkingEnabled.Set(0)
		log.Warn("replay-outbox PARKING IS DISABLED (WS_FANOUT_PARK_TOPIC is empty): a recipient whose " +
			"outbox write can never succeed will hold its partition's Kafka offset indefinitely and, after " +
			"5000 uncommittable records, pause consumption (alert WSGatewayParkingDisabled)")
		return nil
	}
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	switch err := CheckTopic(ctx, brokers, topic); {
	case errors.Is(err, ErrTopicMissing):
		log.Error("replay-outbox parking is enabled but its topic does not exist; create it "+
			"(infra/kafka/create-topics.sh) or set WS_FANOUT_PARK_TOPIC= to disable parking", "topic", topic)
		return err
	case err != nil:
		log.Warn("could not verify the parked topic at startup; continuing", "topic", topic, "err", err)
	}
	metrics.ParkingEnabled.Set(1)
	log.Info("replay-outbox parking enabled", "topic", topic, "timeoutAfter", after.String())
	return nil
}
