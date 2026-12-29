// Package files keeps the bytes of files behind links in a folder, one file
// each, named by its id.
package files

import (
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"path/filepath"
	"uuid"

	"mailgate/internal/mail"
)

// Folder implements mail.Files. Names are ids only, so none leads out of it.
type Folder struct{ dir string }

var _ mail.Files = Folder{}

// Open checks that dir is there and can be written.
func Open(dir string) (Folder, error) {
	f, err := os.CreateTemp(dir, ".mailgate-")
	if err != nil {
		return Folder{}, fmt.Errorf("the folder must be there and writable (the image runs as user 65532): %w", err)
	}
	return Folder{dir}, errors.Join(f.Close(), os.Remove(f.Name()))
}

func (d Folder) path(id uuid.UUID) string { return filepath.Join(d.dir, id.String()) }

// file is on the disk, not only in the system's memory, once it is closed.
type file struct{ *os.File }

func (f file) Close() error {
	// Both, so that a full disk still frees the handle.
	return errors.Join(f.File.Sync(), f.File.Close())
}

// Create starts a new file.
func (d Folder) Create(id uuid.UUID) (io.WriteCloser, error) {
	f, err := os.OpenFile(d.path(id), os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o600)
	if err != nil {
		return nil, err
	}
	return file{f}, nil
}

// Open reads a file.
func (d Folder) Open(id uuid.UUID) (io.ReadSeekCloser, error) {
	f, err := os.Open(d.path(id))
	if err != nil {
		return nil, err
	}
	return f, nil
}

// Delete removes a file. A download that runs keeps it until it ends.
func (d Folder) Delete(id uuid.UUID) error {
	if err := os.Remove(d.path(id)); err != nil && !errors.Is(err, fs.ErrNotExist) {
		return err
	}
	return nil
}

// List returns every file; what has another kind of name is not ours.
func (d Folder) List() ([]uuid.UUID, error) {
	entries, err := os.ReadDir(d.dir)
	if err != nil {
		return nil, err
	}
	var list []uuid.UUID
	for _, e := range entries {
		if id, err := uuid.Parse(e.Name()); err == nil && id.String() == e.Name() {
			list = append(list, id)
		}
	}
	return list, nil
}
