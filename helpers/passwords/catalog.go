package main

import (
	"context"
	"crypto/rand"
	"crypto/sha256"
	"encoding/binary"
	"encoding/json"
	"slices"
	"sort"
	"strings"
	"time"
)

type fault string

const (
	invalid     fault = "invalid"
	unavailable fault = "unavailable"
	denied      fault = "denied"
	locked      fault = "locked"
	stale       fault = "stale"
	unknown     fault = "unknown_outcome"
)

func (f fault) Error() string { return string(f) }

type backend interface {
	connect(context.Context, string, string) fault
	vaults(context.Context) ([]vaultInfo, fault)
	list(context.Context, string) ([]overview, fault)
	names(context.Context, []reference) ([]*string, fault)
	read(context.Context, reference) (login, fault)
	otp(context.Context, reference, field) (string, fault)
	create(context.Context, saveRequest, []byte) (string, fault)
}

type vault struct {
	ID    string `json:"id"`
	Label string `json:"label"`
}
type vaultInfo struct {
	vault
	content, attributes uint32
}
type reference struct {
	Vault    string `json:"vault"`
	Item     string `json:"item"`
	Snapshot uint64 `json:"snapshot"`
}
type candidate struct {
	Ref   reference `json:"reference"`
	Title string    `json:"title"`
	Label string    `json:"vault_label"`
	Sites []site    `json:"sites"`
}
type website struct{ URL, Behavior string }
type overview struct {
	vault, id, title string
	updated          time.Time
	websites         []website
	activeLogin      bool
}
type row struct {
	candidate
	updated  time.Time
	websites [32]byte
}
type snapshot struct {
	info        vaultInfo
	generation  uint64
	items       map[string]*row
	size, sites int
	partial     bool
}

type catalog struct {
	snapshots map[string]*snapshot
	cursor    uint64
	offset    int
	query     [32]byte
}

func token() uint64 {
	var b [8]byte
	rand.Read(b[:])
	return binary.LittleEndian.Uint64(b[:]) | 1
}

func digest(data any) [32]byte {
	b, _ := json.Marshal(data)
	defer clear(b)
	return sha256.Sum256(b)
}

func (s *snapshot) add(o overview) {
	if !o.activeLogin || len(o.websites) == 0 {
		return
	}
	if len(o.websites) > 32 || !validID(o.id) || s.info.ID != o.vault || o.updated.IsZero() || !display(o.title, 512) {
		s.partial = true
		return
	}
	ref := reference{o.vault, o.id, s.generation}
	r := &row{candidate: candidate{Ref: ref, Title: o.title, Label: s.info.Label}, updated: o.updated}
	size := 256 + len(o.title) + len(o.id)
	missingRestriction := false
	for _, w := range o.websites {
		behavior := w.Behavior
		if behavior != anywhere && behavior != exact {
			behavior = never
		}
		d, ok := parseSite(w.URL)
		if !ok {
			missingRestriction = missingRestriction || behavior == never
			continue
		}
		size += 96 + len(d.Origin) + len(d.Domain)
		r.Sites = append(r.Sites, site{d.Origin, behavior, d.Domain})
	}
	if len(r.Sites) == 0 {
		return
	}
	// An unparseable Never entry must not silently enable a manual override.
	if missingRestriction {
		if len(r.Sites) == 32 {
			s.partial = true
			return
		}
		r.Sites = append(r.Sites, site{Origin: r.Sites[0].Origin, Behavior: never})
		size += 640
	}
	if s.size+size > maxBytes || s.sites+len(r.Sites) > maxSites {
		s.partial = true
		return
	}
	if _, exists := s.items[o.id]; exists {
		s.items[o.id] = nil
		s.partial = true
		return
	}
	r.websites = digest(o.websites)
	s.items[o.id] = r
	s.size += size
	s.sites += len(r.Sites)
}

const (
	maxBytes  = 16 << 20
	maxSites  = 100000
	maxVaults = 1024
)

type vaultChunk struct {
	Vault    vault  `json:"vault"`
	Snapshot uint64 `json:"snapshot"`
	Sites    []site `json:"sites"`
	More     bool   `json:"more"`
}

func (s *snapshot) publish(send func(string, any) error) error {
	chunk := vaultChunk{s.info.vault, s.generation, make([]site, 0, 256), true}
	for _, r := range s.items {
		if r == nil {
			continue
		}
		for _, v := range r.Sites {
			if len(chunk.Sites) == 256 {
				if err := send("vault", chunk); err != nil {
					return err
				}
				chunk.Sites = chunk.Sites[:0]
			}
			chunk.Sites = append(chunk.Sites, v)
		}
	}
	chunk.More = false
	return send("vault", chunk)
}

func (c *catalog) load(ctx context.Context, b backend, send func(string, any) error) error {
	previous := c.snapshots
	*c = catalog{snapshots: map[string]*snapshot{}}
	vaults, f := b.vaults(ctx)
	if f != "" {
		return f
	}
	partial := len(vaults) > maxVaults
	size, count := 0, 0
	for _, v := range vaults[:min(len(vaults), maxVaults)] {
		if !validID(v.ID) || !display(v.Label, 512) || c.snapshots[v.ID] != nil {
			partial = true
			continue
		}
		s := previous[v.ID]
		if s == nil || s.info != v || s.partial {
			items, f := b.list(ctx, v.ID)
			if f == denied || f == locked {
				return f
			}
			if f != "" {
				partial = true
				continue
			}
			s = &snapshot{info: v, generation: token(), items: map[string]*row{}}
			for _, o := range items {
				s.add(o)
			}
		}
		if size+s.size > maxBytes || count+s.sites > maxSites {
			partial = true
			continue
		}
		size += s.size
		count += s.sites
		partial = partial || s.partial
		c.snapshots[v.ID] = s
		if err := s.publish(send); err != nil {
			return err
		}
	}
	return send("complete", map[string]bool{"partial": partial})
}

func (c *catalog) lookup(ref reference) *row {
	s := c.snapshots[ref.Vault]
	if s == nil || s.generation != ref.Snapshot {
		return nil
	}
	return s.items[ref.Item]
}

type page struct {
	Items []candidate `json:"items"`
	Next  *uint64     `json:"next"`
}

func (c *catalog) find(dest *destination, query string, cursor uint64) (page, fault) {
	p := page{Items: []candidate{}}
	key := digest([]any{dest, query})
	start := 0
	if cursor != 0 {
		if cursor != c.cursor || key != c.query {
			return p, stale
		}
		start = c.offset
	}
	c.cursor = 0
	var rows []*row
	q := strings.ToLower(query)
	for _, s := range c.snapshots {
		for _, r := range s.items {
			if r == nil {
				continue
			}
			if dest != nil {
				if !permits(r.Sites, *dest, nil) {
					continue
				}
			} else if !strings.Contains(strings.ToLower(r.Title), q) && !slices.ContainsFunc(r.Sites, func(v site) bool { return v.Behavior != never && strings.Contains(v.Origin, q) }) {
				continue
			}
			if !slices.ContainsFunc(r.Sites, func(v site) bool { return v.Behavior != never }) {
				continue
			}
			rows = append(rows, r)
		}
	}
	if start > len(rows) {
		return p, stale
	}
	isExact := func(r *row) bool {
		return dest != nil && slices.ContainsFunc(r.Sites, func(s site) bool { return s.Behavior != never && s.Origin == dest.Origin })
	}
	sort.Slice(rows, func(i, j int) bool {
		a, b := rows[i], rows[j]
		if x, y := isExact(a), isExact(b); x != y {
			return x
		}
		if a.Title != b.Title {
			return a.Title < b.Title
		}
		if a.Ref.Vault != b.Ref.Vault {
			return a.Ref.Vault < b.Ref.Vault
		}
		return a.Ref.Item < b.Ref.Item
	})
	size := 256
	for i, r := range rows[start:] {
		encoded, _ := json.Marshal(r.candidate)
		size += len(encoded) + 1
		if i == 50 || size > maxControl {
			c.cursor, c.query, c.offset = token(), key, start+i
			next := c.cursor
			p.Next = &next
			break
		}
		p.Items = append(p.Items, r.candidate)
	}
	return p, ""
}
