//go:build fake && !desktop

package main

import (
	"bytes"
	"context"
	"fmt"
	"io"
	"strings"
	"testing"
	"time"
)

type scripted struct {
	fixture
	vaultChecks, lists, reads int
	partial, removed          bool
}

func (b *scripted) vaults(ctx context.Context) ([]vaultInfo, fault) {
	b.vaultChecks++
	if b.removed {
		return nil, ""
	}
	vs, _ := b.fixture.vaults(ctx)
	if b.partial {
		vs = append(vs, vaultInfo{vault{"lost", "Lost"}, 1, 1})
	}
	return vs, ""
}
func (b *scripted) list(ctx context.Context, id string) ([]overview, fault) {
	b.lists++
	if id == "lost" {
		return nil, unavailable
	}
	return b.fixture.list(ctx, id)
}
func (b *scripted) read(ctx context.Context, r reference) (login, fault) {
	b.reads++
	return b.fixture.read(ctx, r)
}

func loadCatalog(t testing.TB, c *catalog, b *scripted) bool {
	t.Helper()
	var partial bool
	err := c.load(t.Context(), b, func(op string, data any) error {
		if op == "complete" {
			partial = data.(map[string]bool)["partial"]
		}
		return nil
	})
	if err != nil {
		t.Fatal("load failed")
	}
	return partial
}

func setup(t testing.TB) (*catalog, *scripted, getRequest) {
	t.Helper()
	b := new(scripted)
	b.connect(t.Context(), "fixture", "1")
	c := new(catalog)
	loadCatalog(t, c, b)
	d, _ := parseSite("https://login.example.test")
	p, f := c.find(&d, "", 0)
	if f != "" || len(p.Items) != 1 {
		t.Fatal("no page")
	}
	return c, b, getRequest{p.Items[0].Ref, d, []string{"username", "password"}, nil}
}

func TestRefreshVersionsAndRevocation(t *testing.T) {
	c, b, g := setup(t)
	if loadCatalog(t, c, b) || b.vaultChecks != 2 || b.lists != 1 || c.lookup(g.Item) == nil {
		t.Fatal("refresh")
	}
	b.partial = true
	b.items = append(b.items, login{})
	if !loadCatalog(t, c, b) || b.lists != 3 || c.lookup(g.Item) != nil {
		t.Fatal("partial refresh")
	}
	b.removed = true
	if loadCatalog(t, c, b) || len(c.snapshots) != 0 {
		t.Fatal("removed vault retained")
	}
}

func TestReadRejectsChangedLogin(t *testing.T) {
	for _, mutate := range []func(l *login){
		func(l *login) { l.id = "wrong" },
		func(l *login) { l.vault = "other" },
		func(l *login) { l.title = "renamed" },
		func(l *login) { l.activeLogin = false },
		func(l *login) { l.updated = l.updated.Add(time.Second) },
		func(l *login) { l.websites[0].Behavior = never },
		func(l *login) { l.websites[0].URL += "/changed" },
		func(l *login) { l.fields[1].kind = "Text" },
		func(l *login) { l.fields[1].section = "custom" },
		func(l *login) { l.fields = append(l.fields, l.fields[1]) },
	} {
		c, b, g := setup(t)
		mutate(&b.items[0])
		if vals, f := c.get(t.Context(), b, g); f == "" || vals != nil {
			t.Fatal("released changed login")
		}
	}
}

func TestCodeDoesNotNeedSecretReference(t *testing.T) {
	c, b, g := setup(t)
	g.Roles = []string{"otp"}
	b.items[0].fields[2].id = "TOTP_onetimepassword"
	b.items[0].fields[2].section = "Extra Details"
	if values, f := c.get(t.Context(), b, g); f != "" || len(values) != 1 || values[0] != "123456" || b.reads != 1 {
		t.Fatal("sectioned code")
	}
}

func TestCodeComesFromCurrentLogin(t *testing.T) {
	c, b, g := setup(t)
	if values, f := c.get(t.Context(), b, g); f != "" || len(values) != 2 || b.reads != 1 {
		t.Fatal("unrequested code")
	}
	g.Roles = []string{"otp"}
	b.items[0].fields[2].code = "00001234"
	if values, f := c.get(t.Context(), b, g); f != "" || len(values) != 1 || values[0] != "00001234" {
		t.Fatal("current code")
	}
	b.items[0].updated = b.items[0].updated.Add(time.Second)
	if values, f := c.get(t.Context(), b, g); f != stale || values != nil || c.lookup(g.Item) != nil {
		t.Fatal("stale code")
	}
}

func TestRejectUnavailableCodes(t *testing.T) {
	for _, code := range []string{"", "12345", "123456789", "123 456", "abcdef"} {
		c, b, g := setup(t)
		g.Roles = []string{"username", "otp"}
		b.items[0].fields[2].value = "654321" // A numeric seed must never be used as a fallback.
		b.items[0].fields[2].code = code
		if values, f := c.get(t.Context(), b, g); f != unavailable || values != nil {
			t.Fatal("invalid code")
		}
	}

	c, b, g := setup(t)
	g.Roles = []string{"otp"}
	b.items[0].fields = append([]field{{kind: "Totp"}}, b.items[0].fields...)
	if values, f := c.get(t.Context(), b, g); f != unavailable || values != nil {
		t.Fatal("ambiguous code")
	}
}

func TestManualChoiceIsBoundToSavedOrigin(t *testing.T) {
	c, b, g := setup(t)
	saved := g.Destination.Origin
	g.Once = &saved
	if _, f := c.get(t.Context(), b, g); f != invalid {
		t.Fatal("redundant confirmation")
	}
	g.Destination, _ = parseSite("https://other.test:8443")
	if _, f := c.get(t.Context(), b, g); f != "" {
		t.Fatal("confirmed choice")
	}
	wrong := "https://login.example.test:444"
	g.Once = &wrong
	if _, f := c.get(t.Context(), b, g); f != invalid || b.reads != 1 {
		t.Fatal("wrong selection")
	}
	for _, sites := range [][]site{
		{{Origin: saved, Behavior: exact}},
		{{Origin: saved, Behavior: anywhere}, {Origin: "https://accounts.other.test", Behavior: exact}},
		{{Origin: saved, Behavior: never}},
		{{Origin: saved, Behavior: anywhere}, {Origin: "https://another.test", Behavior: never}},
	} {
		if permits(sites, g.Destination, &saved) {
			t.Fatal("restriction bypass")
		}
	}
}

func TestPaginationAndCursorScope(t *testing.T) {
	c, b, g := setup(t)
	for i := 0; i < 50; i++ {
		l := b.items[0]
		l.id = fmt.Sprintf("i%d", i)
		b.items = append(b.items, l)
	}
	loadCatalog(t, c, b)
	first, f := c.find(&g.Destination, "", 0)
	if f != "" || len(first.Items) != 50 || first.Next == nil {
		t.Fatal("missing cursor")
	}
	last, f := c.find(&g.Destination, "", *first.Next)
	if f != "" || len(last.Items) != 1 || last.Next != nil {
		t.Fatal("wrong last page")
	}
	if _, f := c.find(&g.Destination, "", *first.Next); f != stale {
		t.Fatal("cursor replay")
	}
	first, _ = c.find(nil, "Fixture", 0)
	if _, f := c.find(nil, "change", *first.Next); f != stale {
		t.Fatal("cross-query cursor")
	}
}

func TestSaveNewOnly(t *testing.T) {
	for _, mode := range []string{"ok", "write-failure", "removed", "bad"} {
		c, b, g := setup(t)
		b.mode = mode
		b.removed = mode == "removed"
		q := saveRequest{Vault: "vault", Origin: g.Destination.Origin, Title: "Saved", Username: "fixture-user"}
		if mode == "bad" {
			q.Origin += "/private"
		}
		ref, f := c.save(t.Context(), b, q, []byte("synthetic"))
		switch mode {
		case "ok":
			if f != "" || ref.Item == g.Item.Item || len(b.items) != 2 || b.items[1].websites[0].URL != q.Origin {
				t.Fatal("new login")
			}
		case "write-failure":
			if f != unknown || len(b.items) != 2 || c.lookup(g.Item) != nil {
				t.Fatal("write replay")
			}
		default:
			if f == "" || len(b.items) != 1 {
				t.Fatal("unsafe write")
			}
		}
	}
}

func TestRejectBeforeSDK(t *testing.T) {
	for _, p := range []string{
		`{"id":1,"op":"connect","data":{}}`,
		`{"id":1,"op":"hello","data":{"protocol":"old","selector":"fixture","app_version":"1"}}`,
		`{"id":1,"op":"hello","data":{"protocol":"MellowNext-Passwords-v1","selector":" ","app_version":"1"}}`,
		`{"id":1,"op":"update","data":{}}`,
	} {
		b := new(scripted)
		s := session{backend: b}
		c, err := readCommand(bytes.NewReader(packet(control, p)))
		if err != nil || s.handle(t.Context(), c, io.Discard) != errWire || len(b.items) != 0 {
			t.Fatal("unexpected SDK call")
		}
	}
	for _, raw := range []string{"", string(packet(value, "foo")), string(packet(control, "xx"))} {
		msg := packet(control, `{"id":1,"op":"save","data":{"vault":"a","origin":"https://login.test","title":"A","username":"","role":"password","length":2}}`)
		if _, err := readCommand(io.MultiReader(bytes.NewReader(msg), strings.NewReader(raw))); err == nil {
			t.Fatal("bad save frame")
		}
	}
}

func BenchmarkMatch5000(b *testing.B) {
	c, f, g := setup(b)
	for i := 1; i < 5000; i++ {
		l := f.items[0]
		l.id = fmt.Sprintf("i%d", i)
		f.items = append(f.items, l)
	}
	loadCatalog(b, c, f)
	for b.Loop() {
		c.find(&g.Destination, "", 0)
	}
}

type blocked struct {
	fixture
	started, release chan struct{}
}

func (b *blocked) connect(context.Context, string, string) fault {
	close(b.started)
	<-b.release // Model an SDK call which ignores its context.
	return unavailable
}

func TestEOFDoesNotWaitForSDK(t *testing.T) {
	b := &blocked{started: make(chan struct{}), release: make(chan struct{})}
	defer close(b.release)
	in, writer := io.Pipe()
	defer writer.Close()
	reader, out := io.Pipe()
	defer reader.Close()
	done := make(chan struct{})
	go func() { serve(in, out, b); close(done) }()
	hello := `{"id":1,"op":"hello","data":{"protocol":"MellowNext-Passwords-v1","selector":"fixture","app_version":"1"}}`
	if _, err := writer.Write(packet(control, hello)); err != nil {
		t.Fatal(err)
	}
	if _, err := readFrame(reader, control); err != nil {
		t.Fatal(err)
	}
	if _, err := writer.Write(packet(control, `{"id":2,"op":"connect","data":{}}`)); err != nil {
		t.Fatal(err)
	}
	select {
	case <-b.started:
	case <-time.After(time.Second):
		t.Fatal("connect did not start")
	}
	writer.Close()
	select {
	case <-done:
	case <-time.After(time.Second):
		t.Fatal("EOF waited for connect")
	}
}

func TestRequestIDsAndRoleValidation(t *testing.T) {
	c, b, g := setup(t)
	s := session{backend: b, connected: true, lastID: 4, hello: hello{Protocol: protocol}, catalog: *c}
	for _, op := range []string{"load", "forget", "match", "connect"} {
		if err := s.handle(t.Context(), command{request: request{ID: 4, Op: op, Data: []byte("{}")}}, io.Discard); err != errWire {
			t.Fatal("ID replay accepted")
		}
	}
	for _, roles := range [][]string{{}, {"password", "password"}, {"unknown"}, {"otp", "seed"}} {
		g.Roles = roles
		if g.valid() {
			t.Fatal("bad request roles")
		}
	}
	if b.reads != 0 || b.vaultChecks != 1 {
		t.Fatal("unexpected SDK access")
	}
}

func TestSnapshotFeedIsBounded(t *testing.T) {
	c, b, _ := setup(t)
	for i := 1; i < 257; i++ {
		l := b.items[0]
		l.id = fmt.Sprintf("i%d", i)
		b.items = append(b.items, l)
	}
	var chunks []int
	err := c.load(t.Context(), b, func(op string, data any) error {
		if op == "vault" {
			chunk := data.(vaultChunk)
			if chunk.More != (len(chunks) == 0) || chunk.Vault.ID != "vault" {
				t.Fatal("wrong continuation")
			}
			chunks = append(chunks, len(chunk.Sites))
		}
		return nil
	})
	if err != nil || len(chunks) != 2 || chunks[0] != 256 || chunks[1] != 1 {
		t.Fatal("wrong site feed")
	}
}
