package langserver

import (
	"encoding/json"
	"testing"
)

type fakeSession struct {
	id, ws string
	values map[string]any
}

func (f *fakeSession) ID() string               { return f.id }
func (f *fakeSession) WorkspaceID() string      { return f.ws }
func (f *fakeSession) Get(k string) (any, bool) { v, ok := f.values[k]; return v, ok }
func (f *fakeSession) Set(k string, v any)      { f.values[k] = v }

func TestHandleMessage_unknownMethodReturnsError(t *testing.T) {
	raw := []byte(`{"jsonrpc":"2.0","id":1,"method":"nope","params":{}}`)
	resp := HandleMessage(raw, &fakeSession{}, map[string]Handler{})
	var r Response
	if err := json.Unmarshal(resp, &r); err != nil {
		t.Fatalf("unmarshal: %v", err)
	}
	if r.Error == nil || r.Error.Code != ErrCodeMethodNotFound {
		t.Fatalf("expected method-not-found, got %+v", r.Error)
	}
}

func TestHandleMessage_dispatchesToHandler(t *testing.T) {
	raw := []byte(`{"jsonrpc":"2.0","id":1,"method":"echo","params":{"x":42}}`)
	called := false
	methods := map[string]Handler{
		"echo": func(_ Session, p json.RawMessage) (any, *RPCError) {
			called = true
			return string(p), nil
		},
	}
	resp := HandleMessage(raw, &fakeSession{}, methods)
	if !called {
		t.Fatalf("handler not called")
	}
	var r Response
	_ = json.Unmarshal(resp, &r)
	if r.Error != nil {
		t.Fatalf("unexpected error: %+v", r.Error)
	}
}

func TestHandleMessage_invalidJSON(t *testing.T) {
	resp := HandleMessage([]byte(`{not json`), &fakeSession{}, map[string]Handler{})
	var r Response
	_ = json.Unmarshal(resp, &r)
	if r.Error == nil || r.Error.Code != ErrCodeParse {
		t.Fatalf("expected parse error, got %+v", r.Error)
	}
}

func TestHandleMessage_handlerError(t *testing.T) {
	raw := []byte(`{"jsonrpc":"2.0","id":1,"method":"boom","params":{}}`)
	methods := map[string]Handler{
		"boom": func(_ Session, _ json.RawMessage) (any, *RPCError) {
			return nil, &RPCError{Code: ErrCodeInvalidParams, Message: "bad"}
		},
	}
	resp := HandleMessage(raw, &fakeSession{}, methods)
	var r Response
	_ = json.Unmarshal(resp, &r)
	if r.Error == nil || r.Error.Code != ErrCodeInvalidParams {
		t.Fatalf("expected invalid-params, got %+v", r.Error)
	}
}

func TestBaseSession_storesValues(t *testing.T) {
	s := NewBaseSession("c1", "ws1")
	s.Set("x", 42)
	v, ok := s.Get("x")
	if !ok || v != 42 {
		t.Fatalf("base session lost the value: %v ok=%v", v, ok)
	}
}
