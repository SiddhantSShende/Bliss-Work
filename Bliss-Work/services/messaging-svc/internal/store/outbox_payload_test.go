package store

import (
	"encoding/json"
	"strings"
	"testing"

	"github.com/task-board/messaging-svc/internal/events"
)

func TestMarshalOutboxPayloadEnforcesKafkaBudget(t *testing.T) {
	atLimit := json.RawMessage([]byte(`"` + strings.Repeat("x", events.MaxPayloadBytes-2) + `"`))
	raw, err := marshalOutboxPayload(atLimit)
	if err != nil {
		t.Fatalf("payload exactly at the Kafka budget was rejected: %v", err)
	}
	if len(raw) != events.MaxPayloadBytes {
		t.Fatalf("serialized size = %d, want %d", len(raw), events.MaxPayloadBytes)
	}

	overLimit := json.RawMessage([]byte(`"` + strings.Repeat("x", events.MaxPayloadBytes-1) + `"`))
	if _, err := marshalOutboxPayload(overLimit); err == nil {
		t.Fatal("payload over the Kafka budget was accepted into the outbox")
	}
}
