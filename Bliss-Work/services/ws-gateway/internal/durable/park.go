package durable

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"time"

	"github.com/segmentio/kafka-go"

	"github.com/task-board/shared-kafkaauth"
)

// ParkedVersion is the schema version of Record. A reader refuses a version it
// does not know rather than guessing.
const ParkedVersion = 1

// Parking reasons. Bounded: they label a metric.
const (
	ReasonRejected = "rejected" // Redis refused the write for this key, repeatedly
	ReasonTimeout  = "timeout"  // failed for longer than ParkPolicy.After while Redis served others
)

// maxRecipientsPerRecord keeps one parked message far below the broker's default
// 1 MiB message limit even with a full-size payload.
const maxRecipientsPerRecord = 2000

// maxParkedBytes is the largest message the parker will try to produce.
const maxParkedBytes = 900 << 10

// ErrTooLarge means the event's own payload cannot fit in a parked record, so it
// cannot be parked at all and stays uncommitted.
var ErrTooLarge = errors.New("durable: parked record exceeds the message size limit")

// Record is the unit written to the parked topic: everything needed to finish an
// outbox write that could not be made, and enough provenance to find the source
// record. Recipients are only the users still owed — never the whole audience.
type Record struct {
	V          int       `json:"v"`
	ParkedAt   time.Time `json:"parkedAt"`
	Reason     string    `json:"reason"`
	Attempts   int       `json:"attempts"`
	Err        string    `json:"err,omitempty"`
	Topic      string    `json:"topic"`
	Partition  int       `json:"partition"`
	Offset     int64     `json:"offset"`
	EventID    string    `json:"eventId,omitempty"`
	Type       string    `json:"type,omitempty"`
	ScoreMs    int64     `json:"scoreMs"`
	Outbox     []byte    `json:"outbox"` // base64 in JSON; exactly the bytes the outbox would have held
	Recipients []string  `json:"recipients"`
}

// Parker durably records an owed outbox write somewhere other than Redis.
type Parker interface {
	// Park returns nil only once every record is durably stored.
	Park(ctx context.Context, rec Record) error
}

// ParkPolicy decides when an owed write is given up on — not by dropping it, but
// by parking it.
type ParkPolicy struct {
	// RejectedAttempts is how many times Redis must have refused a recipient's
	// write (counted per recipient, consecutively) before it is parked. Small: a
	// server that answers "no" about the key is not going to say yes.
	RejectedAttempts int
	// After is how long an owed write may keep failing before it is parked, when
	// the failure is not a rejection (so it may be an outage rather than the key).
	// It applies only while the store is demonstrably serving other writes RIGHT
	// NOW: during a general outage nothing is parked, because the source records
	// are still in Kafka and the right behaviour is to wait.
	After time.Duration
}

// Select returns the owed users to park now. refusals is each owed recipient's
// current run of consecutive refusals (see Rejected); healthy must mean "a write
// landed in the attempt just made, or very recently", not "one ever did".
func (p ParkPolicy) Select(age time.Duration, healthy bool, owed []string, refusals map[string]int) []string {
	if p.After > 0 && healthy && age >= p.After {
		return append([]string(nil), owed...)
	}
	if p.RejectedAttempts <= 0 {
		return nil
	}
	var out []string
	for _, u := range owed {
		if refusals[u] >= p.RejectedAttempts {
			out = append(out, u)
		}
	}
	return out
}

// Reason names why Select chose to park, for the metric and the record.
func (p ParkPolicy) Reason(age time.Duration, healthy bool) string {
	if p.After > 0 && healthy && age >= p.After {
		return ReasonTimeout
	}
	return ReasonRejected
}

// NextRefusals carries per-recipient refusal runs forward one attempt: a
// recipient refused again has its run extended, one that was not refused (it
// landed, or merely failed to be served) starts over.
func NextRefusals(prev map[string]int, rejected []string) map[string]int {
	if len(rejected) == 0 {
		return nil
	}
	next := make(map[string]int, len(rejected))
	for _, u := range rejected {
		next[u] = prev[u] + 1
	}
	return next
}

// KafkaParker parks records on a Kafka topic.
//
// Kafka is the right store for this: the gateway already depends on it, it is
// independent of the Redis whose writes are failing (a per-shard Redis fault
// cannot also take out the parking place), it is replicated, and its retention
// and consumers are already operated. The produce uses acks=all and its error is
// returned, so a failure to park leaves the offset uncommitted and the write
// owed — never a silent drop.
type KafkaParker struct {
	w *kafka.Writer
}

// NewKafkaParker returns a parker producing to topic. The topic must exist
// (auto-creation is off on the brokers; see infra/kafka/create-topics.sh).
func NewKafkaParker(brokers []string, topic string) *KafkaParker {
	return &KafkaParker{w: &kafka.Writer{
		Addr:         kafka.TCP(brokers...),
		Transport:    kafkaauth.Transport(),
		Topic:        topic,
		Balancer:     &kafka.Hash{},
		RequiredAcks: kafka.RequireAll,
		BatchTimeout: 10 * time.Millisecond,
		WriteTimeout: 10 * time.Second,
	}}
}

func (p *KafkaParker) Close() error { return p.w.Close() }

func (p *KafkaParker) Park(ctx context.Context, rec Record) error {
	msgs, err := Encode(rec)
	if err != nil {
		return err
	}
	return p.w.WriteMessages(ctx, msgs...)
}

// ErrTopicMissing means the broker answered and the topic does not exist.
var ErrTopicMissing = errors.New("durable: parked topic does not exist")

// CheckTopic reports whether the parked topic exists. ErrTopicMissing means the
// broker answered and it is not there (a configuration error that would otherwise
// surface only when the first park is attempted, hours or days after a deploy); any
// other error means the broker could not be asked, which says nothing about the
// topic and which the consumer's own connection will report loudly anyway.
func CheckTopic(ctx context.Context, brokers []string, topic string) error {
	d := kafkaauth.Dialer()
	if d == nil {
		d = &kafka.Dialer{Timeout: 10 * time.Second}
	}
	conn, err := d.DialContext(ctx, "tcp", brokers[0])
	if err != nil {
		return err
	}
	defer conn.Close()
	ps, err := conn.ReadPartitions(topic)
	if err != nil {
		if errors.Is(err, kafka.UnknownTopicOrPartition) {
			return ErrTopicMissing
		}
		return err
	}
	if len(ps) == 0 {
		return ErrTopicMissing
	}
	return nil
}

// Encode turns rec into one or more Kafka messages, splitting a long recipient
// list so each stays well inside the message limit. The key is the event id so a
// given event's records share a partition.
func Encode(rec Record) ([]kafka.Message, error) {
	rec.V = ParkedVersion
	key := []byte(rec.EventID)
	if len(key) == 0 {
		key = []byte(fmt.Sprintf("%s/%d/%d", rec.Topic, rec.Partition, rec.Offset))
	}
	var out []kafka.Message
	for rest := rec.Recipients; len(rest) > 0; {
		n := min(maxRecipientsPerRecord, len(rest))
		part := rec
		part.Recipients = rest[:n]
		rest = rest[n:]
		b, err := json.Marshal(part)
		if err != nil {
			return nil, err
		}
		if len(b) > maxParkedBytes {
			return nil, ErrTooLarge
		}
		out = append(out, kafka.Message{Key: key, Value: b})
	}
	return out, nil
}

// Decode parses one parked message.
func Decode(value []byte) (Record, error) {
	var rec Record
	if err := json.Unmarshal(value, &rec); err != nil {
		return Record{}, err
	}
	if rec.V != ParkedVersion {
		return Record{}, fmt.Errorf("durable: unsupported parked record version %d", rec.V)
	}
	if len(rec.Recipients) == 0 || len(rec.Outbox) == 0 {
		return Record{}, errors.New("durable: parked record has no recipients or payload")
	}
	return rec, nil
}
