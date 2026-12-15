package files

import (
	"context"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"mailgate/internal/kernel"
)

func TestFolder(t *testing.T) {
	dir := t.TempDir()
	write := func(n, s string) { _ = os.WriteFile(filepath.Join(dir, n), []byte(s), 0o600) }
	write("20-privacy.md", "# Privacy\n\nWe keep *little*.\n")
	write("10-imprint.md", "# Imprint\n\nJane Doe<script>alert(1)</script>\n")
	write("notes.txt", "ignored")
	write("Bad Name.md", "# ignored")
	f := Folder{Dir: dir}
	ctx := context.Background()
	list, err := f.List(ctx)
	if err != nil || len(list) != 2 || list[0].Slug != "imprint" || list[1].Title != "Privacy" {
		t.Fatalf("list: %+v %v", list, err)
	}
	p, err := f.Get(ctx, "imprint")
	if err != nil || !strings.Contains(p.HTML, "<h1>Imprint</h1>") || strings.Contains(p.HTML, "<script>") {
		t.Errorf("get: %+v %v", p, err)
	}
	if _, err := f.Get(ctx, "nope"); !kernel.Is(err, kernel.NotFound) {
		t.Errorf("unknown: %v", err)
	}
}
