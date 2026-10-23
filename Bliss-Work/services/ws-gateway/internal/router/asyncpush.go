package router

import (
	"context"
	"sync"
	"time"

	"github.com/task-board/shared-backoff"
	"github.com/task-board/ws-gateway/internal/metrics"
	"github.com/task-board/ws-gateway/internal/push"
	"github.com/task-board/ws-gateway/internal/safego"
)

// Limits on the asynchronous push stage. Everything is bounded: a queue per node,
// a ceiling on how many nodes get a worker, and workers that retire when idle.
const (
	// nodeQueueDepth is how many batches may wait for one node. A batch is one
	// event's deliveries for that node; a pod this far behind is not coming back
	// in time to make live delivery worthwhile, and replay has the events.
	nodeQueueDepth = 128
	// maxNodeWorkers bounds the workers (one goroutine per node with traffic). The
	// fleet is a handful of pods; this only matters if the registry is polluted.
	maxNodeWorkers = 256
)

// nodeWorkerIdle is how long a worker waits for work before retiring. A variable
// only so tests need not wait it out.
var nodeWorkerIdle = 30 * time.Second

type pushJob struct {
	nodeID, addr string
	ds           []push.Delivery
}

// asyncPush runs one worker per gateway node, each draining its own bounded queue
// in order. Nodes do not share a failure domain: a worker blocked on a dead pod's
// socket affects nobody else's pushes.
type asyncPush struct {
	ctx context.Context
	r   *Router

	mu    sync.Mutex
	nodes map[string]chan pushJob
}

func newAsyncPush(ctx context.Context, r *Router) *asyncPush {
	return &asyncPush{ctx: ctx, r: r, nodes: make(map[string]chan pushJob)}
}

// dispatch enqueues each node's batch without blocking. A full queue, or no room
// for another worker, sheds the batch (counted) rather than waiting.
func (a *asyncPush) dispatch(byNode map[string][]push.Delivery, addrs map[string]string) {
	for nodeID, ds := range byNode {
		addr, ok := addrs[nodeID]
		if !ok {
			// Registration expired between the presence read and here: the same
			// ordinary case pushAll counts separately.
			metrics.PushNodeExpiredTotal.Add(float64(len(ds)))
			continue
		}
		if !a.enqueue(pushJob{nodeID: nodeID, addr: addr, ds: ds}) {
			metrics.PushShedTotal.Add(float64(len(ds)))
			metrics.PushRequestsTotal.WithLabelValues("error").Inc()
		}
	}
}

func (a *asyncPush) enqueue(j pushJob) bool {
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.ctx.Err() != nil {
		return false
	}
	q := a.nodes[j.nodeID]
	if q == nil {
		if len(a.nodes) >= maxNodeWorkers {
			return false
		}
		q = make(chan pushJob, nodeQueueDepth)
		a.nodes[j.nodeID] = q
		idleFor := nodeWorkerIdle // read here, once, so a running worker never touches the variable
		safego.Go(a.r.log, "router.pushWorker", func() { a.work(j.nodeID, q, idleFor) })
	}
	select {
	case q <- j:
		return true
	default:
		return false
	}
}

func (a *asyncPush) work(nodeID string, q chan pushJob, idleFor time.Duration) {
	idle := time.NewTimer(idleFor)
	defer idle.Stop()
	for {
		select {
		case <-a.ctx.Done():
			return
		case j := <-q:
			a.send(j)
			if !idle.Stop() {
				select {
				case <-idle.C:
				default:
				}
			}
			idle.Reset(idleFor)
		case <-idle.C:
			// Retire only if nothing slipped in: enqueue holds the same lock, so a
			// batch is either already in the queue (we keep running) or will
			// create a fresh worker.
			a.mu.Lock()
			if len(q) == 0 {
				delete(a.nodes, nodeID)
				a.mu.Unlock()
				return
			}
			a.mu.Unlock()
			idle.Reset(idleFor)
		}
	}
}

// pushAttempts is how many times one batch is sent to a node before it is given
// up on, and pushRetryPolicy paces them. A push that fails for a reason a repeat
// can cure (a timeout, a pod mid-restart answering 503) is the case where the
// recipients are still connected to that node and would otherwise not see the
// event until they next reconnect: the outbox has the copy, but nothing tells a
// connected client to look. Bounded, because the worker serves one node in order
// and a pod that stays down must cost its queue, not stall it for long; the queue
// sheds beyond that and ws_push_shed_total says so.
const pushAttempts = 3

var pushRetryPolicy = backoff.Policy{Base: 100 * time.Millisecond, Max: time.Second}

func (a *asyncPush) send(j pushJob) {
	safego.Guard(a.r.log, "router.pushWorker.send", func() {
		var err error
		for attempt := 1; attempt <= pushAttempts; attempt++ {
			_, err = a.r.push.Push(a.ctx, j.addr, j.ds)
			res := metrics.Result(err)
			metrics.PushRequestsTotal.WithLabelValues(res).Inc()
			if err == nil {
				metrics.PushSentTotal.WithLabelValues(res).Add(float64(len(j.ds)))
				return
			}
			metrics.StageError(metrics.StagePush, err)
			// The address is cached; a failure says it may be stale.
			a.r.store.ForgetNodeAddr(j.nodeID)
			if attempt == pushAttempts || !push.Retryable(err) || a.ctx.Err() != nil {
				break
			}
			metrics.PushRetriesTotal.Inc()
			if !pushRetryPolicy.Sleep(a.ctx.Done(), attempt) {
				break
			}
		}
		metrics.PushSentTotal.WithLabelValues("error").Add(float64(len(j.ds)))
		a.r.log.Warn("push failed; recipients on that node get this event from their replay outbox when they reconnect",
			"addr", j.addr, "deliveries", len(j.ds), "err", err)
	})
}
