//go:build fake && !desktop

package main

import (
	"bytes"
	"encoding/json"
	"os"
	"reflect"
	"strconv"
	"testing"
)

// Use the same transcript on both sides. Only snapshot nonces are random.
func TestRustTranscript(t *testing.T) {
	raw, err := os.ReadFile("testdata/contracts.jsonl")
	if err != nil {
		t.Fatal(err)
	}
	lines := bytes.Split(bytes.TrimSpace(raw), []byte("\n"))
	s := session{backend: new(fixture)}
	var snapshot string
	for i := 0; i < len(lines); {
		line := lines[i]
		i++
		if snapshot != "" {
			line = bytes.ReplaceAll(line, []byte(`"snapshot":7`), []byte(`"snapshot":`+snapshot))
		}
		buf := bytes.NewBuffer(packet(control, string(line)))
		if lines[i][0] == '"' {
			buf.Write(packet(value, string(bytes.Trim(lines[i], "\""))))
			i++
		}
		cmd, err := readCommand(buf)
		if err != nil {
			t.Fatalf("request at %d", i)
		}
		var out bytes.Buffer
		result := s.execute(t.Context(), cmd, &out)
		if result.keep != (cmd.Op != "forget") {
			t.Fatalf("exit at %d", i)
		}
		if cmd.Op == "load" {
			snapshot = strconv.FormatUint(s.snapshots["vault"].generation, 10)
		}
		for out.Len() > 0 {
			expected := lines[i]
			i++
			if expected[0] == '"' {
				b, err := readFrame(&out, value)
				if err != nil || !bytes.Equal(b, bytes.Trim(expected, "\"")) {
					t.Fatalf("value at %d", i)
				}
				continue
			}
			actual, err := readFrame(&out, control)
			if err != nil {
				t.Fatal(err)
			}
			if snapshot != "" && cmd.Op != "save" {
				actual = bytes.ReplaceAll(actual, []byte(`"snapshot":`+snapshot), []byte(`"snapshot":7`))
			}
			if cmd.Op == "save" {
				var a struct{ Data reference }
				if json.Unmarshal(actual, &a) != nil || a.Data.Snapshot == 0 {
					t.Fatal("missing save identity")
				}
				actual = bytes.ReplaceAll(actual, []byte(`"snapshot":`+strconv.FormatUint(a.Data.Snapshot, 10)), []byte(`"snapshot":9`))
			}
			var got, want any
			if json.Unmarshal(actual, &got) != nil || json.Unmarshal(expected, &want) != nil || !reflect.DeepEqual(got, want) {
				t.Fatalf("reply at %d", i)
			}
		}
	}
}
