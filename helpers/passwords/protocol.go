package main

import (
	"bytes"
	"encoding/binary"
	"encoding/json"
	"errors"
	"io"
	"strings"
	"unicode/utf8"
)

const (
	protocol           = "MellowNext-Passwords-v1"
	helperVersion      = "1"
	sdkVersion         = "v0.5.0"
	control       byte = 0
	value         byte = 1
	maxControl         = 256 << 10
	maxValue           = 4096
)

var errWire = errors.New("protocol")

func validSize(kind byte, n uint32) bool {
	return n > 1 && (kind == control && n <= 1+maxControl || kind == value && n <= 1+maxValue)
}

func readFrame(r io.Reader, kind byte) ([]byte, error) {
	var h [5]byte
	if _, err := io.ReadFull(r, h[:]); err != nil {
		return nil, err
	}
	n := binary.LittleEndian.Uint32(h[:4])
	if h[4] != kind || !validSize(kind, n) {
		return nil, errWire
	}
	b := make([]byte, n-1)
	if _, err := io.ReadFull(r, b); err != nil || !utf8.Valid(b) || bytes.IndexByte(b, 0) >= 0 {
		clear(b)
		return nil, errWire
	}
	return b, nil
}

func writeFrame(w io.Writer, kind byte, b []byte) error {
	if len(b) > maxControl || !validSize(kind, uint32(len(b)+1)) || !utf8.Valid(b) || bytes.IndexByte(b, 0) >= 0 {
		return errWire
	}
	var h [5]byte
	binary.LittleEndian.PutUint32(h[:4], uint32(len(b)+1))
	h[4] = kind
	if n, err := w.Write(h[:]); err != nil || n != len(h) {
		return io.ErrShortWrite
	}
	if n, err := w.Write(b); err != nil || n != len(b) {
		return io.ErrShortWrite
	}
	return nil
}

// encoding/json otherwise folds field case, silently replaces lone UTF-16
// surrogates, and accepts a later property overriding an earlier one.
func checkJSON(d *json.Decoder, depth int, nullable bool) error {
	if depth > 8 {
		return errWire
	}
	tok, err := d.Token()
	if err != nil || tok == nil && !nullable {
		return errWire
	}
	switch tok {
	case json.Delim('{'):
		seen := map[string]bool{}
		for d.More() {
			key, err := d.Token()
			k, ok := key.(string)
			if err != nil || !ok || seen[k] || strings.Trim(k, "abcdefghijklmnopqrstuvwxyz_") != "" {
				return errWire
			}
			seen[k] = true
			if checkJSON(d, depth+1, k == "domain" || k == "fill_once") != nil {
				return errWire
			}
		}
		_, err = d.Token()
	case json.Delim('['):
		for d.More() {
			if checkJSON(d, depth+1, false) != nil {
				return errWire
			}
		}
		_, err = d.Token()
	default:
		if s, ok := tok.(string); ok && strings.ContainsRune(s, utf8.RuneError) {
			return errWire
		}
	}
	return err
}

type request struct {
	ID   uint64          `json:"id"`
	Op   string          `json:"op"`
	Data json.RawMessage `json:"data"`
}

func decode(b []byte, target any) error {
	d := json.NewDecoder(bytes.NewReader(b))
	d.DisallowUnknownFields()
	if d.Decode(target) != nil {
		return errWire
	}
	return nil
}

func requestFrom(r io.Reader) (request, error) {
	var q request
	raw, err := readFrame(r, control)
	if err != nil {
		return q, err
	}
	defer clear(raw)
	d := json.NewDecoder(bytes.NewReader(raw))
	d.UseNumber()
	if checkJSON(d, 0, false) != nil {
		return q, errWire
	}
	if _, err := d.Token(); err != io.EOF || decode(raw, &q) != nil || len(q.Data) == 0 || q.Data[0] != '{' || q.ID == 0 || q.Op == "" {
		return q, errWire
	}
	return q, nil
}

type response struct {
	ID   uint64 `json:"id"`
	Op   string `json:"op"`
	Data any    `json:"data"`
}

func (r response) send(w io.Writer) error {
	b, err := json.Marshal(r)
	if err != nil {
		return errWire
	}
	defer clear(b)
	return writeFrame(w, control, b)
}
