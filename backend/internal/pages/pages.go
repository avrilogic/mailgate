// Package pages serves texts the operator writes as Markdown files in a
// folder: imprint, privacy policy, terms. Every installation has its own, so
// they are configuration, not code. There are no rules here, only a use case
// and its port.
package pages

import (
	"context"
	"regexp"

	"mailgate/internal/kernel"
)

// Page is one text.
type Page struct {
	Slug  string
	Title string
	// HTML is rendered from the operator's Markdown; the operator is
	// trusted, raw HTML in it is still dropped.
	HTML string
	// Order sorts the links; from the file name prefix ("10-imprint.md").
	Order int
}

// Source reads the folder.
type Source interface {
	List(ctx context.Context) ([]Page, error)
	Get(ctx context.Context, slug string) (Page, error)
}

// Service lists and returns pages to anybody, signed in or not.
type Service struct{ Source Source }

var slug = regexp.MustCompile(`^[a-z0-9][a-z0-9-]{0,40}$`)

// List returns the pages without their text, for links.
func (s *Service) List(ctx context.Context) ([]Page, error) {
	if s.Source == nil {
		return nil, nil
	}
	return s.Source.List(ctx)
}

// Get returns one page.
func (s *Service) Get(ctx context.Context, name string) (Page, error) {
	if s.Source == nil || !slug.MatchString(name) {
		return Page{}, kernel.Fail(kernel.NotFound, "there is no page %q", name)
	}
	return s.Source.Get(ctx, name)
}
