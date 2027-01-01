package langserver

import "sync"

// Session is the minimal contract a per-client connection exposes to
// handlers. Handlers use it to read/write per-session state (workspace,
// dataset, language-specific knobs) without seeing the WebSocket layer.
type Session interface {
	// ID is the client-supplied or server-generated client ID.
	ID() string
	// WorkspaceID returns the workspace this session is scoped to.
	WorkspaceID() string
	// Get returns a per-session value, or false when missing.
	Get(key string) (any, bool)
	// Set stores a per-session value.
	Set(key string, value any)
}

// BaseSession is a ready-to-use Session backed by a sync.Map. Wrap it in
// the controller's higher-level session struct (which adds a Send channel,
// upgrade ctx, etc).
type BaseSession struct {
	sessionID   string
	workspaceID string
	mu          sync.RWMutex
	values      map[string]any
}

// NewBaseSession constructs a BaseSession.
func NewBaseSession(id, workspaceID string) *BaseSession {
	return &BaseSession{
		sessionID:   id,
		workspaceID: workspaceID,
		values:      map[string]any{},
	}
}

// ID returns the session identifier.
func (s *BaseSession) ID() string { return s.sessionID }

// WorkspaceID returns the workspace ID.
func (s *BaseSession) WorkspaceID() string { return s.workspaceID }

// Get returns a per-session value.
func (s *BaseSession) Get(key string) (any, bool) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	v, ok := s.values[key]
	return v, ok
}

// Set stores a per-session value.
func (s *BaseSession) Set(key string, value any) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.values[key] = value
}
