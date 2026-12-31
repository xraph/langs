#!/bin/sh
# Everything that has to hold before a change is merged. CI runs this and nothing else.
#
# Read the last line. It says whether everything holds, and it names everything that wasn't checked.
#
# To have your change checked too, name the commit before it. If it's one commit, that's:
#   RULES_BASE=HEAD~1 ./check.sh
# Then `rules change` looks at every commit since that one. On a branch of your own, the name of the
# branch it goes into does the same. On `main` itself, `main` is today's commit, so there's nothing
# to compare.
# Add RULES_LEVEL=A, B or C to check the level as well, and RULES_ALLOW_OUTSIDE=1 if your change is
# only in folders of other projects, the `outside` lines in `rules.conf`.
set -eu

# The checks are made for this version of Rust, and another one could change what they say without
# anybody deciding it. So a new version is a change to this line.
rust=1.101.0

CDPATH='' cd -- "$(dirname -- "$0")"

work=$(mktemp -d)
finish() {
    code=$?
    rm -rf "$work"
    if [ "$code" -ne 0 ]; then
        printf '\nstopped, because something above does not hold\n'
    fi
}
trap finish EXIT

missing=''
step() { printf '\n== %s\n' "$1"; }
stop() {
    echo "$1"
    exit 1
}

# With one of these, `cargo` could be any program, and it could say anything.
for name in rust-toolchain rust-toolchain.toml .cargo; do
    if [ -e "$name" ] || [ -L "$name" ]; then
        stop "$name can put another program in the place of cargo, so take it away first"
    fi
done
if [ -n "${CI:-}" ] && [ -z "${RULES_BASE:-}" ]; then
    stop 'RULES_BASE is not set, and in CI every change has to be checked'
fi

# Git sets these when it runs a hook, and they would lead to another repository or index.
# shellcheck disable=SC2046
unset $(git rev-parse --local-env-vars)

# Your own settings can make a check weaker, or make cargo print something that `rules` can't
# read. Only those that say where things are, or how much runs at once, stay.
for name in $(env | sed -n -e 's/^\(CARGO[A-Za-z0-9_]*\)=.*/\1/p' \
    -e 's/^\(RUST[A-Za-z0-9_]*\)=.*/\1/p' -e 's/^\(CLIPPY[A-Za-z0-9_]*\)=.*/\1/p'); do
    case $name in
    CARGO_HOME | CARGO_TARGET_DIR | CARGO_BUILD_JOBS | RUSTUP_*) ;;
    *) unset "$name" ;;
    esac
done
export CARGO_TERM_COLOR=never

found=$(rustc --version) || stop "rustc does not say its version, and these checks need Rust $rust"
if [ "$(printf '%s' "$found" | cut -d ' ' -f 2)" != "$rust" ]; then
    stop "this is $found, and these checks need Rust $rust, the version at the top of check.sh"
fi

if [ -n "${RULES_BASE:-}" ]; then
    step 'base'
    named=$(git rev-parse --verify --end-of-options "$RULES_BASE^{commit}")
    # A branch that's behind would seem to have lost what main got since.
    base=$(git merge-base "$named" HEAD) || stop "$RULES_BASE and this branch have no commit in common"
    echo "base: $base, where this branch left $RULES_BASE"
    if [ "$base" = "$(git rev-parse HEAD)" ]; then
        echo 'there is no commit since then, so only what is not committed gets compared'
        missing=', no commit was compared'
    fi
fi

step 'format'
# With `--all` it would look at crates that somebody else wrote as well.
cargo fmt --check

step 'lints'
# Every crate takes the list in the `Cargo.toml` at the top. The two lines have to be the last ones,
# because there they can't be inside a longer text.
lints='[lints]
workspace = true'
cargo metadata --no-deps --format-version 1 --locked >"$work/crates.json"
awk -F '"manifest_path":"' '{ for (i = 2; i <= NF; i++) { sub(/".*/, "", $i); print $i } }' \
    "$work/crates.json" >"$work/crates.txt"
[ -s "$work/crates.txt" ] || stop 'lints: cargo names no crate'
# A Mac also gets here by a path in other letters, so take the one that cargo writes.
top=$(sed -n 's/.*"workspace_root":"\([^"]*\)".*/\1/p' "$work/crates.json")
[ -n "$top" ] || stop 'lints: cargo names no folder for the workspace'
without=''
while IFS= read -r file; do
    # What follows looks for hidden code in no other folders than these two.
    case $file in
    "$top"/crates/*/Cargo.toml | "$top"/tools/rules/*) ;;
    *) stop "lints: $file is neither in a folder of its own under crates nor in tools/rules" ;;
    esac
    if [ "$(grep -v '^[[:space:]]*$' "$file" | tail -n 2)" != "$lints" ]; then
        without=yes
        echo "lints: $file has to end with the lines \`[lints]\` and \`workspace = true\`"
    fi
done <"$work/crates.txt"
[ -z "$without" ] || exit 1
echo 'lints: every crate takes the list of the workspace'

# `cargo-llvm-cov` leaves these out of its number without a word, so there can't be any. `rules tests`
# refuses the `cfg` lines that would do the same.
: >"$work/hidden.txt"
for folder in crates tools/rules; do
    [ -d "$folder" ] || continue
    find "$folder" \( -iname examples -o -iname benches -o -iname rustc \) >>"$work/hidden.txt"
    find "$folder" -ipath '*/src/*' -iname '*[_-]tests.rs' >>"$work/hidden.txt"
done
if [ -s "$work/hidden.txt" ]; then
    cat "$work/hidden.txt"
    stop 'lints: the coverage would miss these files, so give them another name'
fi

# A branch in a macro isn't counted either, and code for the release build isn't there while the tests
# run. This looks for the words, so a comment counts too. Files for tests may have both.
if [ -d crates ]; then
    find crates -iname '*.rs' ! -name tests.rs ! -path 'crates/*/tests/*' \
        -exec grep -H -n -w -e macro_rules -e debug_assertions {} \; >"$work/words.txt"
    if [ -s "$work/words.txt" ]; then
        cat "$work/words.txt"
        stop 'lints: neither word may be here, because the coverage misses what they hide'
    fi
fi

step 'clippy'
# Tests may use what `clippy.toml` forbids. The code itself may not, and with `-F` no `#[allow]` in it
# can change that.
cargo clippy --workspace --all-targets --locked -- -D warnings \
    -A clippy::disallowed_methods -A clippy::disallowed_macros
cargo clippy --workspace --lib --bins --locked -- -D warnings \
    -F clippy::disallowed_methods -F clippy::disallowed_macros

step 'tests'
code=0
cargo test --workspace --locked >"$work/ran.txt" 2>&1 || code=$?
cat "$work/ran.txt"
[ "$code" -eq 0 ] || exit "$code"

step 'rules'
rules() { cargo run --quiet --locked -p rules -- "$@"; }
rules layers
rules dependencies
rules tests --ran "$work/ran.txt"

if [ -n "${RULES_BASE:-}" ]; then
    set -- --base "$base"
    if [ -n "${RULES_LEVEL:-}" ]; then
        set -- "$@" --level "$RULES_LEVEL"
    else
        missing="$missing, the level was not checked"
    fi
    if [ "${RULES_ALLOW_OUTSIDE:-}" = 1 ]; then
        set -- "$@" --allow-outside
    fi
    rules change "$@"
else
    echo 'change: not checked, because RULES_BASE is not set'
    missing="$missing, changes were not checked, the level was not checked"
fi
echo 'cases: not checked, because this repository has no table of cases yet'
missing="$missing, cases were not checked"

step 'coverage'
if ! cargo llvm-cov --version >/dev/null 2>&1; then
    stop 'coverage: not measured, because cargo-llvm-cov is not installed'
fi

# Never download a missing part of the compiler. Stop instead.
export CARGO_LLVM_COV_SETUP=no
set -- --workspace --locked \
    --fail-under-lines 100 --fail-under-functions 100 --fail-under-regions 100

# Only some compilers can count branches, so ask this one.
echo 'fn main() {}' >"$work/probe.rs"
if rustc -C instrument-coverage -Z coverage-options=branch --emit=metadata \
    -o "$work/probe.rmeta" "$work/probe.rs" >/dev/null 2>&1; then
    cargo llvm-cov --branch "$@"
    # There is no option for a minimum on branches, so read the totals.
    cargo llvm-cov report --json --summary-only >"$work/coverage.json"
    branches=$(tr -d ' \n' <"$work/coverage.json" |
        sed -n 's/.*"totals":{.*"branches":{"count":\([0-9]*\),"covered":\([0-9]*\).*/\1 \2/p')
    [ -n "$branches" ] || stop 'coverage: the number of branches is missing from the report'
    echo "coverage: ${branches#* } of ${branches% *} branches"
    [ "${branches#* }" = "${branches% *}" ]
else
    cargo llvm-cov "$@"
    echo 'coverage: branches not measured, because this compiler can not count them'
    missing="$missing, branches were not measured"
fi

printf '\neverything holds, except:%s\n' "${missing#,}"
