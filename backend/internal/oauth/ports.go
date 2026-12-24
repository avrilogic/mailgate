package oauth

import (
	"context"
	"time"
	"uuid"

	"mailgate/internal/kernel"
)

// Store keeps clients, requests, connections, codes and tokens. Every method
// is one transaction. Connections are seen only by their owner.
type Store interface {
	InsertClient(ctx context.Context, c Client) error
	// Client returns kernel.NotFound for an unknown id.
	Client(ctx context.Context, id string) (Client, error)

	InsertRequest(ctx context.Context, r Request) error
	Request(ctx context.Context, id uuid.UUID) (Request, error)

	// Grant ends the request and stores the connection (new or saved with
	// its version) and the code, all in one transaction. kernel.NotFound if
	// the request is gone, kernel.Conflict if the connection changed.
	Grant(ctx context.Context, actor kernel.Actor, request uuid.UUID, c *Connection, isNew bool, code Code) error
	// DeleteRequest ends a request the person refused.
	DeleteRequest(ctx context.Context, id uuid.UUID) error

	// ActiveConnection returns the actor's active connection to a client,
	// kernel.NotFound if there is none.
	ActiveConnection(ctx context.Context, actor kernel.Actor, client string) (*Connection, error)
	Connection(ctx context.Context, actor kernel.Actor, id uuid.UUID) (*Connection, error)
	// SaveConnection writes c if its version is unchanged; a revoked
	// connection loses its tokens in the same transaction.
	SaveConnection(ctx context.Context, actor kernel.Actor, c *Connection) (*Connection, error)
	// SaveConnections does that for several, all or none.
	SaveConnections(ctx context.Context, actor kernel.Actor, list []*Connection) error
	ListConnections(ctx context.Context, actor kernel.Actor) ([]ConnectionRow, error)

	// TakeCode removes and returns a code; kernel.NotFound if there is none.
	TakeCode(ctx context.Context, hash []byte) (Code, error)
	// Token returns a token with its connection; kernel.NotFound if none.
	Token(ctx context.Context, hash []byte) (Token, *Connection, error)
	// IssueTokens stores new tokens and notes the connection's use. If old
	// is given, it is marked used in the same transaction, unless somebody
	// was faster: then kernel.Conflict and nothing is stored.
	IssueTokens(ctx context.Context, old []byte, tokens []Token, connection uuid.UUID, now time.Time) error
	// RevokeFamily deletes every token of a family.
	RevokeFamily(ctx context.Context, family uuid.UUID) error
	// RevokeToken deletes one token and, for a refresh token, its family.
	RevokeToken(ctx context.Context, hash []byte) error
}

// ConnectionRow is a connection in the list, with its client's name.
type ConnectionRow struct {
	ConnectionData
	ClientName string
}

// Secrets makes tokens and secrets and hashes them for the store.
type Secrets interface {
	NewToken() string
	HashToken(token string) []byte
}

// Accounts knows whether an account is active; another module keeps them.
type Accounts interface {
	Active(ctx context.Context, account uuid.UUID) (bool, error)
}

// Mailboxes checks that mailboxes belong to the actor.
type Mailboxes interface {
	// Owned returns kernel.NotFound if one of them is not the actor's.
	Owned(ctx context.Context, actor kernel.Actor, ids []uuid.UUID) error
}
