package stdio

import (
	"bufio"
	"bytes"
	"strings"
	"testing"
)

// LSP frames every message with HTTP-style headers: a Content-Length in bytes,
// a blank line, then exactly that many bytes of JSON. Getting the length wrong
// desynchronises the stream permanently — the reader starts parsing the next
// message from the middle of this one and never recovers, which presents as an
// editor that simply stops responding.

func TestReadMessage_singleFrame(t *testing.T) {
	body := `{"jsonrpc":"2.0","id":1,"method":"initialize"}`
	raw := "Content-Length: " + itoa(len(body)) + "\r\n\r\n" + body

	got, err := ReadMessage(bufio.NewReader(strings.NewReader(raw)))
	if err != nil {
		t.Fatalf("ReadMessage: %v", err)
	}
	if string(got) != body {
		t.Errorf("got %q, want %q", got, body)
	}
}

func TestReadMessage_consecutiveFramesStayAligned(t *testing.T) {
	a := `{"id":1}`
	b := `{"id":2}`
	raw := "Content-Length: " + itoa(len(a)) + "\r\n\r\n" + a +
		"Content-Length: " + itoa(len(b)) + "\r\n\r\n" + b

	r := bufio.NewReader(strings.NewReader(raw))

	first, err := ReadMessage(r)
	if err != nil {
		t.Fatalf("first: %v", err)
	}
	second, err := ReadMessage(r)
	if err != nil {
		t.Fatalf("second: %v", err)
	}
	if string(first) != a || string(second) != b {
		t.Errorf("frames misaligned: got %q then %q", first, second)
	}
}

// A body containing multi-byte characters is the case where a length counted
// in runes rather than bytes silently truncates.
func TestReadMessage_lengthIsBytesNotRunes(t *testing.T) {
	body := `{"text":"héllo 🌍"}`
	raw := "Content-Length: " + itoa(len(body)) + "\r\n\r\n" + body

	got, err := ReadMessage(bufio.NewReader(strings.NewReader(raw)))
	if err != nil {
		t.Fatalf("ReadMessage: %v", err)
	}
	if string(got) != body {
		t.Errorf("multi-byte body was truncated:\n got %q\nwant %q", got, body)
	}
}

func TestReadMessage_toleratesExtraHeaders(t *testing.T) {
	body := `{"id":1}`
	raw := "Content-Type: application/vscode-jsonrpc; charset=utf-8\r\n" +
		"Content-Length: " + itoa(len(body)) + "\r\n\r\n" + body

	got, err := ReadMessage(bufio.NewReader(strings.NewReader(raw)))
	if err != nil {
		t.Fatalf("ReadMessage: %v", err)
	}
	if string(got) != body {
		t.Errorf("got %q, want %q", got, body)
	}
}

func TestReadMessage_missingContentLengthIsAnError(t *testing.T) {
	raw := "Content-Type: application/json\r\n\r\n{}"

	if _, err := ReadMessage(bufio.NewReader(strings.NewReader(raw))); err == nil {
		t.Error("a frame with no Content-Length must be rejected, not guessed at")
	}
}

func TestWriteMessage_framesWithByteLength(t *testing.T) {
	var buf bytes.Buffer
	body := []byte(`{"result":"héllo 🌍"}`)

	if err := WriteMessage(&buf, body); err != nil {
		t.Fatalf("WriteMessage: %v", err)
	}

	want := "Content-Length: " + itoa(len(body)) + "\r\n\r\n" + string(body)
	if buf.String() != want {
		t.Errorf("framing wrong:\n got %q\nwant %q", buf.String(), want)
	}
}

// Round-tripping is what actually matters: whatever we write, we must be able
// to read back, byte for byte.
func TestRoundTrip(t *testing.T) {
	bodies := []string{`{"a":1}`, `{"emoji":"👋🏽"}`, `{}`, `{"nested":{"deep":[1,2,3]}}`}

	var buf bytes.Buffer
	for _, b := range bodies {
		if err := WriteMessage(&buf, []byte(b)); err != nil {
			t.Fatalf("write %q: %v", b, err)
		}
	}

	r := bufio.NewReader(&buf)
	for _, want := range bodies {
		got, err := ReadMessage(r)
		if err != nil {
			t.Fatalf("read back %q: %v", want, err)
		}
		if string(got) != want {
			t.Errorf("round trip: got %q, want %q", got, want)
		}
	}
}

func itoa(n int) string {
	if n == 0 {
		return "0"
	}
	var d []byte
	for n > 0 {
		d = append([]byte{byte('0' + n%10)}, d...)
		n /= 10
	}
	return string(d)
}
