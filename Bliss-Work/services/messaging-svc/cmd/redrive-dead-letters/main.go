// Command redrive-dead-letters re-applies events a Kafka consumer parked in
// consumer_dead_letters, and closes the rows that succeed.
//
// A consumer parks an event (rather than retrying it forever or dropping it) when
// the event would not apply after a bounded number of attempts — see
// internal/kafka.TaskProjectionConsumer.process. Once the CAUSE is fixed (for the
// motivating case: auth-svc's POST /internal/users/reproject/{org} gave the
// assignee an email in user_projection) this tool runs the original events back
// through the same handler. Every write the handler makes is an idempotent
// upsert, so re-driving an event that was partly applied is safe, and running the
// tool twice is safe.
//
// Dry-run is the default. It decrypts nothing it does not have to and writes
// nothing: it prints, per parked event, the coordinates, type, reason and age.
//
// Usage (inside a messaging-svc container, which already has DATABASE_URL and the
// data-encryption settings):
//
//	/app/redrive-dead-letters                  # dry run: list what is parked
//	/app/redrive-dead-letters -apply           # re-apply, resolve the ones that succeed
//	/app/redrive-dead-letters -apply -limit 20 -consumer task_projector
package main

import (
	"context"
	"flag"
	"log/slog"
	"os"
	"os/signal"
	"syscall"

	"github.com/task-board/messaging-svc/internal/config"
	"github.com/task-board/messaging-svc/internal/crypto"
	"github.com/task-board/messaging-svc/internal/kafka"
	"github.com/task-board/messaging-svc/internal/store"
)

func main() {
	apply := flag.Bool("apply", false, "re-apply the parked events (default: dry run, list only)")
	consumer := flag.String("consumer", "task_projector", "which consumer's dead letters to process")
	limit := flag.Int("limit", 100, "maximum events to process in this run")
	flag.Parse()

	log := slog.New(slog.NewJSONHandler(os.Stdout, &slog.HandlerOptions{Level: slog.LevelInfo}))

	if *consumer != "task_projector" {
		log.Error("only the task_projector consumer can be re-driven", "consumer", *consumer)
		os.Exit(2)
	}

	cfg, err := config.Load()
	if err != nil {
		log.Error("config load failed", "err", err)
		os.Exit(1)
	}
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()

	cryptor, err := crypto.Build(crypto.Settings{
		KEKProvider:       cfg.Data.KEKProvider,
		MasterPassphrase:  cfg.Data.MasterPassphrase,
		MasterSalt:        cfg.Data.MasterSalt,
		KEKVersion:        cfg.Data.KEKVersion,
		DEKCacheTTLSecond: cfg.Data.DEKCacheTTLSecond,
		KMSBackend:        cfg.Data.KMSBackend,
		KMSKeyID:          cfg.Data.KMSKeyID,
		VaultAddr:         cfg.Data.VaultAddr,
		VaultToken:        cfg.Data.VaultToken,
	})
	if err != nil {
		log.Error("cryptor init failed", "err", err)
		os.Exit(1)
	}
	st, err := store.New(ctx, cfg.DatabaseURL, cryptor)
	if err != nil {
		log.Error("db connect failed", "err", err)
		os.Exit(1)
	}
	defer st.Close()

	records, err := st.ListUnresolvedDeadLetters(ctx, *consumer, *limit)
	if err != nil {
		log.Error("list dead letters failed", "err", err)
		os.Exit(1)
	}
	log.Info("dead letters found", "consumer", *consumer, "count", len(records), "apply", *apply)

	projector := kafka.NewTaskProjectionRedriver(st, log)
	var resolved, failed, unrecoverable int
	for _, r := range records {
		// Coordinates and ids only — never the payload, which carries task text.
		attrs := []any{"id", r.ID, "topic", r.Topic, "partition", r.Partition, "offset", r.Offset,
			"eventId", r.EventID, "type", r.EventType, "reason", r.Reason, "attempts", r.Attempts,
			"quarantinedAt", r.QuarantinedAt}
		if len(r.Payload) == 0 {
			// Unparseable events are parked without a payload (nothing to encrypt it
			// under). They cannot be re-applied from here; the original is in Kafka
			// at the logged coordinates for as long as retention allows.
			log.Warn("no stored payload; cannot re-drive from here", attrs...)
			unrecoverable++
			continue
		}
		if !*apply {
			log.Info("would re-apply", attrs...)
			continue
		}
		if err := projector.Reapply(ctx, r.Payload); err != nil {
			log.Warn("re-apply failed; leaving parked", append(attrs, "err", err)...)
			failed++
			continue
		}
		if err := st.ResolveDeadLetter(ctx, r.ID, "redriven"); err != nil {
			log.Error("applied but could not mark resolved; re-running is safe", append(attrs, "err", err)...)
			failed++
			continue
		}
		log.Info("re-applied and resolved", attrs...)
		resolved++
	}
	log.Info("done", "resolved", resolved, "failed", failed, "unrecoverable", unrecoverable, "apply", *apply)
	if failed > 0 {
		os.Exit(1)
	}
}
