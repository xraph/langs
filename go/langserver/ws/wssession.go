package ws

import (
	"net/http"
	"sync"
	"time"

	"github.com/gorilla/websocket"
	"github.com/xraph/langs/go/langserver"
)

// Logger is the narrow logging surface this package needs. A nil Logger is
// fine — the session simply stays quiet.
//
// It is an interface rather than a concrete logger so that embedding a
// WebSocket language session does not drag a logging stack into a caller's
// dependency graph.
type Logger interface {
	Warn(msg string, err error)
}

// WSSession wraps BaseSession with the I/O plumbing every WebSocket-backed
// language server needs: a buffered Send channel for outbound bytes plus
// the read/write pumps. The pumps are package-private; controllers use
// `Run` to start them.
type WSSession struct {
	*langserver.BaseSession
	Send chan []byte
	conn *websocket.Conn

	closeOnce sync.Once
}

// NewWSSession builds a session ready to be passed to Run.
func NewWSSession(id, workspaceID string, conn *websocket.Conn, sendBuf int) *WSSession {
	if sendBuf <= 0 {
		sendBuf = 64
	}
	return &WSSession{
		BaseSession: langserver.NewBaseSession(id, workspaceID),
		Send:        make(chan []byte, sendBuf),
		conn:        conn,
	}
}

// Conn returns the underlying connection. Useful for ping/pong tuning.
func (s *WSSession) Conn() *websocket.Conn { return s.conn }

// Close releases the connection and channel, idempotent.
func (s *WSSession) Close() {
	s.closeOnce.Do(func() {
		_ = s.conn.Close()
		close(s.Send)
	})
}

// Notify pushes a server-initiated notification.
//
// Drops the message if the channel is full so a slow client can't stall
// the writer goroutine.
func (s *WSSession) Notify(method string, params any) {
	msg := langserver.Notification{JSONRPC: "2.0", Method: method, Params: params}
	b, err := langserver.MarshalNotification(msg)
	if err != nil {
		return
	}
	select {
	case s.Send <- b:
	default:
	}
}

// Run starts the read+write pumps and dispatches inbound messages through
// methods. Blocks until the connection closes.
func (s *WSSession) Run(methods map[string]langserver.Handler, logger Logger) {
	go s.writePump()
	s.readPump(methods, logger)
}

func (s *WSSession) readPump(methods map[string]langserver.Handler, logger Logger) {
	defer s.Close()
	s.conn.SetReadLimit(256 * 1024)
	for {
		_, msg, err := s.conn.ReadMessage()
		if err != nil {
			if websocket.IsUnexpectedCloseError(err, websocket.CloseGoingAway, websocket.CloseNormalClosure) {
				if logger != nil {
					logger.Warn("langserver: unexpected close", err)
				}
			}
			return
		}
		resp := langserver.HandleMessage(msg, s, methods)
		if resp == nil {
			continue
		}
		select {
		case s.Send <- resp:
		default:
			// Drop on full
		}
	}
}

func (s *WSSession) writePump() {
	ticker := time.NewTicker(30 * time.Second)
	defer ticker.Stop()
	for {
		select {
		case msg, ok := <-s.Send:
			if !ok {
				_ = s.conn.WriteMessage(websocket.CloseMessage, []byte{})
				return
			}
			if err := s.conn.WriteMessage(websocket.TextMessage, msg); err != nil {
				return
			}
		case <-ticker.C:
			if err := s.conn.WriteMessage(websocket.PingMessage, nil); err != nil {
				return
			}
		}
	}
}

// DefaultUpgrader is a forgiving upgrader suitable for in-app frontends.
// Production deployments should override CheckOrigin.
var DefaultUpgrader = websocket.Upgrader{
	ReadBufferSize:  4096,
	WriteBufferSize: 4096,
	CheckOrigin:     func(_ *http.Request) bool { return true },
}
