// Package files reads pages from Markdown files in a folder. A file is
// `<order>-<slug>.md` or `<slug>.md`; its first `# ` line is the title. The
// folder is read on every call, so an edit shows without a restart.
package files

import (
	"bytes"
	"context"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strconv"
	"strings"

	"github.com/yuin/goldmark"
	"github.com/yuin/goldmark/extension"

	"mailgate/internal/kernel"
	"mailgate/internal/pages"
)

// Folder implements pages.Source.
type Folder struct{ Dir string }

var _ pages.Source = Folder{}

var name = regexp.MustCompile(`^(?:(\d{1,3})-)?([a-z0-9][a-z0-9-]{0,40})\.md$`)

// md renders without raw HTML.
var md = goldmark.New(goldmark.WithExtensions(extension.GFM))

const maxFile = 256 << 10

type entry struct {
	path  string
	slug  string
	order int
}

func (f Folder) entries() ([]entry, error) {
	des, err := os.ReadDir(f.Dir)
	if err != nil {
		return nil, err
	}
	var list []entry
	for _, d := range des {
		m := name.FindStringSubmatch(d.Name())
		if d.IsDir() || m == nil {
			continue
		}
		order, _ := strconv.Atoi(m[1])
		list = append(list, entry{path: filepath.Join(f.Dir, d.Name()), slug: m[2], order: order})
	}
	slices.SortFunc(list, func(a, b entry) int {
		if a.order != b.order {
			return a.order - b.order
		}
		return strings.Compare(a.slug, b.slug)
	})
	return list, nil
}

func read(e entry, render bool) (pages.Page, error) {
	b, err := os.ReadFile(e.path)
	if err != nil {
		return pages.Page{}, err
	}
	if len(b) > maxFile {
		b = b[:maxFile]
	}
	p := pages.Page{Slug: e.slug, Title: e.slug, Order: e.order}
	for line := range strings.SplitSeq(string(b), "\n") {
		if t, ok := strings.CutPrefix(strings.TrimSpace(line), "# "); ok {
			p.Title = strings.TrimSpace(t)
			break
		}
	}
	if render {
		var out bytes.Buffer
		if err := md.Convert(b, &out); err != nil {
			return pages.Page{}, err
		}
		p.HTML = out.String()
	}
	return p, nil
}

// List reads the titles.
func (f Folder) List(context.Context) ([]pages.Page, error) {
	es, err := f.entries()
	if err != nil {
		return nil, err
	}
	list := make([]pages.Page, 0, len(es))
	for _, e := range es {
		p, err := read(e, false)
		if err != nil {
			return nil, err
		}
		list = append(list, p)
	}
	return list, nil
}

// Get reads and renders one page.
func (f Folder) Get(_ context.Context, slug string) (pages.Page, error) {
	es, err := f.entries()
	if err != nil {
		return pages.Page{}, err
	}
	for _, e := range es {
		if e.slug == slug {
			return read(e, true)
		}
	}
	return pages.Page{}, kernel.Fail(kernel.NotFound, "there is no page %q", slug)
}
