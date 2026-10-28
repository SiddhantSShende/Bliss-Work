import { createServer } from "node:http";
import { Counter } from "@prometheus-io/client";
import { describe, expect, it } from "vitest";
import { Metrics, writeMetricsResponse } from "./metrics.js";

function histogramBuckets(rendered: string, name: string): string[] {
  return rendered
    .split("\n")
    .filter((line) => line.startsWith(`${name}_bucket{`))
    .map((line) => line.match(/le="([^"]+)"/)?.[1])
    .filter((value): value is string => value !== undefined);
}

describe("Metrics", () => {
  it("preserves gateway metric names, labels, and histogram buckets", async () => {
    const metrics = new Metrics();
    metrics.httpRequests.inc({ method: "GET", path: "/tasks", status: "200" });
    metrics.httpDuration.observe({ method: "GET", path: "/tasks" }, 0.042);
    metrics.operations.inc({ operation: "TaskList", outcome: "ok" });
    metrics.upstreamCalls.inc({ service: "auth", outcome: "ok" });
    metrics.upstreamDuration.observe({ service: "auth" }, 0.125);
    metrics.breakerOpen.set({ service: "auth" }, 0);
    metrics.loaderBatch.observe({ loader: "users" }, 10);

    const rendered = await metrics.render();

    expect(rendered).toContain('http_requests_total{method="GET",path="/tasks",status="200"} 1');
    expect(rendered).toContain('graphql_operations_total{operation="TaskList",outcome="ok"} 1');
    expect(rendered).toContain('graphql_upstream_calls_total{service="auth",outcome="ok"} 1');
    expect(rendered).toContain('graphql_upstream_breaker_open{service="auth"} 0');
    expect(histogramBuckets(rendered, "http_request_duration_seconds")).toEqual([
      "0.005",
      "0.01",
      "0.025",
      "0.05",
      "0.1",
      "0.25",
      "0.5",
      "1",
      "2.5",
      "5",
      "10",
      "+Inf",
    ]);
    expect(rendered).toContain(
      'http_request_duration_seconds_sum{method="GET",path="/tasks"} 0.042',
    );
    expect(rendered).toMatch(
      /graphql_upstream_duration_seconds_bucket\{[^}]*service="auth"[^}]*le="0\.25"[^}]*\} 1|graphql_upstream_duration_seconds_bucket\{[^}]*le="0\.25"[^}]*service="auth"[^}]*\} 1/,
    );
    expect(histogramBuckets(rendered, "graphql_loader_batch_size")).toEqual([
      "1",
      "2",
      "5",
      "10",
      "25",
      "50",
      "100",
      "200",
      "+Inf",
    ]);
    expect(rendered).toContain('http_request_duration_seconds_count{method="GET",path="/tasks"} 1');
    expect(rendered).toContain('graphql_loader_batch_size_sum{loader="users"} 10');
  });

  it("uses the graph-gateway prefix for default metric families", async () => {
    const rendered = await new Metrics().render();

    expect(rendered).toContain("# TYPE graph_gw_process_start_time_seconds gauge");
    expect(rendered).toContain("# TYPE graph_gw_nodejs_eventloop_lag_seconds gauge");
    expect(rendered).toContain("# TYPE graph_gw_nodejs_gc_duration_seconds histogram");
    expect(rendered).toContain("# TYPE graph_gw_nodejs_eventloop_utilization_summary summary");
    expect(rendered).toContain("# TYPE graph_gw_nodejs_eventloop_utilization_histogram histogram");
    expect(rendered).not.toContain("# TYPE process_start_time_seconds");
  });

  it("isolates registries per instance and rejects duplicate metric names", async () => {
    const first = new Metrics();
    const second = new Metrics();

    first.operations.inc({ operation: "TaskList", outcome: "ok" });
    second.httpRequests.inc({ method: "GET", path: "/healthz", status: "200" });

    expect(first.registry).not.toBe(second.registry);
    expect(await second.render()).not.toContain('graphql_operations_total{operation="TaskList",outcome="ok"}');
    expect(await second.render()).toContain('http_requests_total{method="GET",path="/healthz",status="200"} 1');
    expect(await first.render()).not.toContain('http_requests_total{method="GET",path="/healthz",status="200"}');
    expect(
      () =>
        new Counter({
          name: "http_requests_total",
          help: "duplicate",
          labelNames: ["method", "path", "status"],
          registers: [first.registry],
        }),
    ).toThrow();
  });

  it("serves /metrics in the registry exposition format", async () => {
    const metrics = new Metrics();
    const server = createServer((req, res) => {
      if (req.url === "/metrics") {
        writeMetricsResponse(res, metrics);
        return;
      }
      res.writeHead(404).end();
    });
    await new Promise<void>((resolve, reject) => {
      server.once("error", reject);
      server.listen(0, "127.0.0.1", resolve);
    });

    try {
      const address = server.address();
      if (!address || typeof address === "string") throw new Error("metrics test server has no TCP address");
      const response = await fetch(`http://127.0.0.1:${address.port}/metrics`);
      expect(response.status).toBe(200);
      expect(response.headers.get("content-type")).toBe(metrics.contentType);
      expect(await response.text()).toContain("# TYPE graph_gw_process_start_time_seconds gauge");
    } finally {
      await new Promise<void>((resolve, reject) => {
        server.close((error) => (error ? reject(error) : resolve()));
      });
    }
  });
});
