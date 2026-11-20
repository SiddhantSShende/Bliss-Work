package consumer

import (
	"reflect"
	"testing"
)

func TestSplitSubscribableDropsOnlyTheMissingTopic(t *testing.T) {
	wanted := []string{"task.events.v1", "auth.events", "messaging.events.v1", "billing.events.v1"}
	existing := map[string]bool{"task.events.v1": true, "auth.events": true, "messaging.events.v1": true}

	use, missing := splitSubscribable(wanted, existing)

	if want := []string{"task.events.v1", "auth.events", "messaging.events.v1"}; !reflect.DeepEqual(use, want) {
		t.Fatalf("use = %v, want %v", use, want)
	}
	if want := []string{"billing.events.v1"}; !reflect.DeepEqual(missing, want) {
		t.Fatalf("missing = %v, want %v", missing, want)
	}
}

func TestSplitSubscribableKeepsEverythingWhenAllExist(t *testing.T) {
	wanted := []string{"a", "b"}
	use, missing := splitSubscribable(wanted, map[string]bool{"a": true, "b": true})
	if !reflect.DeepEqual(use, wanted) || len(missing) != 0 {
		t.Fatalf("use=%v missing=%v", use, missing)
	}
}

// Nothing present means the cluster is not really up (or is a different one):
// an empty subscription helps nobody, so the original list is kept.
func TestSplitSubscribableNeverReturnsAnEmptySubscription(t *testing.T) {
	wanted := []string{"a", "b"}
	use, missing := splitSubscribable(wanted, map[string]bool{})
	if !reflect.DeepEqual(use, wanted) || len(missing) != 0 {
		t.Fatalf("use=%v missing=%v", use, missing)
	}
}
