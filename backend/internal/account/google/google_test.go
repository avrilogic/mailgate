package google

import (
	"encoding/base64"
	"errors"
	"net/http"
	"net/http/httptest"
	"testing"

	"mailgate/internal/kernel"
)

func TestSafeNext(t *testing.T) {
	for next, want := range map[string]string{
		"/drafts?id=1":        "/drafts?id=1",
		"/drafts/1#x":         "/drafts/1#x",
		"":                    "/",
		"drafts":              "/",
		"https://evil.test":   "/",
		"//evil.test":         "/",
		"/\\evil.test":        "/",
		"/\t/evil.test":       "/",
		"/\n/evil.test":       "/",
		"/\r/evil.test":       "/",
		"/a\\..\\\\evil.test": "/",
		"\t//evil.test":       "/",
	} {
		if got := safeNext(next); got != want {
			t.Errorf("%q goes to %q, want %q", next, got, want)
		}
	}
}

func TestCode(t *testing.T) {
	for _, c := range []struct {
		err  error
		f    flow
		want string
	}{
		{kernel.Fail(kernel.Unauthenticated, "x"), flow{}, refused},
		{kernel.Fail(kernel.Forbidden, "x"), flow{}, unknown},
		{kernel.Fail(kernel.Forbidden, "x"), flow{Invitation: "i"}, otherAddress},
		{kernel.Fail(kernel.Exists, "x"), flow{Invitation: "i"}, exists},
		{kernel.Fail(kernel.Exists, "x"), flow{Link: true}, taken},
		{kernel.Fail(kernel.NotFound, "x"), flow{Invitation: "i"}, invitation},
		{kernel.Fail(kernel.Precondition, "x"), flow{Invitation: "i"}, invitation},
		{kernel.Fail(kernel.Invalid, "x"), flow{}, failed},
		{errors.New("x"), flow{}, failed},
	} {
		if got := code(c.err, c.f); got != c.want {
			t.Errorf("%#v with %+v is %q, want %q", c.err, c.f, got, c.want)
		}
	}
}

// What went wrong goes to the page as a code, never as a text.
func TestCallbackAnswersWithACode(t *testing.T) {
	started := base64.RawURLEncoding.EncodeToString([]byte(`{"s":"state"}`))
	for query, want := range map[string]string{
		"?state=other":                     "/login?error=google_expired",
		"?state=state&error=access_denied": "/login?error=google_cancelled",
	} {
		r := httptest.NewRequest(http.MethodGet, "/auth/google/callback"+query, nil)
		r.AddCookie(&http.Cookie{Name: flowCookie, Value: started})
		w := httptest.NewRecorder()
		(&Handler{}).callback(w, r)
		if got := w.Header().Get("Location"); got != want {
			t.Errorf("%s goes to %q, want %q", query, got, want)
		}
	}
}
