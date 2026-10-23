package durable

import (
	"context"
	"errors"
	"fmt"
	"io"
	"strings"
	"testing"
	"time"

	"github.com/segmentio/kafka-go"
)

// srvErr is a Redis server reply, as go-redis returns them.
type srvErr string

func (e srvErr) Error() string { return string(e) }
func (srvErr) RedisError()     {}

func TestRejected(t *testing.T) {
	for _, tc := range []struct {
		err  error
		want bool
	}{
		{srvErr("WRONGTYPE Operation against a key holding the wrong kind of value"), true},
		{srvErr("ERR value is out of range"), true},
		// availability and capacity: never grounds to park
		{srvErr("LOADING Redis is loading the dataset in memory"), false},
		{srvErr("READONLY You can't write against a read only replica."), false},
		{srvErr("CLUSTERDOWN The cluster is down"), false},
		{srvErr("TRYAGAIN Multiple keys request during rehashing of slot"), false},
		{srvErr("MOVED 3999 127.0.0.1:6381"), false},
		{srvErr("OOM command not allowed when used memory > 'maxmemory'."), false},
		{srvErr("ERR max number of clients reached"), false},
		{srvErr("NOAUTH Authentication required."), false},
		{srvErr("BUSY Redis is busy running a script"), false},
		// transport errors are not server replies at all
		{errors.New("dial tcp: connection refused"), false},
		{context.DeadlineExceeded, false},
		{io.EOF, false},
		{nil, false},
	} {
		if got := Rejected(tc.err); got != tc.want {
			t.Errorf("Rejected(%v) = %v, want %v", tc.err, got, tc.want)
		}
	}
}

type fakePartial struct{ failed, rejected []string }

func (f fakePartial) Error() string           { return "partial" }
func (f fakePartial) FailedUsers() []string   { return f.failed }
func (f fakePartial) RejectedUsers() []string { return f.rejected }

func TestSplit(t *testing.T) {
	users := []string{"a", "b", "c"}
	f, r := Split(fmt.Errorf("wrapped: %w", fakePartial{failed: []string{"b"}, rejected: []string{"b"}}), users)
	if len(f) != 1 || f[0] != "b" || len(r) != 1 {
		t.Fatalf("partial: failed=%v rejected=%v", f, r)
	}
	f, r = Split(errors.New("boom"), users)
	if len(f) != 3 || r != nil {
		t.Fatalf("opaque error must owe everyone and reject no one: failed=%v rejected=%v", f, r)
	}
}

func TestParkPolicy_Select(t *testing.T) {
	p := ParkPolicy{RejectedAttempts: 3, After: time.Minute}
	owed := []string{"a", "b", "c"}
	for _, tc := range []struct {
		name     string
		age      time.Duration
		healthy  bool
		refusals map[string]int
		want     string
	}{
		{"fresh failure", time.Second, true, nil, "[]"},
		{"refused, too few times", time.Second, true, map[string]int{"b": 2}, "[]"},
		{"refused enough, store state irrelevant", time.Second, false, map[string]int{"b": 3}, "[b]"},
		// A refusal is counted per recipient: another recipient's refusals do not count for b.
		{"only the recipient refused enough is parked", time.Second, true, map[string]int{"b": 3, "c": 1}, "[b]"},
		// During a general outage nothing unexplained is parked, however old.
		{"old but store not healthy", time.Hour, false, nil, "[]"},
		{"old, not healthy, but one refused enough", time.Hour, false, map[string]int{"c": 4}, "[c]"},
		{"old and store healthy", time.Hour, true, nil, "[a b c]"},
		{"healthy but not old enough", 30 * time.Second, true, nil, "[]"},
	} {
		got := p.Select(tc.age, tc.healthy, owed, tc.refusals)
		if fmt.Sprint(got) != tc.want && !(tc.want == "[]" && len(got) == 0) {
			t.Errorf("%s: parked %v, want %s", tc.name, got, tc.want)
		}
	}
	if p.Reason(time.Hour, true) != ReasonTimeout || p.Reason(time.Second, true) != ReasonRejected || p.Reason(time.Hour, false) != ReasonRejected {
		t.Error("reason labels are wrong")
	}
	if got := (ParkPolicy{}).Select(time.Hour, true, owed, map[string]int{"a": 99}); len(got) != 0 {
		t.Fatalf("a zero policy must never park: %v", got)
	}
	// The result must not alias the caller's slice (a Parker may retain the record).
	all := p.Select(time.Hour, true, owed, nil)
	all[0] = "mutated"
	if owed[0] != "a" {
		t.Fatal("Select returned the caller's backing array")
	}
}

func TestNextRefusals(t *testing.T) {
	r := NextRefusals(nil, []string{"a", "b"})
	r = NextRefusals(r, []string{"b", "c"})
	if r["a"] != 0 || r["b"] != 2 || r["c"] != 1 {
		t.Fatalf("refusal runs = %v: a recipient not refused this time starts over", r)
	}
	if NextRefusals(r, nil) != nil {
		t.Fatal("no refusals must clear the runs")
	}
}

func rec(id string, users ...string) Record {
	return Record{Reason: ReasonRejected, Attempts: 3, Topic: "t", Partition: 2, Offset: 41, EventID: id,
		Type: "channel.message.created", ScoreMs: time.Now().UnixMilli(), Outbox: []byte(`{"eventId":"` + id + `"}`), Recipients: users}
}

func TestEncodeDecode_RoundTripAndSplitting(t *testing.T) {
	msgs, err := Encode(rec("e1", "u1", "u2"))
	if err != nil || len(msgs) != 1 || string(msgs[0].Key) != "e1" {
		t.Fatalf("encode: %v %v", msgs, err)
	}
	got, err := Decode(msgs[0].Value)
	if err != nil || got.EventID != "e1" || len(got.Recipients) != 2 || string(got.Outbox) != `{"eventId":"e1"}` || got.Offset != 41 {
		t.Fatalf("decode: %+v %v", got, err)
	}

	many := make([]string, 4500)
	for i := range many {
		many[i] = fmt.Sprintf("user-%d", i)
	}
	msgs, err = Encode(rec("big", many...))
	if err != nil || len(msgs) != 3 {
		t.Fatalf("4500 recipients should split into 3 records, got %d (%v)", len(msgs), err)
	}
	total := 0
	for _, m := range msgs {
		r, err := Decode(m.Value)
		if err != nil {
			t.Fatal(err)
		}
		total += len(r.Recipients)
	}
	if total != 4500 {
		t.Fatalf("recipients across records = %d, want 4500", total)
	}

	huge := rec("huge", "u")
	huge.Outbox = []byte(strings.Repeat("x", 1<<20))
	if _, err := Encode(huge); !errors.Is(err, ErrTooLarge) {
		t.Fatalf("an oversize payload must fail loudly, got %v", err)
	}
	if k, _ := Encode(rec("", "u")); string(k[0].Key) != "t/2/41" {
		t.Fatalf("fallback key = %q", k[0].Key)
	}
}

func TestDecode_RefusesWhatItCannotRead(t *testing.T) {
	for name, v := range map[string]string{
		"garbage":    `nope`,
		"future":     `{"v":99,"recipients":["u"],"outbox":"eA=="}`,
		"empty":      `{"v":1,"recipients":[],"outbox":"eA=="}`,
		"no payload": `{"v":1,"recipients":["u"]}`,
	} {
		if _, err := Decode([]byte(v)); err == nil {
			t.Errorf("%s: decoded without error", name)
		}
	}
}

// ── redrive ──────────────────────────────────────────────────────────────────

type sliceSource struct {
	msgs []kafka.Message
	err  error
}

func (s *sliceSource) Next(context.Context) (kafka.Message, error) {
	if len(s.msgs) == 0 {
		if s.err != nil {
			return kafka.Message{}, s.err
		}
		return kafka.Message{}, io.EOF
	}
	m := s.msgs[0]
	s.msgs = s.msgs[1:]
	return m, nil
}

// setStore is an outbox with ZADD semantics: per user, a set of members.
type setStore struct {
	members map[string]map[string]int64
	calls   int
	failFor map[string]bool
}

func newSetStore() *setStore {
	return &setStore{members: map[string]map[string]int64{}, failFor: map[string]bool{}}
}

func (s *setStore) AppendOutboxMulti(_ context.Context, users []string, score int64, raw []byte) error {
	s.calls++
	var failed []string
	for _, u := range users {
		if s.failFor[u] {
			failed = append(failed, u)
			continue
		}
		if s.members[u] == nil {
			s.members[u] = map[string]int64{}
		}
		s.members[u][string(raw)] = score
	}
	if len(failed) > 0 {
		return fakePartial{failed: failed}
	}
	return nil
}

func parkedMsgs(t *testing.T, recs ...Record) *sliceSource {
	t.Helper()
	var out []kafka.Message
	for _, r := range recs {
		m, err := Encode(r)
		if err != nil {
			t.Fatal(err)
		}
		out = append(out, m...)
	}
	return &sliceSource{msgs: out}
}

func TestRedrive_WritesParkedRecipientsAndIsIdempotent(t *testing.T) {
	st := newSetStore()
	r1, r2 := rec("e1", "u1", "u2"), rec("e2", "u1")
	stats, err := Redrive(context.Background(), parkedMsgs(t, r1, r2), st, RedriveOptions{Apply: true})
	if err != nil || stats.Records != 2 || stats.Written != 3 || stats.Failed != 0 {
		t.Fatalf("first run: %+v %v", stats, err)
	}
	if len(st.members["u1"]) != 2 || len(st.members["u2"]) != 1 {
		t.Fatalf("outbox contents: %v", st.members)
	}
	snapshot := fmt.Sprint(st.members)

	// Running it again — or over a topic that holds the same event twice — changes nothing.
	stats, err = Redrive(context.Background(), parkedMsgs(t, r1, r2, r1), st, RedriveOptions{Apply: true})
	if err != nil || stats.Records != 3 {
		t.Fatalf("second run: %+v %v", stats, err)
	}
	if fmt.Sprint(st.members) != snapshot {
		t.Fatal("redrive is not idempotent")
	}
}

func TestRedrive_DryRunWritesNothing(t *testing.T) {
	st := newSetStore()
	stats, err := Redrive(context.Background(), parkedMsgs(t, rec("e1", "u1", "u2")), st, RedriveOptions{})
	if err != nil || stats.Written != 2 || st.calls != 0 {
		t.Fatalf("dry run: %+v calls=%d %v", stats, st.calls, err)
	}
}

func TestRedrive_SkipsExpiredAndUndecodable_AndKeepsGoing(t *testing.T) {
	old := rec("old", "u1")
	old.ScoreMs = time.Now().Add(-48 * time.Hour).UnixMilli()
	src := parkedMsgs(t, old, rec("fresh", "u2"))
	src.msgs = append([]kafka.Message{{Value: []byte("garbage")}}, src.msgs...)
	st := newSetStore()
	stats, err := Redrive(context.Background(), src, st, RedriveOptions{Apply: true})
	if err != nil {
		t.Fatal(err)
	}
	if stats.Undecodable != 1 || stats.Expired != 1 || stats.Written != 1 || len(st.members["u1"]) != 0 || len(st.members["u2"]) != 1 {
		t.Fatalf("stats %+v members %v", stats, st.members)
	}
}

func TestRedrive_ReportsFailuresAndASecondRunFinishesTheJob(t *testing.T) {
	st := newSetStore()
	st.failFor["u2"] = true
	recs := []Record{rec("e1", "u1", "u2"), rec("e2", "u3")}
	stats, err := Redrive(context.Background(), parkedMsgs(t, recs...), st, RedriveOptions{Apply: true})
	if err == nil || stats.Failed != 1 || stats.Written != 2 {
		t.Fatalf("a failed write must be reported and must not stop the run: %+v %v", stats, err)
	}
	if len(st.members["u3"]) != 1 {
		t.Fatal("records after the failure were not processed")
	}
	st.failFor["u2"] = false
	if _, err := Redrive(context.Background(), parkedMsgs(t, recs...), st, RedriveOptions{Apply: true}); err != nil {
		t.Fatal(err)
	}
	if len(st.members["u2"]) != 1 {
		t.Fatal("re-run did not recover the failed recipient")
	}
}

func TestRedrive_MaxAndSourceErrors(t *testing.T) {
	st := newSetStore()
	stats, _ := Redrive(context.Background(), parkedMsgs(t, rec("a", "u1"), rec("b", "u2"), rec("c", "u3")), st, RedriveOptions{Apply: true, Max: 2})
	if stats.Records != 2 || len(st.members) != 2 {
		t.Fatalf("Max not honoured: %+v", stats)
	}
	src := &sliceSource{err: errors.New("broker unreachable")}
	if _, err := Redrive(context.Background(), src, st, RedriveOptions{Apply: true}); err == nil {
		t.Fatal("a source failure must be an error, not a clean finish")
	}
}
