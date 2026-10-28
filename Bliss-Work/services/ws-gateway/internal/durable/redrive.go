package durable

import (
	"context"
	"errors"
	"fmt"
	"io"
	"time"

	"github.com/segmentio/kafka-go"

	"github.com/task-board/shared-kafkaauth"
)

// OutboxWriter is the slice of the Redis store a redrive writes through.
type OutboxWriter interface {
	AppendOutboxMulti(ctx context.Context, userIDs []string, scoreMs int64, raw []byte) error
}

// Source yields parked messages and returns io.EOF when there are no more.
type Source interface {
	Next(ctx context.Context) (kafka.Message, error)
}

// RedriveOptions configures one redrive run.
type RedriveOptions struct {
	// Apply performs the writes. Without it the run only reads and reports what it
	// would do.
	Apply bool
	// MaxAge drops records older than the replay outbox would keep them for: the
	// write would be accepted and expire (or be trimmed away) immediately, and
	// refreshing a key's TTL for data nobody can replay is churn, not recovery.
	// Zero means 24h, the store's outboxTTL.
	MaxAge time.Duration
	// Chunk is the recipients per pipelined write. Zero means 500, the size the
	// consumers use.
	Chunk int
	// Max stops after this many parked records (0 = no limit) so a first run can
	// be small.
	Max int
	// Now is the clock; nil means time.Now.
	Now func() time.Time
}

// RedriveStats is what one run did. Records counts messages read; Written and
// Failed count recipients of records that were redriven (not expired, not
// undecodable).
type RedriveStats struct {
	Records     int // parked records read
	Undecodable int // records this version cannot read (kept in the topic)
	Expired     int // records older than MaxAge
	Recipients  int // recipients across decodable records, including expired ones
	Written     int // recipients written (or that would be, without Apply)
	Failed      int // recipients whose write failed; run again
}

// Redrive replays parked records into the recipients' outboxes.
//
// It is safe to run repeatedly, concurrently with live traffic, and over records
// that were already redriven: the write is the same idempotent ZADD of the same
// member at the same score the original write would have made, so a repeat changes
// nothing and a late write lands in its correct place in the user's replay order.
// It never deletes or commits anything — the parked topic is read directly, not
// through a consumer group, so no group or offset is created or moved; retention
// removes records on its own schedule.
//
// A write failure does not stop the run: the remaining records are still tried
// and the failure is reflected in Failed and in the returned error, so the
// operator re-runs (the records are still there).
func Redrive(ctx context.Context, src Source, st OutboxWriter, opt RedriveOptions) (RedriveStats, error) {
	if opt.MaxAge <= 0 {
		opt.MaxAge = 24 * time.Hour
	}
	if opt.Chunk <= 0 {
		opt.Chunk = 500
	}
	now := opt.Now
	if now == nil {
		now = time.Now
	}
	var stats RedriveStats
	for opt.Max == 0 || stats.Records < opt.Max {
		m, err := src.Next(ctx)
		if errors.Is(err, io.EOF) {
			break
		}
		if err != nil {
			return stats, fmt.Errorf("read parked topic: %w", err)
		}
		stats.Records++
		rec, err := Decode(m.Value)
		if err != nil {
			stats.Undecodable++
			continue
		}
		stats.Recipients += len(rec.Recipients)
		if now().Sub(time.UnixMilli(rec.ScoreMs)) > opt.MaxAge {
			stats.Expired++
			continue
		}
		for ids := rec.Recipients; len(ids) > 0; {
			n := min(opt.Chunk, len(ids))
			ch := ids[:n]
			ids = ids[n:]
			if !opt.Apply {
				stats.Written += len(ch)
				continue
			}
			if err := st.AppendOutboxMulti(ctx, ch, rec.ScoreMs, rec.Outbox); err != nil {
				failed, _ := Split(err, ch)
				stats.Failed += len(failed)
				stats.Written += len(ch) - len(failed)
				if ctx.Err() != nil {
					return stats, ctx.Err()
				}
				continue
			}
			stats.Written += len(ch)
		}
	}
	if stats.Failed > 0 {
		return stats, fmt.Errorf("%d recipient writes failed; run again", stats.Failed)
	}
	return stats, nil
}

// KafkaSource reads every partition of topic from the beginning to the end offset
// current when it was opened, one partition after another, without a consumer
// group.
type KafkaSource struct {
	brokers []string
	topic   string
	parts   []kafka.Partition
	ends    map[int]int64
	cur     int
	reader  *kafka.Reader
}

// OpenKafkaSource resolves the topic's partitions and their current end offsets.
func OpenKafkaSource(ctx context.Context, brokers []string, topic string) (*KafkaSource, error) {
	d := kafkaauth.Dialer()
	if d == nil {
		d = &kafka.Dialer{Timeout: 10 * time.Second}
	}
	conn, err := d.DialContext(ctx, "tcp", brokers[0])
	if err != nil {
		return nil, err
	}
	defer conn.Close()
	all, err := conn.ReadPartitions(topic)
	if err != nil {
		return nil, err
	}
	s := &KafkaSource{brokers: brokers, topic: topic, parts: all, ends: map[int]int64{}}
	for _, p := range all {
		pc, err := d.DialLeader(ctx, "tcp", brokers[0], topic, p.ID)
		if err != nil {
			return nil, err
		}
		first, last, err := pc.ReadOffsets()
		_ = pc.Close()
		if err != nil {
			return nil, err
		}
		if last > first {
			s.ends[p.ID] = last
		}
	}
	return s, nil
}

// Next implements Source.
func (s *KafkaSource) Next(ctx context.Context) (kafka.Message, error) {
	for {
		if s.reader == nil {
			for s.cur < len(s.parts) && s.ends[s.parts[s.cur].ID] == 0 {
				s.cur++
			}
			if s.cur >= len(s.parts) {
				return kafka.Message{}, io.EOF
			}
			r := kafka.NewReader(kafka.ReaderConfig{
				Brokers:   s.brokers,
				Topic:     s.topic,
				Partition: s.parts[s.cur].ID,
				MinBytes:  1,
				MaxBytes:  10e6,
				MaxWait:   250 * time.Millisecond,
				Dialer:    kafkaauth.Dialer(),
			})
			if err := r.SetOffset(kafka.FirstOffset); err != nil {
				_ = r.Close()
				return kafka.Message{}, err
			}
			s.reader = r
		}
		m, err := s.reader.ReadMessage(ctx)
		if err != nil {
			return kafka.Message{}, err
		}
		if m.Offset+1 >= s.ends[s.parts[s.cur].ID] {
			_ = s.reader.Close()
			s.reader = nil
			s.cur++
		}
		return m, nil
	}
}

// Close releases the open partition reader, if any.
func (s *KafkaSource) Close() error {
	if s.reader != nil {
		return s.reader.Close()
	}
	return nil
}
