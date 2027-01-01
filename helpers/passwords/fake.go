//go:build fake && !desktop

package main

import (
	"context"
	"os"
	"strconv"
	"time"
)

const version = "mellow-passwords-fake " + helperVersion + " " + protocol

type fixture struct {
	mode  string
	items []login
}

func newBackend() backend { return &fixture{} }
func (f *fixture) connect(_ context.Context, selector, _ string) fault {
	if selector == "denied" {
		return denied
	}
	f.mode = selector
	f.items = []login{{
		overview: overview{"vault", "login", "Fixture", time.Unix(1, 0), []website{{"https://login.example.test", anywhere}}, true},
		version:  1,
		fields:   []field{{"username", "", "Text", "fixture-user"}, {"password", "", "Concealed", "fixture-password"}, {"code", "extra", "Totp", "fixture-seed"}},
	}}
	return ""
}
func (f *fixture) vaults(context.Context) ([]vaultInfo, fault) {
	primary := vaultInfo{vault{"vault", "Fixture"}, uint32(len(f.items)), 1}
	empty := vaultInfo{vault{"empty", "Other"}, 1, 1}
	switch f.mode {
	case "timing-early":
		return []vaultInfo{primary, empty}, ""
	case "timing-late":
		return []vaultInfo{empty, primary}, ""
	}
	return []vaultInfo{primary}, ""
}
func (f *fixture) timing() bool {
	return f.mode == "timing-early" || f.mode == "timing-late"
}

func (f *fixture) list(_ context.Context, id string) ([]overview, fault) {
	if f.timing() {
		if (f.mode == "timing-early") == (id == "vault") {
			time.Sleep(1600 * time.Millisecond)
		} else {
			time.Sleep(3200 * time.Millisecond)
		}
		if id == "empty" {
			return nil, ""
		}
	}
	out := make([]overview, len(f.items))
	for i, r := range f.items {
		out[i] = r.overview
	}
	return out, ""
}
func (f *fixture) names(_ context.Context, refs []reference) ([]*string, fault) {
	if f.timing() {
		time.Sleep(500 * time.Millisecond)
	}
	names := make([]*string, len(refs))
	for i, r := range refs {
		for _, l := range f.items {
			if l.id == r.Item {
				names[i] = &l.fields[0].value
			}
		}
	}
	return names, ""
}
func (f *fixture) read(ctx context.Context, r reference) (login, fault) {
	if f.timing() {
		time.Sleep(200 * time.Millisecond)
	}
	if f.mode == "slow" {
		select {
		case <-ctx.Done():
			return login{}, unavailable
		case <-time.After(5 * time.Second):
		}
	}
	for _, l := range f.items {
		if l.id == r.Item {
			return l, ""
		}
	}
	return login{}, stale
}
func (f *fixture) otp(context.Context, reference, field) (string, fault) { return "123456", "" }
func (f *fixture) create(_ context.Context, s saveRequest, password []byte) (string, fault) {
	id := "created" + strconv.Itoa(len(f.items))
	f.items = append(f.items, login{
		overview: overview{s.Vault, id, s.Title, time.Unix(2, 0), []website{{s.Origin, exact}}, true},
		version:  1, fields: []field{{"username", "", "Text", s.Username}, {"password", "", "Concealed", string(password)}},
	})
	// Fail only after creation, when retrying could duplicate a login.
	switch f.mode {
	case "exit-after-save":
		os.Exit(42)
	case "broken-receipt":
		_ = writeFrame(os.Stdout, control, []byte("{"))
		os.Exit(43)
	case "write-failure":
		return "", unknown
	}
	return id, ""
}
