// Runs the REAL legacy sticky-relay packages over a corpus and prints what they did. It is built
// INSIDE a copy of the legacy module (as cmd/oracle) so it can import internal/{sweep,emit,pins}
// and the real segmentio/kafka-go Hash balancer. Nothing in services/ is modified.
package main

import (
	"context"
	"encoding/json"
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"
	"regexp"
	"strings"
	"time"

	"github.com/segmentio/kafka-go"
	"github.com/task-board/sticky-relay/internal/emit"
	"github.com/task-board/sticky-relay/internal/pins"
	"github.com/task-board/sticky-relay/internal/sweep"
)

type in struct {
	Plan []struct {
		Name string `json:"name"`
		Pins []struct {
			TaskID     string `json:"taskId"`
			OrgID      string `json:"orgId"`
			AssigneeID string `json:"assigneeId"`
			Attempts   int    `json:"attempts"`
		} `json:"pins"`
	} `json:"plan"`
	Emit []struct {
		Name       string `json:"name"`
		Now        string `json:"now"`
		Refreshes  []struct {
			OrgID      string `json:"orgId"`
			AssigneeID string `json:"assigneeId"`
			PinCount   int    `json:"pinCount"`
		} `json:"refreshes"`
	} `json:"emit"`
	PartitionCounts []int    `json:"partition_counts"`
	Keys            []string `json:"keys"`
	RFC3339         []string `json:"rfc3339"`
	HTTP            []struct {
		Name       string `json:"name"`
		Status     int    `json:"status"`
		Body       string `json:"body"`
		OlderThanS *int64 `json:"older_than_s"`
		OlderThanN *int64 `json:"older_than_ns"`
		Limit      *int   `json:"limit"`
	} `json:"http"`
}

var uuidRe = regexp.MustCompile(`^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$`)

func main() {
	var c in
	if err := json.NewDecoder(os.Stdin).Decode(&c); err != nil {
		panic(err)
	}
	out := map[string]any{}

	// sweep.Plan
	plans := []map[string]any{}
	for _, p := range c.Plan {
		var ps []sweep.Pin
		for _, w := range p.Pins {
			ps = append(ps, sweep.Pin{TaskID: w.TaskID, OrgID: w.OrgID, AssigneeID: w.AssigneeID, DeliveryAttempts: w.Attempts})
		}
		rs := []map[string]any{}
		for _, r := range sweep.Plan(ps) {
			rs = append(rs, map[string]any{"orgId": r.OrgID, "assigneeId": r.AssigneeID, "pinCount": r.PinCount})
		}
		plans = append(plans, map[string]any{"name": p.Name, "refreshes": rs})
	}
	out["plan"] = plans
	out["max_nudges"] = sweep.MaxNudges

	// emit.Messages
	emits := []map[string]any{}
	for _, e := range c.Emit {
		now, err := time.Parse(time.RFC3339Nano, e.Now)
		if err != nil {
			panic(err)
		}
		var rs []sweep.Refresh
		for _, r := range e.Refreshes {
			rs = append(rs, sweep.Refresh{OrgID: r.OrgID, AssigneeID: r.AssigneeID, PinCount: r.PinCount})
		}
		msgs, err := emit.Messages(rs, now)
		if err != nil {
			panic(err)
		}
		ms := []map[string]any{}
		for _, m := range msgs {
			var ev map[string]json.RawMessage
			if err := json.Unmarshal(m.Value, &ev); err != nil {
				panic(err)
			}
			var id string
			_ = json.Unmarshal(ev["eventId"], &id)
			value := strings.Replace(string(m.Value), id, "<EVENT_ID>", 1)
			ms = append(ms, map[string]any{"topic": m.Topic, "key": string(m.Key), "value": value, "event_id_is_uuid4": uuidRe.MatchString(id)})
		}
		emits = append(emits, map[string]any{"name": e.Name, "messages": ms})
	}
	out["emit"] = emits
	out["topic"] = emit.Topic
	out["event_type"] = emit.EventType

	// kafka.Hash balancer
	parts := map[string][]int{}
	for _, k := range c.Keys {
		row := make([]int, 0, len(c.PartitionCounts))
		for _, n := range c.PartitionCounts {
			ids := make([]int, n)
			for i := range ids {
				ids[i] = i
			}
			row = append(row, (&kafka.Hash{}).Balance(kafka.Message{Key: []byte(k)}, ids...))
		}
		parts[k] = row
	}
	out["partitions"] = parts

	// time.Parse(time.RFC3339)
	rf := make([]bool, len(c.RFC3339))
	for i, s := range c.RFC3339 {
		_, err := time.Parse(time.RFC3339, s)
		rf[i] = err == nil
	}
	out["rfc3339"] = rf

	// pins.Client against a scripted server
	https := []map[string]any{}
	for _, h := range c.HTTP {
		h := h
		var seen map[string]any
		srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			seen = map[string]any{"method": r.Method, "path": r.URL.Path, "rawQuery": r.URL.RawQuery, "token": r.Header.Get("X-Internal-Token")}
			w.Header().Set("Content-Type", "application/json")
			w.WriteHeader(h.Status)
			_, _ = w.Write([]byte(h.Body))
		}))
		client := pins.New(srv.URL, "tok-123")
		older := 300 * time.Second
		if h.OlderThanS != nil {
			older = time.Duration(*h.OlderThanS) * time.Second
		}
		if h.OlderThanN != nil {
			older = time.Duration(*h.OlderThanN)
		}
		limit := 100
		if h.Limit != nil {
			limit = *h.Limit
		}
		res, err := client.Undelivered(context.Background(), older, limit)
		rec := map[string]any{"name": h.Name, "request": seen}
		if err != nil {
			rec["error"] = strings.ReplaceAll(err.Error(), srv.URL, "<URL>")
		} else {
			ps := []map[string]any{}
			for _, p := range res {
				ps = append(ps, map[string]any{"taskId": p.TaskID, "orgId": p.OrgID, "assigneeId": p.AssigneeID, "deliveryAttempts": p.DeliveryAttempts})
			}
			rec["pins"] = ps
		}
		srv.Close()
		https = append(https, rec)
	}
	out["http"] = https

	enc := json.NewEncoder(os.Stdout)
	enc.SetEscapeHTML(false)
	if err := enc.Encode(out); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
