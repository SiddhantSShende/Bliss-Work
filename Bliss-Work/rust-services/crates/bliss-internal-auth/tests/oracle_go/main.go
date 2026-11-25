// Runs the REAL legacy Go internalauth.Matches (services/shared/internalauth) over the corpus.
// stdin: [[provided, expected], ...] (JSON strings). stdout: [bool, ...].
package main

import (
	"encoding/json"
	"os"

	internalauth "github.com/task-board/shared-internalauth"
)

func main() {
	var pairs [][2]string
	if err := json.NewDecoder(os.Stdin).Decode(&pairs); err != nil {
		panic(err)
	}
	out := make([]bool, len(pairs))
	for i, p := range pairs {
		out[i] = internalauth.Matches(p[0], p[1])
	}
	_ = json.NewEncoder(os.Stdout).Encode(out)
}
