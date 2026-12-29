package mail

import (
	"strings"
	"testing"

	"mailgate/internal/kernel"
)

// limits is what mailgate has without a setting.
var limits = Limits{File: 15 << 20}

func TestLimits(t *testing.T) {
	const mb = 1 << 20
	for _, c := range [][4]int64{ // file, one draft, inside a tool call
		{5, 20, 5}, {15, 20, 15}, {20, 20, 15}, {40, 40, 15},
	} {
		l := Limits{File: c[0] * mb}
		if l.Draft() != c[1]*mb || l.Inline() != c[2]*mb {
			t.Errorf("%d MB: draft %d, inline %d", c[0], l.Draft()/mb, l.Inline()/mb)
		}
	}
	if FitsServer(5, 0) != nil || FitsServer(5, 5) != nil {
		t.Error("no limit, or exactly the limit, is no reason to refuse")
	}
	if err := FitsServer(27*mb, 25*mb); !kernel.Is(err, kernel.Precondition) || !strings.Contains(err.Error(), "27.0 MB") || !strings.Contains(err.Error(), "25.0 MB") {
		t.Errorf("too large for the server: %v", err)
	}
}
