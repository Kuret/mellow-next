package main

import (
	"net/netip"
	"net/url"
	"strconv"
	"strings"
	"unicode"
	"unicode/utf8"

	"golang.org/x/net/idna"
	"golang.org/x/net/publicsuffix"
)

const (
	anywhere = "anywhere"
	exact    = "exact"
	never    = "never"
)

type destination struct {
	Origin string `json:"origin"`
	Domain string `json:"domain"`
}
type site struct {
	Origin   string `json:"origin"`
	Behavior string `json:"behavior"`
	domain   string
}

func validID(s string) bool {
	if len(s) == 0 || len(s) > 128 {
		return false
	}
	for _, b := range []byte(s) {
		if !(b >= 'a' && b <= 'z' || b >= 'A' && b <= 'Z' || b >= '0' && b <= '9' || b == '_' || b == '-') {
			return false
		}
	}
	return true
}

func display(s string, limit int) bool {
	return len(s) <= limit && utf8.ValidString(s) && strings.IndexFunc(s, func(r rune) bool {
		return unicode.IsControl(r) || r >= 0x202a && r <= 0x202e || r >= 0x2066 && r <= 0x2069
	}) < 0
}

func parseSite(raw string) (destination, bool) {
	var d destination
	if !display(raw, 8192) || strings.IndexFunc(raw, unicode.IsSpace) >= 0 {
		return d, false
	}
	// SDK websites may contain a bare domain.
	if !strings.Contains(raw, "://") {
		raw = "https://" + raw
	}
	_, tail, _ := strings.Cut(raw, "://")
	if i := strings.IndexAny(tail, "/?#"); i >= 0 {
		tail = tail[:i]
	}
	if strings.ContainsAny(tail, "@%\\") || strings.HasSuffix(tail, ":") {
		return d, false
	}
	u, err := url.Parse(raw)
	if err != nil || u.Scheme != "https" || u.User != nil || u.Hostname() == "" {
		return d, false
	}
	host := u.Hostname()
	addr, addrErr := netip.ParseAddr(host)
	// Brackets delimit an IPv6 literal. net/url also accepts a bracketed
	// domain or IPv4 address, which browsers do not treat as that origin.
	if strings.HasPrefix(u.Host, "[") != addr.Is6() {
		return d, false
	}
	if addrErr == nil {
		host = addr.String()
		if addr.Is6() {
			host = "[" + host + "]"
		}
	} else {
		host, err = idna.Lookup.ToASCII(host)
		if err != nil || host == "" || len(host) > 253 || strings.Contains(host, "..") || strings.HasPrefix(host, ".") || strings.HasSuffix(host, ".") {
			return d, false
		}
		last := host[strings.LastIndexByte(host, '.')+1:]
		if _, err := strconv.ParseUint(last, 0, 64); err == nil || strings.Trim(last, "0123456789") == "" {
			return d, false
		}
		for _, label := range strings.Split(host, ".") {
			if len(label) > 63 {
				return d, false
			}
		}
		if !strings.HasSuffix(host, ".localhost") {
			d.Domain, _ = publicsuffix.EffectiveTLDPlusOne(host)
		}
	}
	if port := u.Port(); port != "" {
		p, err := strconv.ParseUint(port, 10, 16)
		if err != nil || p == 0 {
			return d, false
		}
		if p != 443 {
			host += ":" + strconv.Itoa(int(p))
		}
	}
	d.Origin = "https://" + host
	return d, true
}

func (d destination) valid() bool {
	parsed, ok := parseSite(d.Origin)
	return ok && parsed == d
}

func (d destination) matches(target destination, behavior string) bool {
	return (behavior == exact || behavior == anywhere) && (d.Origin == target.Origin ||
		behavior == anywhere && d.Domain != "" && d.Domain == target.Domain)
}

func permits(sites []site, target destination, once *string) bool {
	normal, chosen, blocked := false, false, false
	for _, s := range sites {
		if (destination{s.Origin, s.domain}).matches(target, s.Behavior) {
			normal = true
		}
		if s.Behavior != anywhere {
			blocked = true
		}
		if once != nil && s.Behavior == anywhere && s.Origin == *once {
			chosen = true
		}
	}
	if once == nil {
		return normal
	}
	return !normal && chosen && !blocked
}
