// json.Marshal(float64) is what slog's JSON handler calls for a float attribute (HTML escaping off
// does not matter for numbers). stdin: JSON array of u64 bit patterns. stdout: array of strings.
package main

import (
	"encoding/json"
	"math"
	"os"
)

func main() {
	var bits []uint64
	if err := json.NewDecoder(os.Stdin).Decode(&bits); err != nil {
		panic(err)
	}
	out := make([]string, len(bits))
	for i, b := range bits {
		s, err := json.Marshal(math.Float64frombits(b))
		if err != nil {
			panic(err)
		}
		out[i] = string(s)
	}
	_ = json.NewEncoder(os.Stdout).Encode(out)
}
