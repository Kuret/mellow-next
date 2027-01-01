package main

import (
	"context"
	"strings"
	"unicode/utf8"
)

type login struct {
	overview
	version uint32
	fields  []field
}
type field struct {
	id, section, kind, value string
}
type getRequest struct {
	Item        reference   `json:"item"`
	Destination destination `json:"destination"`
	Roles       []string    `json:"roles"`
	Once        *string     `json:"fill_once"`
}
type saveRequest struct {
	Vault    string `json:"vault"`
	Origin   string `json:"origin"`
	Title    string `json:"title"`
	Username string `json:"username"`
	Role     string `json:"role"`
	Length   int    `json:"length"`
}

func (r *row) current(item login) bool {
	return item.activeLogin && item.version != 0 && item.id == r.Ref.Item && item.vault == r.Ref.Vault &&
		item.title == r.Title && item.updated.Equal(r.updated) && digest(item.websites) == r.websites
}

func (l login) resolve(role string) (field, bool) {
	var selected field
	for _, f := range l.fields {
		if role == "otp" && f.kind == "Totp" || role != "otp" && f.id == role {
			if selected.id != "" || !validID(f.id) || f.section != "" && (role != "otp" || !validID(f.section)) {
				return field{}, false
			}
			selected = f
		}
	}
	switch role {
	case "username":
		return selected, selected.kind == "Text" || selected.kind == "Email"
	case "password":
		return selected, selected.kind == "Concealed"
	case "otp":
		return selected, selected.kind == "Totp"
	}
	return field{}, false
}

func (g getRequest) valid() bool {
	if !g.Destination.valid() || len(g.Roles) < 1 || len(g.Roles) > 3 {
		return false
	}
	seen := map[string]bool{}
	for _, role := range g.Roles {
		if seen[role] || role != "username" && role != "password" && role != "otp" {
			return false
		}
		seen[role] = true
	}
	return true
}

func (c *catalog) invalidate(vault string) {
	delete(c.snapshots, vault)
	c.cursor = 0
}

func (c *catalog) get(ctx context.Context, b backend, g getRequest) ([]string, fault) {
	r := c.lookup(g.Item)
	if r == nil {
		return nil, stale
	}
	if !permits(r.Sites, g.Destination, g.Once) {
		return nil, invalid
	}
	item, f := b.read(ctx, g.Item)
	if f != "" {
		c.invalidate(g.Item.Vault)
		return nil, f
	}
	if !r.current(item) {
		c.invalidate(g.Item.Vault)
		return nil, stale
	}
	values := make([]string, len(g.Roles))
	for i, role := range g.Roles {
		selected, ok := item.resolve(role)
		if !ok {
			return nil, unavailable
		}
		v := selected.value
		if role == "otp" {
			// Resolve the generated code only, never the TOTP field's value.
			v, f = b.otp(ctx, g.Item, selected)
			if f != "" {
				return nil, f
			}
			again, f := b.read(ctx, g.Item)
			if f != "" {
				c.invalidate(g.Item.Vault)
				return nil, f
			}
			if !r.current(again) || again.version != item.version {
				c.invalidate(g.Item.Vault)
				return nil, stale
			}
			if len(v) < 6 || len(v) > 8 || strings.Trim(v, "0123456789") != "" {
				return nil, unavailable
			}
		}
		if len(v) == 0 || len(v) > maxValue || strings.IndexByte(v, 0) >= 0 || !utf8.ValidString(v) {
			return nil, unavailable
		}
		values[i] = v
	}
	return values, ""
}

func (c *catalog) save(ctx context.Context, b backend, q saveRequest, password []byte) (reference, fault) {
	var ref reference
	d, ok := parseSite(q.Origin)
	if !ok || d.Origin != q.Origin || !display(q.Title, 512) || strings.TrimSpace(q.Title) == "" || !display(q.Username, maxValue) {
		return ref, invalid
	}
	snap := c.snapshots[q.Vault]
	if snap == nil {
		return ref, stale
	}
	c.invalidate(q.Vault)
	vaults, f := b.vaults(ctx)
	if f != "" {
		return ref, f
	}
	for _, v := range vaults {
		if v.ID != q.Vault {
			continue
		}
		if v.Label != snap.info.Label || v.attributes != snap.info.attributes {
			return ref, stale
		}
		id, f := b.create(ctx, q, password)
		if f != "" || !validID(id) {
			return ref, unknown
		}
		return reference{v.ID, id, token()}, ""
	}
	return ref, stale
}
