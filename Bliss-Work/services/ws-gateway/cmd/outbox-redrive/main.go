// Command outbox-redrive replays parked replay-outbox writes into Redis.
//
// When a recipient's replay-outbox write cannot succeed, the consumer parks it on
// a Kafka topic (WS_FANOUT_PARK_TOPIC) so the Kafka offset can move; those
// recipients would otherwise not see the event if they reconnect and replay. This
// is the operator step that finishes the write once the cause is fixed (a wrong-
// typed key removed, a Redis shard back).
//
// It is safe to run at any time and as often as needed: the write is the same
// idempotent ZADD the consumer would have made, a late write lands in the correct
// place in the user's replay order, and records older than the outbox retains are
// skipped. It reads the topic directly rather than through a consumer group, so it
// creates and moves no group or offset, and it never deletes anything.
//
// Without -apply it only reads and reports. Exit status is non-zero if any write
// failed; run it again.
//
//	outbox-redrive            # dry run
//	outbox-redrive -apply     # perform the writes
//	outbox-redrive -apply -max 100
package main

import (
	"context"
	"flag"
	"fmt"
	"os"
	"os/signal"
	"syscall"

	"github.com/task-board/shared-kafkaauth"
	"github.com/task-board/ws-gateway/internal/config"
	"github.com/task-board/ws-gateway/internal/durable"
	"github.com/task-board/ws-gateway/internal/store"
)

func main() { os.Exit(run()) }

func run() int {
	apply := flag.Bool("apply", false, "perform the writes (default: dry run)")
	max := flag.Int("max", 0, "stop after this many parked records (0 = all)")
	topic := flag.String("topic", "", "parked topic (default: WS_FANOUT_PARK_TOPIC)")
	flag.Parse()

	cfg := config.Load()
	if *topic == "" {
		*topic = cfg.ParkTopic
	}
	if *topic == "" {
		fmt.Fprintln(os.Stderr, "no parked topic configured (WS_FANOUT_PARK_TOPIC is empty)")
		return 2
	}
	if err := kafkaauth.Validate(); err != nil {
		fmt.Fprintln(os.Stderr, "kafka security config invalid:", err)
		return 2
	}

	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()

	st, err := store.New(cfg.RedisURL)
	if err != nil {
		fmt.Fprintln(os.Stderr, "redis:", err)
		return 2
	}
	defer func() { _ = st.Close() }()

	src, err := durable.OpenKafkaSource(ctx, cfg.KafkaBrokers, *topic)
	if err != nil {
		fmt.Fprintln(os.Stderr, "open parked topic:", err)
		return 2
	}
	defer func() { _ = src.Close() }()

	mode := "DRY RUN"
	if *apply {
		mode = "APPLY"
	}
	fmt.Printf("outbox-redrive [%s] topic=%s\n", mode, *topic)
	stats, err := durable.Redrive(ctx, src, st, durable.RedriveOptions{Apply: *apply, Max: *max})
	written := "written"
	if !*apply {
		written = "would_write" // dry run: nothing was written
	}
	fmt.Printf("records=%d undecodable=%d expired=%d recipients=%d %s=%d failed=%d\n",
		stats.Records, stats.Undecodable, stats.Expired, stats.Recipients, written, stats.Written, stats.Failed)
	if err != nil {
		fmt.Fprintln(os.Stderr, "redrive:", err)
		return 1
	}
	return 0
}
