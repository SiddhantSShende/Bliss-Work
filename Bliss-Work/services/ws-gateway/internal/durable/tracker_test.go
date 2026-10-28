package durable

import (
	"context"
	"testing"
	"time"

	"github.com/segmentio/kafka-go"
)

func TestCommitTracker_Watermark(t *testing.T) {
	tr := NewTracker()
	var es []*Entry
	for i := int64(1); i <= 4; i++ {
		es = append(es, tr.Begin(kafka.Message{Topic: "t", Partition: 0, Offset: i}))
	}
	other := tr.Begin(kafka.Message{Topic: "t", Partition: 7, Offset: 100})

	if _, ok := tr.Finish(es[2]); ok {
		t.Fatal("finishing 3 first must not commit")
	}
	if _, ok := tr.Finish(es[1]); ok {
		t.Fatal("finishing 2 with 1 outstanding must not commit")
	}
	m, ok := tr.Finish(es[0])
	if !ok || m.Offset != 3 {
		t.Fatalf("finishing 1 should release 1..3 and commit 3, got %v %v", m.Offset, ok)
	}
	if m, ok := tr.Finish(other); !ok || m.Partition != 7 || m.Offset != 100 {
		t.Fatalf("other partition: %+v %v", m, ok)
	}
	if m, ok := tr.Finish(es[3]); !ok || m.Offset != 4 {
		t.Fatalf("last: %+v %v", m, ok)
	}
	if tr.outstanding != 0 || len(tr.parts) != 0 {
		t.Fatalf("tracker leaked state: outstanding=%d parts=%d", tr.outstanding, len(tr.parts))
	}
}

func TestCommitTracker_WaitBelowBlocksAndReleases(t *testing.T) {
	tr := NewTracker()
	a := tr.Begin(kafka.Message{Topic: "t", Offset: 1})
	tr.Begin(kafka.Message{Topic: "t", Offset: 2})

	got := make(chan bool, 1)
	go func() { got <- tr.WaitBelow(context.Background(), 2) }()
	select {
	case <-got:
		t.Fatal("waitBelow returned while the limit was reached")
	case <-time.After(30 * time.Millisecond):
	}
	tr.Finish(a)
	select {
	case ok := <-got:
		if !ok {
			t.Fatal("waitBelow reported cancellation")
		}
	case <-time.After(time.Second):
		t.Fatal("waitBelow was not released")
	}

	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	if tr.WaitBelow(ctx, 1) {
		t.Fatal("waitBelow must report false when ctx is done")
	}
}
