// Package stdio binds a language server to standard input and output, which is
// how an editor launches one.
//
// The wire format is LSP's base protocol: HTTP-style headers, a blank line,
// then exactly Content-Length bytes of JSON. The length is in **bytes**, not
// characters — a body containing an emoji is longer than it looks — and
// getting it wrong desynchronises the stream permanently rather than failing.
// The reader starts parsing the next message from the middle of this one and
// never recovers, which an editor experiences as a server that simply stopped
// responding.
package stdio

import (
	"bufio"
	"errors"
	"fmt"
	"io"
	"strconv"
	"strings"
)

// ErrNoContentLength is returned for a frame whose headers omit the length.
// It is an error rather than a guess: reading "until it looks like JSON ends"
// is how a stream gets out of sync.
var ErrNoContentLength = errors.New("stdio: frame has no Content-Length header")

// ReadMessage reads one framed message and returns its body.
//
// Headers other than Content-Length are accepted and ignored; editors commonly
// send Content-Type, and rejecting it would be pointlessly strict.
func ReadMessage(r *bufio.Reader) ([]byte, error) {
	length := -1

	for {
		line, err := r.ReadString('\n')
		if err != nil {
			return nil, err
		}
		line = strings.TrimRight(line, "\r\n")

		// A blank line ends the headers.
		if line == "" {
			break
		}

		name, value, found := strings.Cut(line, ":")
		if !found {
			continue
		}
		if !strings.EqualFold(strings.TrimSpace(name), "Content-Length") {
			continue
		}
		n, err := strconv.Atoi(strings.TrimSpace(value))
		if err != nil {
			return nil, fmt.Errorf("stdio: bad Content-Length %q: %w", value, err)
		}
		length = n
	}

	if length < 0 {
		return nil, ErrNoContentLength
	}

	body := make([]byte, length)
	if _, err := io.ReadFull(r, body); err != nil {
		return nil, fmt.Errorf("stdio: short read on a %d-byte body: %w", length, err)
	}
	return body, nil
}

// WriteMessage writes one framed message.
func WriteMessage(w io.Writer, body []byte) error {
	if _, err := fmt.Fprintf(w, "Content-Length: %d\r\n\r\n", len(body)); err != nil {
		return err
	}
	_, err := w.Write(body)
	return err
}
