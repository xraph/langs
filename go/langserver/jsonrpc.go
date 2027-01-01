// Package langserver carries shared JSON-RPC 2.0 + WebSocket primitives so
// extensions can build language-server endpoints without each one
// reimplementing the message envelope, session bookkeeping, and dispatch.
//
// The query and pipeline extensions both expose pipe/stage DSLs that
// benefit from completion + validation + hover; this package gives them
// the same baseline that formula's LS established.
package langserver

import "encoding/json"

// Request is an incoming JSON-RPC 2.0 request from the client.
type Request struct {
	JSONRPC string          `json:"jsonrpc"`
	ID      json.RawMessage `json:"id"`
	Method  string          `json:"method"`
	Params  json.RawMessage `json:"params"`
}

// Response is an outgoing JSON-RPC 2.0 response.
type Response struct {
	JSONRPC string          `json:"jsonrpc"`
	ID      json.RawMessage `json:"id"`
	Result  any             `json:"result,omitempty"`
	Error   *RPCError       `json:"error,omitempty"`
}

// Notification is a server-initiated JSON-RPC 2.0 notification (no ID).
type Notification struct {
	JSONRPC string `json:"jsonrpc"`
	Method  string `json:"method"`
	Params  any    `json:"params"`
}

// RPCError carries error info for a JSON-RPC response.
type RPCError struct {
	Code    int    `json:"code"`
	Message string `json:"message"`
	Data    any    `json:"data,omitempty"`
}

// Standard JSON-RPC error codes.
const (
	ErrCodeParse          = -32700
	ErrCodeInvalidReq     = -32600
	ErrCodeMethodNotFound = -32601
	ErrCodeInvalidParams  = -32602
	ErrCodeInternal       = -32603
)

// Handler runs one method. Implementations decode params from raw JSON,
// produce a result value (anything JSON-serialisable), and return either
// a result or an RPCError. Returning both is invalid.
type Handler func(session Session, params json.RawMessage) (any, *RPCError)

// HandleMessage parses one inbound message, routes to a handler, and
// returns the response bytes. Notifications (no ID) return nil.
//
// Callers wire methods by passing a `methods` map. Unknown methods get a
// MethodNotFound error response.
func HandleMessage(raw []byte, session Session, methods map[string]Handler) []byte {
	var req Request
	if err := json.Unmarshal(raw, &req); err != nil {
		return marshalResponse(Response{
			JSONRPC: "2.0",
			Error:   &RPCError{Code: ErrCodeParse, Message: "parse error"},
		})
	}
	if req.JSONRPC != "2.0" {
		return marshalResponse(Response{
			JSONRPC: "2.0",
			ID:      req.ID,
			Error:   &RPCError{Code: ErrCodeInvalidReq, Message: "invalid jsonrpc version"},
		})
	}
	h, ok := methods[req.Method]
	if !ok {
		return marshalResponse(Response{
			JSONRPC: "2.0",
			ID:      req.ID,
			Error:   &RPCError{Code: ErrCodeMethodNotFound, Message: "method not found: " + req.Method},
		})
	}
	result, rpcErr := h(session, req.Params)
	resp := Response{JSONRPC: "2.0", ID: req.ID}
	if rpcErr != nil {
		resp.Error = rpcErr
	} else {
		resp.Result = result
	}
	return marshalResponse(resp)
}

func marshalResponse(r Response) []byte {
	b, err := json.Marshal(r)
	if err != nil {
		return []byte(`{"jsonrpc":"2.0","error":{"code":-32603,"message":"marshal error"}}`)
	}
	return b
}
