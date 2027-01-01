package langserver

import "encoding/json"

func jsonMarshalImpl(v any) ([]byte, error) {
	return json.Marshal(v)
}

// MarshalNotification encodes a server-initiated message. Exported so
// transport packages can build outbound frames without duplicating the
// envelope.
func MarshalNotification(n Notification) ([]byte, error) {
	return jsonMarshalImpl(n)
}
