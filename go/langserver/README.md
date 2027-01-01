# langserver

A small, language-agnostic adapter for building language servers in Go.

It handles the parts every language server repeats — JSON-RPC framing,
sessions, LSP position mapping — and knows nothing about any particular
language. You supply functions; it supplies the protocol.

```go
handlers := map[string]langserver.Handler{
	"textDocument/completion": func(s langserver.Session, params json.RawMessage) (any, *langserver.RPCError) {
		// call your language's completion function
	},
}
```

## Packages

| Package | Purpose | Dependencies |
|---------|---------|--------------|
| `langserver` | JSON-RPC framing, sessions, handler dispatch | none |
| `langserver/lsp` | LSP positions and ranges | none |
| `langserver/stdio` | stdio binding — how editors launch a server | none |
| `langserver/ws` | WebSocket binding | `gorilla/websocket` |

The core packages are standard-library only, so a language module can depend on
them to ship an LSP binary without inheriting a WebSocket stack. That is
enforced by a test, not a convention.

## Positions

LSP addresses a position as a line plus a `character` counted in **UTF-16 code
units**. Go indexes strings by byte. For ASCII the two coincide, which is
precisely why the difference survives review: everything works until a document
contains an accent, a CJK character or an emoji.

```go
offset := lsp.OffsetFromPosition(src, lsp.Position{Line: 2, Character: 14})
pos    := lsp.PositionFromOffset(src, offset)
```

A rune above the Basic Multilingual Plane — most emoji — is one rune, up to
four bytes, and **two** code units. Counting runes is as wrong as counting
bytes; it just fails later. Out-of-range positions clamp rather than error,
because editors legitimately send positions against a document version the
server has not applied yet.

## License

Apache License 2.0 — see [LICENSE](LICENSE) and [NOTICE](NOTICE).
