// Renders each case with the REAL log/slog JSONHandler (the handler the legacy Go services
// construct: slog.NewJSONHandler(os.Stdout, &slog.HandlerOptions{Level: level})).
// stdin: the case list from gen_cases.py. stdout: [{name, line}, ...].
package main

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"log/slog"
	"math"
	"os"
	"strings"
	"time"
)

type kase struct {
	Name   string          `json:"name"`
	Secs   int64           `json:"secs"`
	Nanos  int64           `json:"nanos"`
	Level  string          `json:"level"`
	Msg    string          `json:"msg"`
	Fields [][]json.RawMessage `json:"fields"`
}

func level(s string) slog.Level {
	switch s {
	case "debug":
		return slog.LevelDebug
	case "warn":
		return slog.LevelWarn
	case "error":
		return slog.LevelError
	case "critical":
		return slog.LevelError + 4
	}
	return slog.LevelInfo
}

func attr(k string, raw json.RawMessage) slog.Attr {
	dec := json.NewDecoder(bytes.NewReader(raw))
	dec.UseNumber()
	var v any
	if err := dec.Decode(&v); err != nil {
		panic(err)
	}
	switch x := v.(type) {
	case string:
		return slog.String(k, x)
	case bool:
		return slog.Bool(k, x)
	case nil:
		return slog.Any(k, nil)
	case json.Number:
		s := x.String()
		if strings.ContainsAny(s, ".eE") {
			f, _ := x.Float64()
			if math.IsInf(f, 0) {
				panic("inf")
			}
			return slog.Float64(k, f)
		}
		if i, err := x.Int64(); err == nil {
			return slog.Int64(k, i)
		}
		var u uint64
		if _, err := fmt.Sscan(s, &u); err != nil {
			panic(err)
		}
		return slog.Uint64(k, u)
	}
	return slog.Any(k, plain(v))
}

// plain turns a UseNumber-decoded value into ordinary Go values (float64 for anything written with
// . or an exponent, int64 / uint64 otherwise) so json.Marshal formats numbers the way the services'
// own values would be formatted.
func plain(v any) any {
	switch x := v.(type) {
	case []any:
		out := make([]any, len(x))
		for i := range x {
			out[i] = plain(x[i])
		}
		return out
	case map[string]any:
		out := make(map[string]any, len(x))
		for k, e := range x {
			out[k] = plain(e)
		}
		return out
	case json.Number:
		s := x.String()
		if strings.ContainsAny(s, ".eE") {
			f, _ := x.Float64()
			return f
		}
		if i, err := x.Int64(); err == nil {
			return i
		}
		var u uint64
		_, _ = fmt.Sscan(s, &u)
		return u
	}
	return v
}

func main() {
	var cases []kase
	if err := json.NewDecoder(os.Stdin).Decode(&cases); err != nil {
		panic(err)
	}
	out := []map[string]string{}
	for _, c := range cases {
		var buf bytes.Buffer
		h := slog.NewJSONHandler(&buf, &slog.HandlerOptions{Level: slog.Level(-1000)})
		rec := slog.NewRecord(time.Unix(c.Secs, c.Nanos).UTC(), level(c.Level), c.Msg, 0)
		for _, f := range c.Fields {
			var k string
			_ = json.Unmarshal(f[0], &k)
			rec.AddAttrs(attr(k, f[1]))
		}
		if err := h.Handle(context.Background(), rec); err != nil {
			panic(err)
		}
		out = append(out, map[string]string{"name": c.Name, "line": strings.TrimSuffix(buf.String(), "\n")})
	}
	enc := json.NewEncoder(os.Stdout)
	enc.SetEscapeHTML(false)
	enc.SetIndent("", " ")
	_ = enc.Encode(out)
}
