package config

import (
	"reflect"
	"testing"
)

func TestLoad(t *testing.T) {
	env := map[string]string{}
	get := func(k string) string { return env[k] }
	if _, err := Load(get); err == nil {
		t.Error("the database address is required")
	}
	env["MAILGATE_DATABASE_URL"] = "postgres://x"
	if _, err := Load(get); err == nil {
		t.Error("the key file is required")
	}
	env["MAILGATE_SECRET_KEY_FILE"] = "/run/key"
	if _, err := Load(get); err == nil {
		t.Error("the public address is required")
	}
	env["MAILGATE_PUBLIC_URL"] = "https://mail.example.test/"
	want := Config{
		DatabaseURL: "postgres://x", Addr: ":8840", CookieSecure: true,
		PublicURL: "https://mail.example.test", SecretKey: Secret{Name: "MAILGATE_SECRET_KEY", File: "/run/key"},
		MailPorts: []int{143, 465, 587, 993}, MaxAttachmentMB: 15, VAPIDSubject: "https://mail.example.test",
		GoogleSecret: Secret{Name: "MAILGATE_GOOGLE_CLIENT_SECRET"}, VAPIDKeys: Secret{Name: "MAILGATE_VAPID_KEYS"},
		PostgateKey:       Secret{Name: "MAILGATE_POSTGATE_KEY"},
		UpstreamReporters: "admins", UpstreamInfo: "version", UpstreamURL: DefaultUpstreamURL, UpstreamAppKey: DefaultUpstreamAppKey,
	}
	if c, err := Load(get); err != nil || !reflect.DeepEqual(c, want) {
		t.Errorf("defaults: %+v %v", c, err)
	}
	env["MAILGATE_MAIL_PORTS"] = "993, 2525"
	env["MAILGATE_COOKIE_SECURE"] = "false"
	env["MAILGATE_MAIL_ALLOW_PRIVATE"] = "true"
	env["MAILGATE_MAX_ATTACHMENT_MB"] = "40"
	if c, err := Load(get); err != nil || c.CookieSecure || !c.MailAllowPrivate || c.MaxAttachmentMB != 40 || !reflect.DeepEqual(c.MailPorts, []int{993, 2525}) {
		t.Errorf("settings: %+v %v", c, err)
	}
	for k, v := range map[string]string{
		"MAILGATE_COOKIE_SECURE":     "maybe",
		"MAILGATE_MAIL_PORTS":        "993,x",
		"MAILGATE_PUBLIC_URL":        "https://mail.example.test/app",
		"MAILGATE_MAX_ATTACHMENT_MB": "25 MB",
	} {
		old := env[k]
		env[k] = v
		if _, err := Load(get); err == nil {
			t.Errorf("%s=%q must be refused, not ignored", k, v)
		}
		env[k] = old
	}
}
