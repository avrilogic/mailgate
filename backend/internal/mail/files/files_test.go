package files

import (
	"io"
	"os"
	"path/filepath"
	"testing"
	"uuid"
)

func TestFolder(t *testing.T) {
	dir := t.TempDir()
	d, err := Open(dir)
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(dir, "notes.txt"), nil, 0o600); err != nil {
		t.Fatal(err)
	}
	id := uuid.NewV7()
	w, err := d.Create(id)
	if err != nil {
		t.Fatal(err)
	}
	_, _ = io.WriteString(w, "hello")
	if err := w.Close(); err != nil {
		t.Fatal(err)
	}
	if _, err := d.Create(id); err == nil {
		t.Error("a file was overwritten")
	}
	r, err := d.Open(id)
	if err != nil {
		t.Fatal(err)
	}
	_, _ = r.Seek(1, io.SeekStart)
	if b, _ := io.ReadAll(r); string(b) != "ello" {
		t.Errorf("read %q", b)
	}
	_ = r.Close()
	if list, err := d.List(); err != nil || len(list) != 1 || list[0] != id {
		t.Errorf("list: %v %v", list, err)
	}
	for range 2 { // the second time there is nothing to delete
		if err := d.Delete(id); err != nil {
			t.Error(err)
		}
	}
	if _, err := os.Stat(filepath.Join(dir, "notes.txt")); err != nil {
		t.Error("a foreign file is gone")
	}
	if _, err := Open(filepath.Join(dir, "missing")); err == nil {
		t.Error("a folder that is not there was opened")
	}
}
