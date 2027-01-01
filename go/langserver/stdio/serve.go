package stdio

import (
	"bufio"
	"errors"
	"io"
	"sync"

	"github.com/xraph/langs/go/langserver"
)

// Conn is a stdio-framed language server connection.
//
// Writes are serialised: an LSP server answers requests and pushes
// notifications — diagnostics, most often — and those can originate on
// different goroutines. Two frames interleaved on the wire would corrupt both.
type Conn struct {
	in  *bufio.Reader
	out io.Writer
	mu  sync.Mutex

	session langserver.Session
}

// NewConn builds a connection over the given streams. Editors supply a
// process's stdin and stdout; tests supply pipes.
func NewConn(in io.Reader, out io.Writer, session langserver.Session) *Conn {
	return &Conn{in: bufio.NewReader(in), out: out, session: session}
}

// Notify pushes a server-initiated message. Safe to call from any goroutine.
func (c *Conn) Notify(method string, params any) error {
	body, err := langserver.MarshalNotification(langserver.Notification{
		JSONRPC: "2.0",
		Method:  method,
		Params:  params,
	})
	if err != nil {
		return err
	}
	return c.write(body)
}

func (c *Conn) write(body []byte) error {
	c.mu.Lock()
	defer c.mu.Unlock()
	return WriteMessage(c.out, body)
}

// Serve reads frames until the input closes, dispatching each to methods.
//
// A clean EOF is a normal shutdown — the editor exited — and returns nil. Any
// other read error ends the loop, because a desynchronised stream cannot be
// recovered by trying again: every subsequent frame would be parsed from the
// wrong offset.
func (c *Conn) Serve(methods map[string]langserver.Handler) error {
	for {
		body, err := ReadMessage(c.in)
		if err != nil {
			if errors.Is(err, io.EOF) {
				return nil
			}
			return err
		}

		// A notification produces no response; HandleMessage returns nil for
		// those and there is nothing to write.
		if resp := langserver.HandleMessage(body, c.session, methods); resp != nil {
			if err := c.write(resp); err != nil {
				return err
			}
		}
	}
}
