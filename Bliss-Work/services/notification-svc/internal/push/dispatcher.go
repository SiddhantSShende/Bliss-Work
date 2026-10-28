package push

import (
	"context"
	"errors"
	"log/slog"
	"sync"
	"time"
)

// Sender is what the dispatcher needs from FCM (an interface so tests can use a fake).
type Sender interface {
	Send(ctx context.Context, token string, m Message) error
}

// Tokens is what the dispatcher needs from the device store.
type Tokens interface {
	TokensFor(ctx context.Context, userID string) ([]string, error)
	DeleteToken(ctx context.Context, token string) error
}

const (
	queueSize = 2048
	workers   = 4
)

// Dispatcher turns committed notifications into FCM sends, off the consumer's hot
// path. Delivery is best-effort by design: the notification row and the realtime
// websocket event are already durable, so a push that cannot be sent (FCM down,
// queue saturated) must never fail, slow or restart the Kafka consumer.
type Dispatcher struct {
	sender Sender
	tokens Tokens
	log    *slog.Logger
	queue  chan Notification
	wg     sync.WaitGroup
	// retryDelay is the pause before the single retry of a transient failure.
	retryDelay time.Duration
}

// NewDispatcher starts the workers. Cancel ctx and call Wait to drain.
func NewDispatcher(ctx context.Context, sender Sender, tokens Tokens, log *slog.Logger) *Dispatcher {
	d := &Dispatcher{sender: sender, tokens: tokens, log: log, queue: make(chan Notification, queueSize), retryDelay: time.Second}
	for i := 0; i < workers; i++ {
		d.wg.Add(1)
		go func() {
			defer d.wg.Done()
			for {
				select {
				case <-ctx.Done():
					return
				case n := <-d.queue:
					d.deliver(ctx, n)
				}
			}
		}()
	}
	return d
}

// Wait blocks until the workers have stopped (after the ctx given to NewDispatcher is cancelled).
func (d *Dispatcher) Wait() { d.wg.Wait() }

// Notify enqueues notifications for delivery. It never blocks: when the queue is
// full the push is dropped and logged — the in-app/websocket path still has it.
func (d *Dispatcher) Notify(ns []Notification) {
	for _, n := range ns {
		select {
		case d.queue <- n:
		default:
			d.log.Warn("push queue full; dropping push", "notificationId", n.ID, "recipientId", n.RecipientID)
		}
	}
}

func (d *Dispatcher) deliver(ctx context.Context, n Notification) {
	lookup, cancel := context.WithTimeout(ctx, 5*time.Second)
	tokens, err := d.tokens.TokensFor(lookup, n.RecipientID)
	cancel()
	if err != nil {
		d.log.Error("push: token lookup failed", "error", err, "notificationId", n.ID)
		return
	}
	if len(tokens) == 0 {
		return // recipient has no registered phone; nothing to push
	}
	msg := Build(n)
	for _, token := range tokens {
		d.sendOne(ctx, n, token, msg)
	}
}

// sendOne sends to one token, retrying a transient failure once, and removes a
// token FCM reports as permanently dead. The token itself is never logged: it is
// a credential that lets anyone with the sender key push to that phone.
func (d *Dispatcher) sendOne(ctx context.Context, n Notification, token string, msg Message) {
	var err error
	for attempt := 0; attempt < 2; attempt++ {
		sendCtx, cancel := context.WithTimeout(ctx, 15*time.Second)
		err = d.sender.Send(sendCtx, token, msg)
		cancel()
		if err == nil || !errors.Is(err, ErrTransient) {
			break
		}
		select {
		case <-ctx.Done():
			return
		case <-time.After(d.retryDelay):
		}
	}
	switch {
	case err == nil:
		d.log.Info("push sent", "notificationId", n.ID, "recipientId", n.RecipientID, "kind", n.Kind)
	case errors.Is(err, ErrUnregistered):
		if derr := d.tokens.DeleteToken(ctx, token); derr != nil {
			d.log.Error("push: removing dead token failed", "error", derr)
			return
		}
		d.log.Info("push: removed unregistered device token", "recipientId", n.RecipientID)
	default:
		d.log.Error("push send failed", "error", err, "notificationId", n.ID, "recipientId", n.RecipientID)
	}
}
