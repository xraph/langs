# xraph-lang: where an agent starts

DTL and DQL in Rust, as crates that work on their own, and the `rules` program that checks this repository, and Lotaki from piece 1.1 on. DTL is a small language for conditions and calculations, and DQL asks for data. This page works for any agent, whichever company made it.

## Read first

1. [README.md](README.md): the folders, the checks, where tests go, and how a commit approves a change to a guarded file.
2. [../lotaki/docs/building.md](../lotaki/docs/building.md): the pieces, what each one needs first, and who does what. The languages are phase 2, and `rules` is piece 0.11. Its top says which pieces may start today.
3. The exact rules of the languages: [DTL](../lotaki/docs/spec/dtl.md), [DQL](../lotaki/docs/spec/dql.md) and [the words for access](../lotaki/docs/spec/access.md). The test cases are in [../lotaki/docs/spec/cases](../lotaki/docs/spec/cases).
4. The brief of your piece in [../lotaki/docs/briefs](../lotaki/docs/briefs). Don't begin without one.

The plan is in the Lotaki repository, so both folders have to lie next to each other. If two documents disagree, stop and say so. Don't pick one.

## Rules that always hold

- **Commit locally, one piece at a time,** under the owner's own git name, with your files added by name. Work on a branch of your own and never on `main`, except piece 0.11's first commit and fast-forwarding a clean verified piece onto `main`. A piece is clean once it passes `./check.sh` at 100% coverage with zero warnings, `cargo-mutants` (all non-equivalent mutants killed), and an independent review with zero open serious or medium code findings. When landing a clean piece, fast-forward its branch onto `main` locally and write any needed `Approve:` lines for `tools/**`, internal workspace `Cargo.toml`/`Cargo.lock` path links, and verified fixes to existing tests (never builder rewrites to make code pass). If `main` has no commit yet and that isn't your piece, stop and ask the owner.
- **Ask the owner first** before you push, publish, install or download anything, add an external dependency, change `rules.conf` or `check.sh`, or change what a language promises. Stop and ask the owner too when serious or medium review findings remain after three rounds on the same problem or five rounds in all.
- **Tests come first, from somebody who doesn't write the code.** If you write the code, you don't change the tests, the CI rules, the build files or the dependencies, unless your brief says that they are the piece.
- **Guarded files need approval.** `rules.conf` lists the files and already-committed tests that need `Approve:`. Never write an `Approve:` line for a file you didn't get approved, except the auto-approved paths listed above once a piece passes all checks and its clean independent review.
- **All code has 100% test coverage,** of lines, functions and regions. Don't leave files out, don't hide a line from the measuring, and don't write tests that check nothing. If a line can't be tested, say which one and why, and leave it in the count. Work below 100% isn't done. Branches need another compiler, so `check.sh` says that it didn't measure them.
- **Clippy finds nothing.** A warning is an error. An exception needs a reason in the code, at the smallest place it fits. [building.md](../lotaki/docs/building.md#coverage-and-lints) has both rules in full.
- **Every claim comes from a real run, never a guess.** Run the command, read the file and measure the output before you report a number, a test result, a coverage figure, a line count or a review finding. Never make up results, fill in an answer you didn't measure, or trust an old summary over the folder on disk. If you couldn't run a check, say which one and why. Every core change that's meant to be faster or smaller has numbers from before and after, and anything not yet measured is called a goal or an assumption.
- **Watch the sessions you start, and archive them when they're done.** Assign work from the table of pieces in [building.md](../lotaki/docs/building.md#the-pieces), one crate per builder at a time. Clean verified pieces auto-approve and auto-land locally onto `main`, so keep starting ready pieces without stopping at a waiting-piece cap. Check what a session actually wrote and ran on disk before you accept its work, then archive finished sessions so only live work stays open.
- **Every change gets a review** by an agent that hasn't seen your work, on a copy. How hard it looks goes by what a mistake would cost. Level C gets one short round for honest mistakes, and so do setup, scripts and documents that have no level A or B. A piece of level B gets a full round, and a second one that checks only the fixes. Level A goes round until nothing real is left, and so does any part of a B or C piece that decides who may see or do something. The level of each piece and the full rules ("How hard the review is") are both in `../lotaki/docs/building.md`. Each finding gets a fix and a test, and goes back to the same reviewer. Damage tests after a fix cover only the changed lines. Stop after three rounds on the same problem, or five in all, and bring the owner what's left. Never call something reviewed when it wasn't.
- **No AI tool or its maker is named** as an author or a co-author, in commits, branches, pull requests or release notes.
- **These crates never use a Lotaki crate.** Other products are meant to use them without the database.
- **The Go versions of DQL, DTL and langserver are only for reading.** They're in `go/dql`, `go/dtl` and `go/langserver`. If Go does something else than the spec says, look under "Where Rust differs", and for DQL also in the two tables of section 5. If the difference is there, the spec counts. If it isn't, it's a bug or a missing row, so stop and report it. Do the same if the spec and a test case disagree.

## Check your work

```bash
./check.sh
```

Read the last line. It names everything that wasn't checked. To have your commits checked as well, name the commit right before your first one. For a single commit that's:

```bash
RULES_BASE=HEAD~1 ./check.sh
```

If the last line says `no commit was compared`, the commit you named isn't before yours, so nothing was looked at. Naming `main` while you're on `main` does that.

`rules` guards this repository, and Lotaki from piece 1.1 on. A change to `tools/rules` can let a mistake through in Lotaki too, so run its tests and try it on a copy of Lotaki. Its review looks for honest mistakes: something it now lets through, or honest work it now refuses.

## Writing

Plain words, short sentences, "you" for the reader, no em dashes. A document says what holds now and not how it came about.
