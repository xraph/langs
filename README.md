# xraph/langs

DTL (Data Transformation Language), DQL (Data Query Language), and `langserver` in Rust and Go, together with the shared language specifications in [`spec/`](spec/). Every crate and Go module works on its own without any database.

[![Rust CI](https://github.com/xraph/langs/actions/workflows/ci.yml/badge.svg)](https://github.com/xraph/langs/actions/workflows/ci.yml)
[![Go CI](https://github.com/xraph/langs/actions/workflows/go.yml/badge.svg)](https://github.com/xraph/langs/actions/workflows/go.yml)
[![Rust 1.101.0](https://img.shields.io/badge/Rust-1.101.0-dea584?logo=rust&logoColor=white)](Cargo.toml)
[![Go 1.26](https://img.shields.io/badge/Go-1.26-00add8?logo=go&logoColor=white)](go/go.work)
[![License](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](LICENSE)

[Specifications](#specifications) · [Support matrix](#what-each-implementation-supports) · [Repository layout](#repository-layout) · [Quick start](#quick-start) · [Check your work](#check-your-work) · [Releases](#releases)

## Specifications

| Resource | Description |
|---|---|
| [`spec/dtl.md`](spec/dtl.md) | Canonical DTL specification |
| [`spec/dql.md`](spec/dql.md) | Canonical DQL specification |
| [`spec/access.md`](spec/access.md) | Access-control expression rules built on DTL |
| [`spec/dql-operators.md`](spec/dql-operators.md) | Generated Go DQL pipe operator reference (40 operators) |
| [`spec/dtl-go.md`](spec/dtl-go.md) | Go DTL language specification |
| [`spec/cases/dtl/`](spec/cases/dtl/) | 15 DTL JSON conformance case files |
| [`spec/cases/dql/`](spec/cases/dql/) | 60 DQL JSON conformance case files |
| [`spec/cases/access/`](spec/cases/access/) | 3 access-rule JSON conformance case files |
| [`spec/tools/`](spec/tools/) | Offline case validator (`check_cases.py`) and exporter (`export_cases.py`) |

## Repository layout

| Folder | What it is |
|---|---|
| [`crates/dtl-lang`](crates/dtl-lang) | DTL, the expression language (Rust) |
| [`crates/dql-lang`](crates/dql-lang) | DQL and the query plan (Rust) |
| [`crates/dql-run`](crates/dql-run) | Runs a query plan over any data source (Rust) |
| [`crates/dql-sql`](crates/dql-sql) | Turns a query plan into SQL (Rust) |
| [`crates/dql-lsp`](crates/dql-lsp) | Editor support for DTL and DQL (Rust) |
| [`tools/rules`](tools/rules) | Checks the rules in [`rules.conf`](rules.conf) |
| [`go/dtl`](go/dtl) | Go module for DTL (and [`go/dtl/cmd/dtl-lsp`](go/dtl/cmd/dtl-lsp)) |
| [`go/dql`](go/dql) | Go module for DQL (and [`go/dql/cmd/dql-lsp`](go/dql/cmd/dql-lsp)) |
| [`go/langserver`](go/langserver) | Go adapter for language servers |
| [`spec`](spec) | DTL, DQL and access specs, test cases and tools |

## What each implementation supports

This table shows what works in each folder today.

### DTL

| Feature | Rust ([`crates/dtl-lang`](crates/dtl-lang)) | Go ([`go/dtl`](go/dtl)) |
|---|---|---|
| Lexer and parser (standalone expressions and function files) | Yes (`parse_expr`, `parse_expr_with_bools`, `parse_file`) | Yes (`lexer`, `parser`, `ast`) |
| Static type and schema checking | Yes (`check_standalone`, `check_file`, `check_file_as`, `check_with_schema`) | Type checking only (`compiler`; no dataset schema checking) |
| Evaluator and runtime | Not yet | Yes (`executor`, `registry`, with depth and timeout limits) |
| Standard library | Signatures for checking (`builtins_sig`) | Yes (`stdlib`: collections, text, math, stats, datetime, casting, `path::`, `regex::`, `json::`, `encoding::`, `hash::`) |
| Host hooks and capabilities | Host function specs for checking (`HostFunctionSpec`) | Yes (`capability`, custom builtins in `registry`) |
| Editor / LSP support | Not yet ([`crates/dql-lsp`](crates/dql-lsp) is stubbed) | Yes ([`go/dtl/cmd/dtl-lsp`](go/dtl/cmd/dtl-lsp): diagnostics, completion, hover, signature help; [`go/dtl/syntaxes`](go/dtl/syntaxes)) |

### DQL

| Feature | Rust (`crates/dql-*`) | Go ([`go/dql`](go/dql)) |
|---|---|---|
| Document read and write (JSON and YAML) | Yes: JSON and YAML (`read_json`, `read_yaml`, `write_json`, `write_yaml`) | JSON read (`parser.Parse` on `json.RawMessage`) |
| Text syntax read and write | Yes (`read_text`, `write_text`) | Read (`pipe.ParseText`, `pipe.ParseTextLenient`); no writer |
| Classic mode and lowering | Yes ([`crates/dql-lang`](crates/dql-lang)) | Yes (`dsl`, `parser`, `planner`) |
| Pipe mode and operator catalogue | Yes: 49 canonical steps (`catalogue()`) | Yes: 40 operators (`pipe`, see [`spec/dql-operators.md`](spec/dql-operators.md)) |
| Plan validation and warnings | Yes: errors and warnings ([`crates/dql-lang`](crates/dql-lang)) | Errors only (`parser`, `pipe`, `planner`) |
| Schema and reference generation | Yes (`json_schema`, `step_reference_markdown`) | Yes (`pipe.Schema`, `pipe.Reference`, `pipe.ReferenceMDX`) |
| SQL generation | Not yet ([`crates/dql-sql`](crates/dql-sql) is stubbed) | Yes: parameterized PostgreSQL with tenant scoping (`sqlgen`, `scope`) |
| Execution (in-memory, streaming, sheets) | Not yet ([`crates/dql-run`](crates/dql-run) is stubbed) | Yes (`exec`, `processor`, `pipe`, `sheet`, `expand`) |
| Editor / LSP support | Not yet ([`crates/dql-lsp`](crates/dql-lsp) is stubbed) | Yes ([`go/dql/cmd/dql-lsp`](go/dql/cmd/dql-lsp): diagnostics, completion, hover; [`go/dql/syntaxes`](go/dql/syntaxes)) |

### Language server adapter

Go ships [`go/langserver`](go/langserver) with JSON-RPC framing, sessions and handler dispatch, `go/langserver/lsp` for UTF-16 positions and ranges, `go/langserver/stdio` (no third-party dependencies), and `go/langserver/ws` (WebSocket transport using `gorilla/websocket`). Rust editor support is planned in [`crates/dql-lsp`](crates/dql-lsp).

## Quick start

### Go modules

```sh
go get github.com/xraph/langs/go/dtl
go get github.com/xraph/langs/go/dql
go get github.com/xraph/langs/go/langserver
```

Run Go tests from the repository root:

```sh
go test -C go/dtl -race ./...
go test -C go/dql -race ./...
go test -C go/langserver -race ./...
```

### Spec checks

```sh
python3 -B -I spec/tools/check_cases.py --allow-missing-manifest
python3 -B -I spec/tools/tests/test_tools.py
```

### Rust workspace

```sh
./check.sh
```

## Check your work

```
./check.sh
```

It checks the format, runs clippy and the tests, then the rules, and measures how much of the code the tests reach. The last line says whether everything holds, and it names everything that wasn't checked. CI runs the same script. You need exactly the version of Rust that stands at the top of `check.sh`, with `clippy`, `rustfmt` and `llvm-tools`, and also `git` and `cargo-llvm-cov`. Without one of them it stops with an error. Nothing is downloaded.

To have your change checked as well, name the commit before it, and the level if you know it. If your change is one commit, that's:

```
RULES_BASE=HEAD~1 RULES_LEVEL=B ./check.sh
```

It looks at every commit since that one, one by one. On a branch of your own you can name the branch it goes into instead. Rebase onto it first, because merge commits aren't allowed. On `main` itself, `main` is today's commit. Then the last line says that no commit was compared.

- Only a commit whose subject begins with `tests:` may touch files that hold tests. It can add new ones as it likes, and it has to approve what it does to older ones.
- A commit that touches a protected file has to approve that. `rules.conf` says which files these are. How the letters are written doesn't matter, because a Mac takes `Build.rs` for `build.rs`.
- Commit such files before you run the script, since nobody can have approved them yet.

A commit approves a file in the last paragraph of its message, after an empty line:

```
Check the format of the tools too

Approve: check.sh
Approve: tools/rules/src/change.rs
```

Every line of that paragraph has to look like `Word: text`. An approval counts for its own commit only, a protected file with a new name takes one for each name, and one that wasn't needed is reported. The script prints every `tests:` commit and every approval, so read them.

## Where tests go

In a `tests` folder next to `src`, or in `src` itself in a file `tests.rs` or a folder `tests`. A source file may only have the lines `#[cfg(test)]` and `mod tests;`. That way a test can't be switched off by the code around it.

A test that may stay ignored needs a line in `rules.conf`, such as `ignored crates/dtl-lang/tests/slow.rs::reads_a_long_file`. One that's only built on another system or with a feature needs `elsewhere` instead.

## Coverage and lints

The tests have to reach 100% of the lines, functions and regions. Don't leave out a file or mark a line to be skipped. If a line can't be tested, say which one and why.

`cargo-llvm-cov` leaves some files out without a word: `examples`, `benches`, and every name that ends with `_tests.rs` or `-tests.rs`. So `check.sh` doesn't allow them, and `rules tests` doesn't allow the name of a Rust file to have a sign that a Mac could take for plain letters, such as `ſ` for `s`. It doesn't count the branches in a macro of your own, and code that asks for `debug_assertions` can be missing while the tests run. So neither word may stand in a `.rs` file under `crates`, not even in a comment, apart from the files for tests. `#[automatically_derived]` isn't allowed there either, because it takes a whole `impl` out of the number. A `cfg` can hide code as well. Outside of the files for tests it may only ask for the system, such as `#[cfg(unix)]` or `#[cfg(not(target_os = "linux"))]`, and `cfg!`, `cfg_attr` and `cfg_select!` may not stand there at all. Code for another system than yours isn't measured.

All of this looks only at `crates` and `tools/rules`, so `check.sh` stops at a crate that isn't in `tools/rules` or in a folder of its own under `crates`. `include!` isn't allowed. `include_str!` and `include_bytes!` take the name of a file in this repository, as one plain string. None of them, and no `cfg`, may get another name in a `use`.

A crate is built only from what git has. Its `Cargo.toml` and the first file of each library, program, test and so on have to be real files that are tracked, or new and not ignored, with exactly the letters that git has for them. Each of these first files ends in `.rs` and is in the folder of its crate: a library or a program in `src`, the program that runs before the build as `build.rs` next to the `Cargo.toml`, and the others anywhere. `rules layers` checks this, so it needs a git repository.

A warning from clippy is an error. The list for all crates is in the `Cargo.toml` at the top, and the `Cargo.toml` of every crate has to end with these two lines:

```
[lints]
workspace = true
```

An exception stands in the code, at the smallest place it fits: `#[allow(..., reason = "...")]`. There are none for `panic!`, `unwrap` and the others in `clippy.toml`, which only tests may use. Return an error instead.

## The rules

```
cargo run -p rules -- layers
cargo run -p rules -- dependencies
cargo run -p rules -- tests --ran <file>
cargo run -p rules -- change --base <commit> [--level A|B|C] [--allow-outside]
cargo run -p rules -- cases --pieces <file> --table <file> --finished <file> --covers <folder>
```

The file for `tests` is everything that a real run prints: `cargo test --workspace >ran.txt 2>&1`.

A commit may touch the folders that `rules.conf` calls `outside`, but only if it touches nothing else. With `--allow-outside`, `change` holds the whole range to that: nothing else may have changed since the base. For `check.sh` that's `RULES_ALLOW_OUTSIDE=1`. None of these folders can hold a crate of ours, or anything that a `critical`, `protected` or `tests` line names.

A crate that somebody else wrote can be in a folder here. It needs a `path_dependency` line, and its folder stands under `exclude` in the `Cargo.toml` at the top. Every file in it is critical, and it has to begin in its own folder, with files that git has. Its own tests don't run with ours, so say how to run them when you bring it in.

`cases` doesn't need `rules.conf`, but if there is one, it has to be right.

It ends with 0 if everything holds, 1 if a rule is broken, and 2 if you called it wrongly or it couldn't read something. The settings are explained in `rules.conf`.

## Releases

You can release any Go module or Rust crate on its own through the `Release` workflow in GitHub Actions, or by pushing a folder tag:

- Go modules: `go/dtl/vX.Y.Z`, `go/dtl/cmd/dtl-lsp/vX.Y.Z`, `go/dql/vX.Y.Z`, `go/dql/cmd/dql-lsp/vX.Y.Z`, `go/langserver/vX.Y.Z` (or dispatch `go/base` for `langserver`, `dtl`, and `dql`, then `go/lsp` for `dtl-lsp` and `dql-lsp`)
- Rust crates: `crates/dtl-lang/vX.Y.Z`, `crates/dql-lang/vX.Y.Z`, `crates/dql-run/vX.Y.Z`, `crates/dql-sql/vX.Y.Z`, `crates/dql-lsp/vX.Y.Z`

Each release validates only the selected folder and writes release notes from commits touching that folder since its previous tag. After a Go release, the workflow automatically opens a PR on `chore/update-go-deps` to bump internal Go module dependencies in `cmd/*-lsp` and clean up obsolete `go/go.work` replace lines. Set `dry_run` to check a release without creating tags, releases, or PRs. For Rust crates, set `publish_crates_io` only after removing `publish = false` and matching the crate version in `Cargo.toml`.

## Licence

Apache 2.0, see [`LICENSE`](LICENSE).
