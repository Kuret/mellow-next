package main

import (
	"bytes"
	"encoding/binary"
	"io"
	"testing"
	"testing/iotest"
)

func packet(kind byte, payload string) []byte {
	buf := binary.LittleEndian.AppendUint32(nil, uint32(1+len(payload)))
	return append(append(buf, kind), payload...)
}

func TestWire(t *testing.T) {
	var out bytes.Buffer
	if writeFrame(&out, control, []byte("hello")) != nil || !bytes.Equal(out.Bytes(), []byte{6, 0, 0, 0, 0, 'h', 'e', 'l', 'l', 'o'}) {
		t.Fatal("length or kind")
	}
	if b, err := readFrame(iotest.OneByteReader(&out), control); err != nil || string(b) != "hello" {
		t.Fatal("fragmented read")
	}
	for _, p := range [][]byte{{}, {0, 0, 0, 0}, {1, 0, 0, 0, 0}, {3, 0, 0, 0, 0, 1}, {255, 255, 255, 255}, packet(1, "x"), packet(0, "\xff")} {
		if _, err := readFrame(bytes.NewReader(p), control); err == nil {
			t.Fatal("accepted bad frame")
		}
	}
	for _, n := range []int{4097, maxControl + 1} {
		kind := value
		if n > maxControl {
			kind = control
		}
		if writeFrame(io.Discard, kind, make([]byte, n)) == nil {
			t.Fatal("accepted oversize")
		}
		header := binary.LittleEndian.AppendUint32(nil, uint32(n+1))
		if _, err := readFrame(bytes.NewReader(append(header, kind)), kind); err != errWire {
			t.Fatal("read oversize payload")
		}
	}
}

func TestStrictEnvelope(t *testing.T) {
	for _, p := range []string{
		`{"id":1,"id":2,"op":"connect","data":{}}`,
		`{"id":1,"OP":"connect","data":{}}`,
		`{"id":1,"op":"connect","data":{},"unknown":1}`,
		`{"id":1,"op":"connect","data":{}}{}`,
		`{"id":1,"op":"save","data":{"title":"a","title":"b"}}`,
		`{"id":1,"op":"hello","data":{"selector":"\ud800"}}`,
		`{"id":1,"op":"connect","data":null}`,
	} {
		if _, err := requestFrom(bytes.NewReader(packet(control, p))); err == nil {
			t.Fatal("accepted invalid request")
		}
	}
}
