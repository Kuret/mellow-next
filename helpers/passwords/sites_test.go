package main

import "testing"

func TestDestinations(t *testing.T) {
	for _, raw := range []string{
		"http://login.test",
		"https:///host",
		"https://user@host",
		"https://user:pass@host",
		"https://example..org",
		"https://example.org.",
		"https://[::1]:0",
		"https://[127.0.0.1]",
		"https://[example.org]",
		"https://example.org\\@evil.org",
		"https://127.1",
		"https://example.org:65536",
		"https://%61.example.org",
	} {
		if _, ok := parseSite(raw); ok {
			t.Fatal("invalid origin")
		}
	}
	for raw, want := range map[string]string{
		"https://bücher.example:443/a?secret": "https://xn--bcher-kva.example",
		"HTTPS://FOO.Example:8443/path":       "https://foo.example:8443",
		"https://[::1]":                       "https://[::1]",
		"https://127.0.0.1":                   "https://127.0.0.1",
	} {
		if d, ok := parseSite(raw); !ok || d.Origin != want {
			t.Fatal("wrong origin")
		}
	}
}

func TestBehavior(t *testing.T) {
	for _, c := range []struct {
		a, b    string
		matches bool
	}{
		{"example.co.uk", "www.example.co.uk:444", true}, {"one.github.io", "two.github.io", false},
		{"127.0.0.1", "127.0.0.1:444", false}, {"app.localhost", "app.localhost:444", false},
		{"localhost", "localhost", true}, {"[::1]", "[::1]:123", false}, {"github.io", "foo.github.io", false},
	} {
		a, _ := parseSite("https://" + c.a)
		b, _ := parseSite("https://" + c.b)
		if a.matches(b, anywhere) != c.matches || a.matches(b, never) || a.matches(b, exact) != (a.Origin == b.Origin) {
			t.Fatal("match policy")
		}
	}
}
