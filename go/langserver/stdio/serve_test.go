package stdio

import (
	"bufio"
	"bytes"
	"encoding/json"
	"io"
	"strings"
	"sync"
	"testing"

	"github.com/xraph/langs/go/langserver"
)

func frame(body string) string {
	var b bytes.Buffer
	_ = WriteMessage(&b, []byte(body))
	return b.String()
}

func TestServe_dispatchesAndAnswers(t *testing.T) {
	in := strings.NewReader(frame(`{"jsonrpc":"2.0","id":7,"method":"echo","params":{"v":42}}`))
	var out bytes.Buffer

	conn := NewConn(in, &out, langserver.NewBaseSession("s1", "ws1"))
	err := conn.Serve(map[string]langserver.Handler{
		"echo": func(_ langserver.Session, params json.RawMessage) (any, *langserver.RPCError) {
			var p struct {
				V int `json:"v"`
			}
			_ = json.Unmarshal(params, &p)
			return map[string]int{"got": p.V}, nil
		},
	})
	if err != nil {
		t.Fatalf("Serve: %v", err)
	}

	got, err := ReadMessage(bufio.NewReader(&out))
	if err != nil {
		t.Fatalf("reading the response: %v", err)
	}
	if !strings.Contains(string(got), `"got":42`) {
		t.Errorf("response did not carry the handler result: %s", got)
	}
	if !strings.Contains(string(got), `"id":7`) {
		t.Errorf("response lost the request id: %s", got)
	}
}

// A closed input is how an editor exits. That is a normal shutdown, not a
// failure, and a server that reports it as an error will look like it crashed
// in every editor log.
func TestServe_cleanEOFIsNotAnError(t *testing.T) {
	conn := NewConn(strings.NewReader(""), io.Discard, langserver.NewBaseSession("s", "w"))
	if err := conn.Serve(nil); err != nil {
		t.Errorf("EOF should be a clean shutdown, got %v", err)
	}
}

func TestServe_handlesConsecutiveRequests(t *testing.T) {
	in := strings.NewReader(
		frame(`{"jsonrpc":"2.0","id":1,"method":"ping"}`) +
			frame(`{"jsonrpc":"2.0","id":2,"method":"ping"}`))
	var out bytes.Buffer

	conn := NewConn(in, &out, langserver.NewBaseSession("s", "w"))
	if err := conn.Serve(map[string]langserver.Handler{
		"ping": func(langserver.Session, json.RawMessage) (any, *langserver.RPCError) {
			return "pong", nil
		},
	}); err != nil {
		t.Fatalf("Serve: %v", err)
	}

	r := bufio.NewReader(&out)
	for _, wantID := range []string{`"id":1`, `"id":2`} {
		msg, err := ReadMessage(r)
		if err != nil {
			t.Fatalf("reading %s: %v", wantID, err)
		}
		if !strings.Contains(string(msg), wantID) {
			t.Errorf("expected %s in %s", wantID, msg)
		}
	}
}

// Responses and notifications can be produced on different goroutines. If
// writes are not serialised the two frames interleave and both are corrupt —
// a failure that only shows under load, so it is worth asserting directly.
func TestConn_concurrentWritesStayFramed(t *testing.T) {
	var out bytes.Buffer
	conn := NewConn(strings.NewReader(""), &out, langserver.NewBaseSession("s", "w"))

	const n = 50
	var wg sync.WaitGroup
	for i := 0; i < n; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			_ = conn.Notify("textDocument/publishDiagnostics", map[string]any{
				"uri": "file:///x", "diagnostics": []any{},
			})
		}()
	}
	wg.Wait()

	r := bufio.NewReader(&out)
	for i := 0; i < n; i++ {
		msg, err := ReadMessage(r)
		if err != nil {
			t.Fatalf("frame %d is unreadable — writes interleaved: %v", i, err)
		}
		var probe map[string]any
		if err := json.Unmarshal(msg, &probe); err != nil {
			t.Fatalf("frame %d is not valid JSON — writes interleaved: %v", i, err)
		}
	}
}
