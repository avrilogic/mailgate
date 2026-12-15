// Package live tells open web apps what changed. One process, so a hub in
// memory is enough: no broker (constitution, principle I). A change is only
// a hint to read again; nothing is lost if one is dropped.
package live

import (
	"sync"
	"uuid"
)

// Topic of a change.
type Topic string

const (
	Draft      Topic = "draft"
	Mailbox    Topic = "mailbox"
	Connection Topic = "connection"
	Audit      Topic = "audit"
	Report     Topic = "report"
)

// Change says that something of an account changed.
type Change struct {
	Topic Topic
	ID    string
}

const buffer = 32

// Hub passes changes to the watchers of each account.
type Hub struct {
	mu    sync.Mutex
	watch map[uuid.UUID]map[chan Change]struct{}
}

// New returns an empty hub.
func New() *Hub { return &Hub{watch: map[uuid.UUID]map[chan Change]struct{}{}} }

// Watch returns the account's changes until stop is called.
func (h *Hub) Watch(account uuid.UUID) (<-chan Change, func()) {
	ch := make(chan Change, buffer)
	h.mu.Lock()
	if h.watch[account] == nil {
		h.watch[account] = map[chan Change]struct{}{}
	}
	h.watch[account][ch] = struct{}{}
	h.mu.Unlock()
	var once sync.Once
	return ch, func() {
		once.Do(func() {
			h.mu.Lock()
			delete(h.watch[account], ch)
			if len(h.watch[account]) == 0 {
				delete(h.watch, account)
			}
			h.mu.Unlock()
		})
	}
}

// Changed tells the account's watchers. A watcher that does not keep up
// misses it; the next change or a reload brings it up to date.
func (h *Hub) Changed(account uuid.UUID, topic Topic, id string) {
	h.mu.Lock()
	defer h.mu.Unlock()
	for ch := range h.watch[account] {
		select {
		case ch <- Change{Topic: topic, ID: id}:
		default:
		}
	}
}

// Watchers counts open watches, for tests.
func (h *Hub) Watchers(account uuid.UUID) int {
	h.mu.Lock()
	defer h.mu.Unlock()
	return len(h.watch[account])
}
