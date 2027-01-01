package main

import (
	"context"
	"encoding/json"
	"io"
	"reflect"
	"strings"
	"time"
)

type hello struct {
	Protocol string `json:"protocol"`
	Selector string `json:"selector"`
	Version  string `json:"app_version"`
}
type session struct {
	backend   backend
	hello     hello
	connected bool
	lastID    uint64
	catalog
}

func (r request) parse(dst any) bool {
	var keys map[string]json.RawMessage
	return decode(r.Data, dst) == nil && json.Unmarshal(r.Data, &keys) == nil && len(keys) == reflect.TypeOf(dst).Elem().NumField()
}

type command struct {
	request
	save     saveRequest
	password []byte
}

func readCommand(in io.Reader) (command, error) {
	var c command
	q, err := requestFrom(in)
	if err != nil {
		return c, err
	}
	c.request = q
	if q.Op == "save" {
		if !q.parse(&c.save) || c.save.Role != "password" || c.save.Length <= 0 || c.save.Length > maxValue {
			return c, errWire
		}
		c.password, err = readFrame(in, value)
		if err != nil || len(c.password) != c.save.Length {
			clear(c.password)
			return c, errWire
		}
	}
	return c, nil
}

func (s *session) handle(ctx context.Context, c command, w io.Writer) error {
	defer clear(c.Data)
	defer clear(c.password)
	if c.ID <= s.lastID {
		return errWire
	}
	s.lastID = c.ID
	send := func(op string, data any) error { return (response{c.ID, op, data}).send(w) }
	ok := func() error { return send("ok", struct{}{}) }
	if s.hello.Protocol == "" {
		if c.Op != "hello" || !c.parse(&s.hello) || s.hello.Protocol != protocol ||
			!display(s.hello.Selector, 512) || strings.TrimSpace(s.hello.Selector) == "" ||
			!display(s.hello.Version, 128) || s.hello.Version == "" {
			return errWire
		}
		return send("ready", map[string]string{"protocol": protocol, "helper": helperVersion, "sdk": sdkVersion})
	}
	if !s.connected {
		if c.Op != "connect" || !c.parse(&struct{}{}) {
			return errWire
		}
		if f := s.backend.connect(ctx, s.hello.Selector, s.hello.Version); f != "" {
			return f
		}
		s.connected = true
		s.hello.Selector = ""
		return ok()
	}
	switch c.Op {
	case "dismiss", "forget", "load":
		if !c.parse(&struct{}{}) {
			return errWire
		}
		if c.Op == "load" {
			return s.load(ctx, s.backend, send)
		}
		s.catalog = catalog{}
		return ok()
	case "match", "search":
		var p page
		var f fault
		if c.Op == "match" {
			var a struct {
				Destination destination `json:"destination"`
				Cursor      uint64      `json:"cursor"`
			}
			if !c.parse(&a) || !a.Destination.valid() {
				return errWire
			}
			p, f = s.find(&a.Destination, "", a.Cursor)
		} else {
			var a struct {
				Query  string `json:"query"`
				Cursor uint64 `json:"cursor"`
			}
			if !c.parse(&a) || !display(a.Query, 512) {
				return errWire
			}
			p, f = s.find(nil, a.Query, a.Cursor)
		}
		if f != "" {
			return f
		}
		return send("page", p)
	case "names":
		var a struct {
			Items []reference `json:"items"`
		}
		if !c.parse(&a) || len(a.Items) == 0 || len(a.Items) > 20 {
			return errWire
		}
		for _, ref := range a.Items {
			if s.lookup(ref) == nil {
				return stale
			}
		}
		names, f := s.backend.names(ctx, a.Items)
		if f != "" {
			return f
		}
		if len(names) != len(a.Items) {
			return unavailable
		}
		size := 256
		for i, n := range names {
			if n == nil {
				continue
			}
			if !display(*n, maxValue) {
				names[i] = nil
				continue
			}
			encoded, _ := json.Marshal(*n)
			if size+len(encoded) > maxControl {
				names[i] = nil
			} else {
				size += len(encoded)
			}
			clear(encoded)
		}
		return send("names", names)
	case "get":
		var g getRequest
		if !c.parse(&g) || !g.valid() {
			return errWire
		}
		vals, f := s.get(ctx, s.backend, g)
		if f != "" {
			return f
		}
		for i, v := range vals {
			if err := send("value", map[string]any{"role": g.Roles[i], "length": len(v)}); err != nil {
				return err
			}
			b := []byte(v)
			err := writeFrame(w, value, b)
			clear(b)
			if err != nil {
				return err
			}
		}
		return ok()
	case "save":
		ref, f := s.save(ctx, s.backend, c.save, c.password)
		if f != "" {
			return f
		}
		return send("saved", ref)
	}
	return errWire
}

type outcome struct{ keep, refresh bool }

func (s *session) execute(ctx context.Context, c command, w io.Writer) outcome {
	err := s.handle(ctx, c, w)
	if f, ok := err.(fault); ok {
		if (response{c.ID, "error", f}).send(w) != nil {
			return outcome{}
		}
		return outcome{keep: f != denied && f != locked && f != unknown && c.Op != "connect"}
	}
	if err != nil || c.Op == "forget" {
		return outcome{}
	}
	switch c.Op {
	case "connect", "load", "names", "get", "save":
		return outcome{keep: true, refresh: true}
	}
	return outcome{keep: true}
}

// Read EOF independently of calls that may block inside the SDK. Returning
// from main is the cancellation boundary for the entire account process.
func serve(in io.Reader, out io.Writer, b backend) {
	commands := make(chan command)
	closed := make(chan struct{})
	go func() {
		defer close(commands)
		defer close(closed)
		for {
			c, err := readCommand(in)
			if err != nil {
				return
			}
			commands <- c
		}
	}()
	s := session{backend: b}
	expiry := time.NewTimer(10 * time.Minute)
	defer expiry.Stop()
	for {
		select {
		case <-expiry.C:
			return
		case c, open := <-commands:
			if !open {
				return
			}
			ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
			done := make(chan outcome, 1)
			go func() { done <- s.execute(ctx, c, out) }()
			select {
			case <-ctx.Done():
				cancel()
				return
			case <-expiry.C:
				cancel()
				return
			case <-closed:
				cancel()
				return
			case result := <-done:
				cancel()
				if !result.keep {
					return
				}
				if result.refresh {
					expiry.Reset(10 * time.Minute)
				}
			}
		}
	}
}
