// Package seal encrypts secrets that mailgate must be able to read again,
// such as the app passwords of mailboxes. AES-256-GCM with a fresh nonce per
// value; the owner's id is bound in as additional data, so a sealed value
// copied to another row does not open.
package seal

import (
	"crypto/aes"
	"crypto/cipher"
	"crypto/rand"
	"errors"
	"fmt"
	"os"
	"uuid"
)

// version 1 is the only key so far; it leads every sealed value so that a
// second key can be added later without guessing.
const version byte = 1

// Box seals and opens.
type Box struct{ aead cipher.AEAD }

// New builds a box from a 32-byte key.
func New(key []byte) (*Box, error) {
	if len(key) != 32 {
		return nil, fmt.Errorf("the secret key must be 32 bytes, not %d", len(key))
	}
	block, err := aes.NewCipher(key)
	if err != nil {
		return nil, err
	}
	aead, err := cipher.NewGCM(block)
	if err != nil {
		return nil, err
	}
	return &Box{aead: aead}, nil
}

// FromFile reads the key from a file. A file with 44 characters of base64 or
// 64 hex digits is not accepted: the file holds the raw bytes
// (`head -c 32 /dev/urandom > key`).
func FromFile(path string) (*Box, error) {
	key, err := os.ReadFile(path)
	if err != nil {
		return nil, fmt.Errorf("read the secret key: %w", err)
	}
	return New(key)
}

// Seal encrypts secret for owner.
func (b *Box) Seal(owner uuid.UUID, secret string) ([]byte, error) {
	nonce := make([]byte, b.aead.NonceSize(), 1+b.aead.NonceSize()+len(secret)+b.aead.Overhead())
	_, _ = rand.Read(nonce)
	out := append([]byte{version}, nonce...)
	return b.aead.Seal(out, nonce, []byte(secret), owner[:]), nil
}

// Open decrypts what Seal made for the same owner.
func (b *Box) Open(owner uuid.UUID, sealed []byte) (string, error) {
	n := b.aead.NonceSize()
	if len(sealed) < 1+n || sealed[0] != version {
		return "", errors.New("sealed value has an unknown format")
	}
	plain, err := b.aead.Open(nil, sealed[1:1+n], sealed[1+n:], owner[:])
	if err != nil {
		return "", errors.New("sealed value does not open with this key")
	}
	return string(plain), nil
}
