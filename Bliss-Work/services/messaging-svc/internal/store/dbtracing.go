package store

import (
	"context"
	"strings"

	"github.com/jackc/pgx/v5"
	"go.opentelemetry.io/otel"
	"go.opentelemetry.io/otel/attribute"
	"go.opentelemetry.io/otel/codes"
	semconv "go.opentelemetry.io/otel/semconv/v1.26.0"
	"go.opentelemetry.io/otel/trace"
)

// otelQueryTracer implements pgx.QueryTracer, giving every pool-level
// Query/QueryRow/Exec call a span. It is always installed (not gated on
// OTEL_EXPORTER_OTLP_ENDPOINT itself): otel.Tracer returns a no-op tracer
// until internal/tracing.Init installs a real provider, so this costs
// nothing extra when tracing is disabled — the same "safe by construction"
// shape as internal/tracing.Init and the Kafka producer/consumer spans in
// internal/kafka.
//
// Deliberately records only the SQL's leading keyword (SELECT/INSERT/
// UPDATE/DELETE/...), never the full statement or its arguments — several
// of this package's queries carry encrypted-column ciphertext and,
// upstream of that, plaintext message bodies as bind parameters, and
// pgx.TraceQueryStartData.Args is exactly where those would appear.
type otelQueryTracer struct{}

func (otelQueryTracer) TraceQueryStart(ctx context.Context, _ *pgx.Conn, data pgx.TraceQueryStartData) context.Context {
	ctx, span := otel.Tracer("messaging-svc/store").Start(ctx, "db.query."+sqlVerb(data.SQL),
		trace.WithSpanKind(trace.SpanKindClient),
		trace.WithAttributes(semconv.DBSystemPostgreSQL),
	)
	return context.WithValue(ctx, queryTracerSpanKey{}, span)
}

func (otelQueryTracer) TraceQueryEnd(ctx context.Context, _ *pgx.Conn, data pgx.TraceQueryEndData) {
	span, ok := ctx.Value(queryTracerSpanKey{}).(trace.Span)
	if !ok {
		return
	}
	defer span.End()
	if data.Err != nil {
		span.RecordError(data.Err)
		span.SetStatus(codes.Error, "")
		return
	}
	span.SetAttributes(attribute.Int64("db.rows_affected", data.CommandTag.RowsAffected()))
}

type queryTracerSpanKey struct{}

// sqlVerb extracts the leading SQL keyword for the span name — enough to
// distinguish SELECT/INSERT/UPDATE/DELETE operations in a trace view without
// exposing the statement body (table/column names can still be sensitive in
// aggregate, and are not needed here).
func sqlVerb(sql string) string {
	sql = strings.TrimSpace(sql)
	if i := strings.IndexAny(sql, " \n\t("); i > 0 {
		sql = sql[:i]
	}
	if sql == "" {
		return "query"
	}
	return strings.ToUpper(sql)
}
