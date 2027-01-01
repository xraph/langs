# DTL: the specification

DTL is a small expression language. This document says what a program in it means, so that you can build the Rust version (`dtl-lang`, pieces 2.4 to 2.7) and test it without reading the Go code. It covers the language, the 224 built-in functions, and what changes when the language runs inside Lotaki.

It's half of piece 0.7. The decisions it carries out are in [languages.md](../languages.md), and access rules are described in [permissions.md](../permissions.md).

## How to read this

**Where the rules come from.** The Go library at version 1.6.0 (`f73eaa0`) decides what DTL does today. A fix to it is being made on a branch, and this document follows the branch where the two differ. Every rule here was run against version 1.6.0 unless it's marked:

| Mark | Meaning |
|---|---|
| *(read)* | Taken from the code and not run |
| *(decided)* | Settled in `languages.md`, `permissions.md` or by the owner |
| *(proposed)* | Taken as recommended on 30 December 2026, and the owner can still object. Build it this way |

**Three places it runs.** "Go" is the Go library. "The crate" is `dtl-lang` used by any Rust program, with no schema. "Lotaki" is the crate inside the database, where the columns and their types are known.

A program that works in Go works in the crate and gives the same answer, except for the rows in [Where Rust differs](#4-where-rust-differs). If you find another difference, it's a bug or a missing row.

**The cases.** `cases/dtl/*.json` holds 6,743 test cases. [The case files](#the-case-files) describes them. When this text and a case disagree, stop and ask, because one of them is wrong.

## 1. The text of a program

### Characters and lines

- Source is UTF-8 text. In the crate, source that isn't valid UTF-8 can't be handed over in the first place, because it takes a `&str`.
- A line ends at `\n`, `\r\n` or a lone `\r`.
- Positions start at line 1, column 1. **A column counts bytes, not characters.** Two positions aren't what you'd expect, and the case files keep them as they are: a text is reported at the byte after its opening quote, and a character that isn't allowed at the byte after itself. In `1 @` the error is at column 4.
- Tabs and spaces separate tokens. Extra spaces mean nothing, except at the start of a line.

### Indentation

Blocks are marked by indentation, as in Python. The width of a line's indentation is its spaces plus 4 for each tab. Blank lines and lines with only a `--` comment are skipped.

- A line indented further than the one before it starts a block (`INDENT`).
- A line indented less ends blocks (`DEDENT`) until its width matches an earlier one. If none matches, that's a syntax error: "inconsistent indentation".
- **This applies inside brackets too.** Lists, objects and argument lists accept line breaks and deeper lines between their items. They don't accept an indentation that fits no level.
- **Close a bracket at the indentation of the line that opened it.** Inside a function, a bracket that closes on a deeper line ends the function's block on the next line. This fails with `unexpected token after function body` at `a`, and works with the `]` on a line of its own, in line with `let` (open point 27):

  ```
  fn f() -> any:
    let a = [
      1,
      2]
    a
  ```

- A body that isn't indented isn't an error. `for x in xs:` with nothing deeper below it uses the next expression as its body.
- The first line of a program may not be indented. `  1` is an error.

### Comments

`--` starts a comment that runs to the end of the line. `{-` starts one that ends at the matching `-}`, and these nest. An open one is an error.

Two things catch people out. `5--3` is `5`, because `--3` is a comment. And `{-1}` isn't an object or a text part: it opens a comment.

### Numbers

| Written | Is |
|---|---|
| `42`, `007` | A whole number. It must fit in 64 bits with a sign, so at most 9223372036854775807 |
| `1.5`, `1e5`, `25e-1`, `1E+2` | A float (64 bits). It must have a digit on both sides of the point, and `1e400` is an error |
| `1..10` | Not a number: a range, only allowed in a pattern |

There are no hexadecimal numbers and no `_` inside numbers. A minus in front is an operator, so the smallest whole number can't be written directly. Write `-9223372036854775807 - 1`.

### Texts

A text goes in double quotes and stays on one line. Single quotes aren't allowed.

| Escape | Gives |
|---|---|
| `\n` `\t` `\r` | New line, tab, carriage return |
| `\\` `\"` `\{` | The character itself |
| Any other, such as `\q` or `\u00e9` | Both characters, backslash included. It's not an error |

`{expression}` inside a text puts the value there, turned into text as in [Turning a value into text](#turning-a-value-into-text). Any expression works, including one with texts and objects in it. `null` gives an empty text.

`{4}`, `{2,}` and `{2,5}` stay as they are, so that regular expressions can be written without escapes. That means `"{1}{2}"` is the text `{1}{2}` and `"{ 1 }"` is `1`. A lone `}` is an ordinary character. `"{}"` and `"{ }"` are errors.

Texts nest up to 64 levels deep. More gives `too_deep`.

### Names and keywords

A name starts with a Unicode letter or `_`, and continues with letters, digits and `_`. `$name` is a name too, and the `$` is part of it. Names are case sensitive and aren't normalised.

These 23 words are keywords, in lower case only, so `True` and `AND` are ordinary names:

`fn` `let` `return` `if` `then` `else` `when` `match` `try` `catch` `and` `or` `not` `true` `false` `null` `query` `for` `in` `raise` `use` `record` `type`

Every keyword can be a key in an object, as in `{if: 1, query: 2}`. **After a dot only `type` can**, so `a.type` works, `a.in` is an error, and you write `a["in"]`. A parameter may be called `type` too, but the body can't read it.

### Symbols

`+ - * / % ++ == != < > <= >= && || ! | ?? ?. . .. ... => -> = : :: ? , ( ) [ ] { }`

`&&`, `||` and `!` are the same as `and`, `or` and `not`, with one difference for `!` described under [Order of operators](#order-of-operators). `?` alone is only used after a field name in a record type. A single `&`, and characters such as `;`, `#`, `'` and a backtick, are errors.

## 2. Grammar

This grammar was tested as it stands here. A program read it out of this file and compared what it accepts with the branch's parser, on 1,895 sources from the cases (all but `stdlib_arguments.json`, the Lotaki files and very long ones) and on 240,000 sources made by changing those at random. In 20 of the changed ones they still disagreed, all of them odd mixtures such as a function without a body in front of another one. The test says nothing about nesting that's too deep or numbers that don't fit.

### Notation

`[ x ]` is optional, `{ x }` is any number of times, `|` separates choices, and capitals are tokens. `NL` is one or more line breaks. Right after a `DEDENT` it counts as there already, because the end of the block has used it up. `nl` is where line breaks are allowed and ignored. `NLI` allows and ignores `INDENT` and `DEDENT` as well. `END` is a `DEDENT`, or nothing when a `)` or the end of the source comes next. Where two readings are possible, the one that takes in more wins. So an `INDENT` after `:` always starts a block, and the body of `fn(x): ...` takes in everything it can.

```ebnf
(* a program is one of these two *)
standalone  = nl pipeline NLI EOF ;              (* a filter, a computed column, a rule *)
file        = nl { typedef nl | function NLI } function NLI EOF ;

typedef     = "type" NAME "=" nl type ;
function    = "fn" NAME "(" NLI [ params ] NLI ")" "->" type nl body ;
params      = param { NLI "," NLI param } [ NLI "," ] ;
param       = [ "..." ] pname ":" type [ "=" expr ] ;
pname       = NAME | "type" ;
type        = ( NAME | record ) [ "[" "]" ] ;
record      = "record" "{" nl [ field { nl "," nl field } [ nl "," ] ] nl "}" ;   (* no deeper lines *)
field       = pname [ "?" ] ":" nl type ;

body        = "=>" ( nl expr | block )
            | ":" ( block | NL statements END | statements ) ;
block       = NL INDENT statements END ;               (* the first DEDENT always ends it *)
statements  = [ line { NL line } ] [ NL ] ;
line        = expr | { let | use } ( let | use | "return" expr ) ;
let         = "let" NAME "=" nl expr ;
use         = "use" segment { ( "." | "-" ) segment } ;
segment     = NAME | KEYWORD ;

expr        = pipeline ;
pipeline    = coalesce { "|" nl stage } ;
stage       = funcname [ "(" NLI [ args ] ")" ] | coalesce ;   (* always the first when it begins with a NAME *)
coalesce    = or { "??" nl or } ;
or          = and { ( "or" | "||" ) nl and } ;
and         = not { ( "and" | "&&" ) nl not } ;
not         = ( "not" | "!" ) not | compare ;
compare     = sum [ ( "==" | "!=" | "<" | "<=" | ">" | ">=" | "in" ) nl sum ] ;
sum         = product { ( "+" | "-" | "++" ) nl product } ;
product     = unary { ( "*" | "/" | "%" ) nl unary } ;
unary       = ( "-" | "!" ) unary | postfix ;
postfix     = primary { "." fname | "?." fname | "[" expr "]" | "?." "[" expr "]" } ;
fname       = NAME | "type" ;

primary     = value | lambda ;
value       = INT | FLOAT | text | "true" | "false" | "null"
            | funcname                               (* a value with this name *)
            | call | list | object
            | "(" ")"                                    (* null *)
            | "(" expr ")"
            | "if" nl expr nl "then" nl expr nl [ "else" nl expr ]
            | "match" expr ":" arms
            | "try" expr [ "catch" expr ]
            | "raise" nl expr
            | "let" NAME "=" NLI expr NLI "in" NLI expr
            | "for" nl NAME [ "," NAME ] "in" nl expr ":" ( block | nl expr )
            | "query" "(" expr ")" ;
text        = STRING_START { CHARS | "{" expr "}" } STRING_END ;
call        = funcname "(" NLI [ args ] ")" ;
funcname    = NAME { "::" word } | NAME ":" NAME "::" word { "::" word } ;
word        = NAME | "query" ;
args        = arg { NLI "," NLI arg } NLI ;        (* no comma after the last one *)
arg         = expr | implicit ;
implicit    = ( "==" | "!=" | "<" | "<=" | ">" | ">=" ) NLI expr ;

lambda      = NAME "=>" NLI expr
            | "(" [ NAME { "," NAME } ] ")" "=>" NLI expr
            | "fn" "(" nl [ NAME { nl "," nl NAME } [ nl "," ] ] nl ")" ( "=>" ( nl expr | block ) | ":" ( block | statements ) ) ;
list        = "[" NLI [ item { NLI "," NLI item } [ NLI "," ] ] NLI "]" ;
item        = expr | "..." expr ;
object      = "{" NLI [ entry { NLI "," NLI entry } [ NLI "," ] ] NLI "}" ;
entry       = key ":" NLI expr | NAME | "..." NLI expr ;
key         = NAME | KEYWORD | STRING_START CHARS STRING_END ;

arms        = [ NL ] { arm [ NL ] } | NL INDENT { arm [ NL ] } [ DEDENT ] ;
arm         = "when" pattern "=>" nl expr ;
pattern     = "_"                                        (* always this one when it starts with "_" *)
            | ( "==" | "!=" | "<" | "<=" | ">" | ">=" ) operand
            | operand [ ".." operand ] ;
operand     = [ "-" ] value ;
```

A comma may follow the last item of a list, an object, a parameter list or a record type, but not the last argument of a call. After a pipe, a name is always read as a function, so `x | v => v` isn't a lambda. In a pattern, `()` or a name in brackets right before the `=>` is read as the start of a lambda, so `when (limit) => 1` is an error and `when limit => 1` works.

### Order of operators

Loosest first *(decided, as Go does today)*:

| Level | Operators | Repeats |
|---|---|---|
| 1 | <code>&#124;</code> (pipe) | To the left |
| 2 | `??` | To the left |
| 3 | `or`, <code>&#124;&#124;</code> | To the left |
| 4 | `and`, `&&` | To the left |
| 5 | `not`, `!` at the start of a condition | `not not a` |
| 6 | `==` `!=` `<` `<=` `>` `>=` `in` | Once only |
| 7 | `+` `-` `++` | To the left |
| 8 | `*` `/` `%` | To the left |
| 9 | `-` in front, `!` after another operator | `- - a` |
| 10 | `.` `?.` `[ ]` `?.[ ]` and calls | To the left |

- **`!a == b` means `not (a == b)`.** At the start of a condition, `not` and `!` are the same and cover the whole comparison.
- **`a == !b` negates only `b`.** After another operator `!` sits at level 9. `not` isn't allowed there at all, so `a == not b` is an error.
- **Comparisons don't chain.** `a < b < c` and `a == b == c` are errors.
- There's no `not in`. Write `not (a in xs)`. `not a in xs` means the same.
- `-a` binds looser than `a[1]` and `a.b`, and tighter than `*`.

`if`, `try`, `raise`, `let ... in`, `match`, `for` and lambdas can stand wherever a value can. They then take in everything to their right that they can, including a pipe. So `1 + if t then 1 else 2 + 5` is `1 + (if t then 1 else (2 + 5))`, and `if t then 1 else 2 | f` pipes only the `2`.

### Line breaks

The grammar has every place where a line may break. In short: after an operator that joins two values, after `if`, `then`, `else`, `=`, `in`, `=>`, `raise` and a comma, and before `then`, `else` and the `in` of a `let`. The next line may not be indented further, unless it's inside a list, an object or the arguments of a call, in a `let ... in`, or after the `=>` of a lambda.

It isn't allowed before an operator, after `not`, `try`, `catch` or a leading `-`, before `catch`, after `.`, inside `( )` that only group, or inside an index. So this is right:

```
rows |
filter(r => r.age > 18) |
len
```

A line that begins with an operator is refused, with one exception. An `if` without `else`, a `match`, and a `for` or `fn` with an indented block have already used up the line break. An operator on the next line then applies to all of it: `if a then b`, a new line and `and c` means `(if a then b) and c`.

### Where an expression ends

*(decided)* **Leftover text is an error.** A standalone expression has to use its whole source. Only line breaks and comments may follow it. The error is at the first token that's left over, for example `unexpected "AND" after expression`.

Version 1.6.0 stops reading there and silently ignores the rest. `site == home AND active` then means only `site == home`. `role not in ["guest"]` means just `role`, which counts as true for a guest.

Inside a block the same rule holds for each statement:

- A statement ends with its line. After a `let` or a `use`, a `let`, `return` or `use` may follow on the same line. Nothing may follow anything else.
- This also counts after a block comment that covers several lines.
- Lines below a `return` in the same block are allowed and never run.
- When the body of `fn(x):` starts on the same line, it has no indentation to end it. It runs to the closing bracket around the lambda. Without one, it takes in every line below it in the same block. A named function written as `fn f() -> int: 1` does the same, so no other function can follow it. Use `=>` for that. `let g = fn(x): return x` followed by a line `9` swallows the `9`.

**Offering a correction.** The error always says what's wrong. It may also offer a correction, but only when it's certain:

1. The leftover word is `AND`, `OR`, `NOT` or `IN` in any capitals.
2. Replacing that one word by its lower case form makes the whole source parse.
3. Both sides of the new operator are plainly conditions: a comparison, an `in`, a `not`, `true`, `false`, a call that's known to give yes or no, or a column that the caller says is a bool.
4. The result is used, so the check really does something.

If any of these is in doubt, leave the offer out. A wrong offer is worse than none. `role == "owner" OR roles["admin"]` must not get one, because in Go the followed correction lets every person with a role in. The branch of the Go library judges this with about 450 lines, and they're not meant to be copied. Those lines still made wrong offers when they were last reviewed.

Two hints are safe and don't depend on this: "DTL has no `not in` operator", and "DTL's operators are lower case".

### Forms that `SPEC.md` leaves out

Go's `SPEC.md` doesn't describe these, or describes them wrongly. All of them run today and all are in the grammar above:

| Form | What it does |
|---|---|
| `raise e` | Stops with an error that carries `e` as text |
| `a in b` | Is `a` in the list, or a key of the object |
| `[...a, b]`, `{...a, k: v}` | Copies a list or an object into another |
| `let x = v in body` | A `let` inside an expression |
| `{a, b}` | Short for `{a: a, b: b}` |
| `if c then a` without `else` | Gives `null` when `c` is false |
| `try e` without `catch` | Gives `null` when `e` fails |
| `()` | Is `null` |
| `() => e` | A lambda with no parameters |
| `for x, i in xs: e` | `i` is the position, from 0 |
| `fn(x): ...` with a block | A lambda with statements |
| `x > 1` without the left side, in arguments | `filter(> 1)` |
| `team:lib::name(...)` | A scoped name: one `:`, then `::` |
| `use a.b-c` | Looks names up in a namespace |
| `type T = int` | Any type can get a name, not only a record |
| `...rest: int` | A parameter that takes the remaining arguments |
| `record` types are checked | They're the only types looked at while running |
| `{4}` stays literal in a text | See above |
| `1 + if ...` | Every form can stand in the middle of an expression |

`SPEC.md` 1.6.0 also shows a pipeline with `where`, `select`, `order_by` and `limit` after `query(...)`. That has never worked.

## 3. Values and types

### The types

| Type | `type_of` says | Notes |
|---|---|---|
| Empty | `"null"` | Written `null` |
| Yes or no | `"bool"` | |
| Whole number | `"int"` | 64 bits with a sign |
| Float | `"float"` | 64 bits, with infinities, NaN and `-0.0` |
| Text | `"string"` | Unicode. Length and positions count code points, not bytes and not what a reader sees as one letter |
| List | `"array"` | Any mixture of values |
| Object | `"object"` | Text keys, no order. Wherever an order shows, it's by key, byte by byte |
| Moment | `"datetime"` | Nanoseconds, with an offset or a named zone |
| Function | `"unknown"` | A lambda |

Values never change. Every operation that seems to change a list or an object makes a new one.

A host can hand in other things. In Go every width of integer becomes an int, except that a `uint64` above the largest int becomes a float. A `float32` becomes the float with the same short decimal. Anything else, such as a Go `[]string`, is an "unknown" value that equals nothing and counts as 0. The crate's input type has only the nine types above, so that can't happen there *(proposed)*.

### What counts as true

These count as false: `null`, `false`, `0`, `0.0`, `-0.0`, `""` and `[]`. **Everything else counts as true, including `{}`, NaN, `" "`, `"false"` and `"0"`.** This decides `if`, `and`, `or`, `not`, `filter` and every other function that takes a condition.

### Equality

`==` never fails. It gives `true` or `false` for any two values.

- `null == null` is true. `null` equals nothing else, so `site != "A"` is true for a row without a site *(decided)*.
- An int and a float are equal when they're exactly the same number. `1 == 1.0` is true and `9007199254740993 == 9007199254740992.0` is false.
- Values of different types are never equal. `"5" == 5` and `true == 1` are false.
- Texts are equal when their bytes are. `é` as one code point isn't equal to `e` with an accent after it.
- Moments are equal when they're the same instant, whatever their zones.
- Lists and objects are compared entry by entry with these same rules. `{a: null}` isn't equal to `{}`.
- A function never equals anything, itself included. NaN doesn't either.

### Ordering

`<`, `<=`, `>` and `>=` work on two numbers, two texts (byte by byte) or two moments. Anything else is `not_comparable`, and that includes `null` with `null` and two bools.

Whole numbers are ordered exactly however large they are. Go doesn't do this: it turns both into floats first, so `9007199254740993 > 9007199254740992` is false there (P1). With NaN, every ordering is false.

### Arithmetic

| Operator | On two ints | When either is a float | With anything else |
|---|---|---|---|
| `+` | int | float | If either side is a text, both are joined as text. Otherwise see below |
| `-` `*` | int | float | See below |
| `/` | int, cut towards zero: `-7 / 2` is `-3` | float | See below |
| `%` | int, with the sign of the left side: `-7 % 2` is `-1` | float, the same way | See below |
| `++` | Always text: `1 ++ 2` is `"12"` | Text | Text |
| `-a` | int | float | Float: `-null` is `-0.0` |

- **Other values count as a number, and the answer is always a float.** A bool is 1 or 0. `null`, a list, an object, a moment, a function and, for `-`, `*`, `/` and `%`, a text count as 0. So `null + 1` is `1.0`, `[1] + [2]` is `0.0`, and one moment minus another is `0.0`. Nothing warns you in the crate. With a schema Lotaki refuses all of it.
- Dividing by zero, or taking a remainder by zero, is `divide_by_zero` for ints and floats. `null` counts as 0 there too.
- *(decided)* When a whole number gets too large, that's the error `overflow`. Go wraps around. It applies to `+`, `-`, `*`, `-a`, and to the smallest number divided by `-1`. That number `% -1` is 0.
- A float that gets too large becomes an infinity, without an error.
- Floats follow IEEE 754, one operation at a time, rounded after each. Don't let the compiler merge a multiplication and an addition into one step, see P11.

The check before running (see [Checking](#checking-before-running)) refuses some of these when it can see the types: `"a" + 1` with a known text and a known number, and `-`, `*`, `/` and `%` with a known text. The same thing with a value it can't see runs, and joins or counts as 0.

### `in`

`a in b` is true when `b` is a list with an entry equal to `a`, or an object with the key `a` turned into text. **For anything else it's false, without an error.** `"a" in "abc"` is false, and so is `x in null`. Use `contains` for texts.

### `and`, `or`, `not`, `??`

- `and` and `or` always give a bool, never one of their sides. `1 and "a"` is `true`.
- They stop early. The right side isn't run when the left side settles it. An error on the left is an error.
- `a ?? b` is `b` when `a` is `null`, and otherwise `a`. `false ?? 1` is `false`. It doesn't catch errors, and `b` isn't run unless it's needed.

### Fields and indexes

| | On `null` | On an object | On a list | On anything else |
|---|---|---|---|---|
| `a.name` | `no_field` | The value, or `null` when there's none | `no_field` | `no_field` |
| `a?.name` | `null` | The same | `no_field` | `no_field` |
| `a[i]` | `not_indexable` | The key `i` turned into text, or `null` | See below | `not_indexable`, texts included |
| `a?.[i]` | `null` | The same | See below | `not_indexable` |

After one `?.`, the rest of that chain is optional too: `n?.x.y.z` is `null` when `n` is. `a.b?.c` still fails when `a` is `null`.

The key is turned into text as in the next section. So `o[1]` finds `"1"`, `o[1.0]` finds `"1.0"`, and `o[null]` finds the key `""`.

**An index into a list has to be a whole number** or a float without a fraction, counted from 0. Below 0 or past the end gives `null`. Everything else is `wrong_index`:

- *(decided)* A text. In Go `roles["admin"]` gives the first entry of the list, because a text counts as 0. In a rule such as `role == "owner" or roles["admin"]` that opens the row to everybody who has any role.
- *(proposed)* A bool, `null`, a float with a fraction, a list, an object or a moment. Go counts `null` as 0, `true` as 1 and `1.9` as 1. A NaN is refused as well. Go reads entry 0 for it. `roles[user.level]` with an empty level opens the same hole.

### Turning a value into text

`to_string`, `++`, `{ }` in a text, `raise`, object keys and most text functions use one rule. The answers have to match Go's to the byte, because they end up in keys and stored columns.

| Value | Text | Example |
|---|---|---|
| `null` | Empty | |
| bool | `true`, `false` | |
| int | Digits | `-7` |
| Whole float | Digits and `.0`, never an exponent | `2.0`, `100000000000000000000.0`, `-0.0` |
| Other float below 0.0001 or from 1,000,000 up (ignoring the sign) | The fewest digits that read back as the same float, with an exponent of at least two digits | `1.0000005e+06`, `1e-05` |
| Any other float | The fewest digits, without an exponent | `999999.5`, `0.0001` |
| NaN, infinities | `NaN`, `+Inf`, `-Inf` | |
| text | Itself | |
| moment | `2026-03-15 13:45:30.5 +0000 UTC`: date, time, fraction without trailing zeros, offset, name of the zone. A bare offset is repeated as its name | `2026-03-15 13:45:30 +0200 +0200` |
| list | `[1 2 x]`: entries separated by spaces | `[]` |
| object | `map[a:1 b:2]`, by key | `map[]` |

**Inside a list or an object the rules are different.** `null` is `<nil>`, a text has no quotes, and a whole float is written like the others, so without `.0` and with an exponent from 1,000,000 up. `[2.0, 1000000.0]` gives `[2 1e+06]`. This is what Go's `%v` prints. It's ugly and can't be read back, so point people to `json::stringify`.

A function gives `wrong_type` *(proposed)*. In Go it prints memory addresses, different on every run.

### Lambdas and functions

- A lambda sees the names around it as they were when it was made, and keeps them.
- A lambda bound with `let` can be called by that name: `let twice = x => x * 2`, then `twice(3)` or `3 | twice`. It hides a built-in function of that name. An ordinary value doesn't: after `let len = 3`, `len(xs)` still calls the function.
- A built-in function isn't a value. `map(xs, upper)` is an error and `map(xs, x => upper(x))` works. A parameter that holds a lambda can't be called as `h(1)`. Pipe into it: `1 | (h)`.
- A lambda can't call itself. The check before running refuses the name. The exception is a lambda with the name of a built-in function, where the check is satisfied and it does call itself.
- Extra arguments to a lambda are ignored. A parameter that gets no argument has no value, and reading it is `undefined_var`. In Go it picks up a name from outside with the same name if there is one *(proposed, P8)*.
- Lambda parameters have no types and no defaults.
- `(x, y => x)` isn't a lambda with two parameters. Write `(x, y) => x`.
- After a pipe a lambda needs brackets or `fn`: `x | (v => v * 10)` or `x | fn(v) => v * 10`. `x | v => v` is an error.

**A named function** has a type for every parameter and for its result. They're advice: `fn f(a: int)` accepts a text, and the result isn't checked. The one exception is a record type on a parameter. It's checked on the way in:

- Every field without `?` has to be there. An extra field is fine. An optional field may be `null`, a required one may not.
- `string`, `int`, `float`, `number`, `bool`, `object`, records and lists of these are checked. `int`, `float` and `number` accept any number, so `1.5` passes as `int`. An unknown type name isn't checked, and neither is `datetime`.
- The error is `wrong_record`. An argument that's left out isn't checked.

Arguments the caller leaves out get their default, or `null`. A default is worked out at the time of the call and can use the parameters before it, not the ones after. Passing `null` doesn't bring the default in. `...rest: int` collects what's left into a list, and it should come last, because later parameters get nothing. A parameter name that appears twice isn't caught *(proposed: make it `duplicate_variable`)*.

A function sees only its parameters, `global`, and the functions around it. It never sees the names of whoever calls it.

**A file with several functions** has one main function: the one whose name matches the name it's registered under, or else the last. The others are helpers that only this file can use. A helper can call the helpers above it. A helper hides a built-in function of the same name. A function can't call itself.

### Pipes

`x | f` is `f(x)`, and `x | f(a)` is `f(x, a)`. A stage that isn't a name is worked out and has to give a lambda, which is called with `x`. If it doesn't, that's `not_a_function`.

A pipe takes everything to its left and ends the expression, so `xs | len > 3` is an error. Write `(xs | len) > 3`.

`filter(> 1)` is short for `filter(x => x > 1)`. The right side takes in everything up to the comma or bracket. `filter(> 1 and ok)` therefore compares with `(1 and ok)`, which fails. It works with the six comparisons and not with `in`.

### Statements and scope

- `let` makes a name for the rest of its block. The same name twice in one block is `duplicate_variable`, and a function's parameters count as names in its block. An inner block or a `let ... in` may reuse a name, and that hides the outer one.
- `global` always exists and can't be redefined. It holds whatever the host supplies, and `{env: {}, secrets: {}}` if it supplies nothing.
- A block's value is the value of its last statement, or of its `return`. A block that's empty or ends in `let` gives `null`.
- `return` is a statement, so it can't stand in `if a then return b`. In a `for` or a lambda with a block it ends that round or that lambda only. It never leaves the function around it.
- `use lib` makes the functions in the namespace `lib` available under their short names, from that line on. They win over built-in functions. A namespace that doesn't exist isn't an error.
- A `for` gives a list with the value of its body for each entry. It works on lists only, so `null`, a text or an object is `wrong_type`. Its names end with it.

**How a function name is found**, first match wins: a lambda in scope, a helper in the file, a name from `use`, the full name or a built-in function, then the namespace of the function that's running.

### `match`

`match` takes the first arm that fits, and only runs what it needs. Arms can be on one line or below each other.

| Pattern | Fits when |
|---|---|
| `_` | Always |
| A number, text, `true`, `false`, `null` or `-5` | It's equal |
| `== v`, `!= v` | It's equal, or it isn't *(proposed, P3)* |
| `< v`, `<= v`, `> v`, `>= v` | The order holds. Two types that can't be ordered don't fit, and that's not an error |
| `a..b` | It's from `a` to `b`, both included. Types that can't be ordered don't fit |
| A name, a call, `( )`, a list, an object | It's equal to that value *(proposed, P3)*. A name is read, not bound |

In Go the patterns `==` and `!=`, and names, lists and objects, are compared as in an ordering. So `when != null` never fits, `when == true` doesn't either, and `when flag` can't match a bool.

An arm for `_` is required, even when `true` and `false` are both there: `match_not_exhaustive`. A `match` without any arms gives `null`. A pattern can't contain an operator, a field or an index, so put brackets around those. There are no guards.

### Errors, `raise` and `try`

`raise e` stops with the kind `raised` and the text of `e`. It takes in everything to its right.

`try e catch d` gives `d` when `e` fails, and `try e` gives `null`. `d` can't see what went wrong. `try` catches every error except these: running out of time, call depth or steps, the caller cancelling, and an error the host marks as final. In Lotaki running out of memory is in that list too *(proposed)*. A value that gets too big (`limit_size`) can be caught.

### `query` and calls to the outside

`query(x)` calls the function `dataset::query`, which the host supplies. Without one it's `unknown_function` while running. It takes exactly one argument.

DTL has no `async` or `await`. A function supplied by the host may wait inside, and the expression waits with it. In the crate, supply a second kind of host function that returns a future, and let the caller choose between running to the end and running as a future *(proposed)*. An expression that uses no such function must be able to run without any async runtime.

Where Lotaki allows these *(decided)*:

| | Filter or query | Saved function | Background job | Check, bound, access rule, index, stored column |
|---|---|---|---|---|
| `query(...)` | Yes, with the caller's access, and it counts as a read | Yes, the same | Yes | Refused when you save it |
| A function marked as calling an outside service | No | Only one that carries the mark itself | Yes | Refused when you save it |

A refusal has to look through the functions that are called. In Go the list of functions an expression uses leaves out `dataset::query`, so don't copy that (P13).

### What the host can do

| The host can | How it behaves |
|---|---|
| Hand in values by name | A name that isn't known is ignored |
| Supply `global` | Read-only |
| Register functions, native or in DTL | Native ones say how many arguments they take. DTL ones are checked when they're registered |
| Load functions on demand | It's asked once for a name nobody has registered *(read)* |
| Limit what a function may do | A hook runs each time execution enters a named function, and can narrow what the host allows from there on. A lambda keeps the allowance of the place it was written *(read)* |
| Ask which names an expression uses | A sorted list of names that aren't bound inside it. For `user.site.id` that's `user`. `global` isn't in it |
| Ask which functions it uses | See above |
| Collect `DEBUG` and `PRINT` output | Each call adds one entry with its values, and a label when `DEBUG` gets a text first and more after it. It returns its last argument. Any capitals work: `print`, `Debug`. At most 1,000 entries are kept, and the rest are dropped without a word. The output is there after an error as well |

In Go `$name` is missing from the list of names. It should be in the crate's, marked as a parameter (P13).

### Checking before running

Reading (`parse`) and checking (`check`) happen once, when an expression is compiled. Both report a line and a column. The first error wins.

The check finds unknown functions, the wrong number of arguments, names that don't exist (in a named function), a name declared twice, a `match` without `_`, nesting that's too deep, functions that were removed, and the type errors listed under Arithmetic.

In a standalone expression, unknown names are allowed, because the host fills them in. One that's never filled in is `undefined_var` while running.

Go adds "did you mean" to unknown names and functions. Its choice between equally close names changes from run to run. The crate has to sort them.

### Error kinds

An error has a stage, a kind, a position and a message. **The kind is what programs may rely on.** The words may change. Go has no kinds for errors while running, so the names below were given here, from its messages.

| Stage | Kind | When |
|---|---|---|
| parse | `syntax` | The text isn't DTL, or something is left over |
| parse, check | `too_deep` | Nested more than 256 levels |
| parse | `source_too_long` | Longer than the limit. New |
| check | `undefined_var` | A name that doesn't exist |
| check | `unknown_function` | A function that doesn't exist |
| check | `wrong_arity` | Too many or too few arguments |
| check | `type_mismatch` | Types that are known and don't go together |
| check | `duplicate_variable` | A name declared twice in one block |
| check | `match_not_exhaustive` | No arm for `_` |
| check | `deprecated_builtin` | `query_count`, `schema_get`, `schema_columns`, `schema_validate`, `http_get`, `http_post`, `pipeline_run`, `viz_transform` and `agent_call`, which were removed |
| save | `may_be_empty` | Lotaki only: say what empty means first |
| save | `not_allowed_here` | Lotaki only: `query` or an outside service in the wrong place |
| save | `not_stable` | Lotaki only: a clock or random function in the wrong place |
| save | `not_a_condition` | Lotaki only: a yes or no was needed |
| run | `undefined_var`, `unknown_function` | As above, when it couldn't be seen earlier |
| run | `not_comparable` | Ordering two values that have no order |
| run | `divide_by_zero` | |
| run | `overflow` | A whole number got too large. New |
| run | `no_field`, `not_indexable`, `wrong_index` | See Fields and indexes. The last is new |
| run | `wrong_type` | A function or a form got the wrong type |
| run | `not_a_function` | A lambda was needed |
| run | `wrong_record` | An argument doesn't fit its record type |
| run | `bad_value` | The type is right and the value can't be used, such as an unknown unit |
| run | `raised` | `raise` |
| run | `limit_time`, `limit_depth`, `limit_steps`, `limit_memory`, `limit_size` | See [Limits](#6-limits) |

Errors while running have no position in Go, and name Go's types (`cannot compare <nil> and int64`). In the crate every error has a position, and a message names DTL's types *(proposed, P12)*.

## 4. Where Rust differs

### Differences that are decided

The IDs are the ones the case files use.

| ID | Case | Go 1.6.0 | The crate | Inside Lotaki |
|---|---|---|---|---|
| D1 | Text left over after an expression or a statement | Ignored, or read as another statement | `syntax`, at the first leftover token. A correction only when it's certain | The same, when you save it |
| D2 | A text as the index of a list | The first entry | `wrong_index` | `type_mismatch` when you save it |
| D3 | A whole number gets too large | Wraps around | `overflow` *(proposed for the crate)* | `overflow` |
| D4 | Ordering when a value is empty: `price > 10` | `not_comparable` while running | As Go | `may_be_empty` when you save it. Write `(price ?? 0) > 10` |
| D5 | Arithmetic when a value is empty: `price + 1` | Empty counts as 0 | As Go | `may_be_empty` when you save it |
| D6 | Comparing two different types | `==` is false, ordering is `not_comparable` | As Go | `type_mismatch` when you save it. An int and a float still compare |
| D7 | Type annotations, and `price > "ten"` | Advice. Not checked | As Go | Checked against the real columns when you save it |
| D8 | Totals over no rows. Count and sum are 0, others empty | `avg([])`, `median([])` and others are `0.0`. `min([])` and `max([])` are `null` | As Go | `null`, for the functions listed below |
| D9 | Exact decimals | There are none | An added type | An added type, see below |
| D10 | `now()` twice | Each call reads the clock, so the times can differ | The host hands in the clock. One time for a whole evaluation | One time for the whole transaction |
| D11 | `query(...)` | Whatever the host supplies | As Go | In queries and saved functions, never in checks, bounds, rules, indexes or stored columns |
| D12 | Clock and random functions | Allowed anywhere | Allowed. Every function carries its mark, so a host can refuse | `not_stable` in checks, bounds, indexes and stored columns |
| D13 | Limits on time, memory, depth | Depth only. Time is off unless you set it | The host sets all of them | Always on |
| D14 | An access rule meets a fact that isn't there, or an error | No such thing | The host can ask for the three answers | Yes, no or unknown, see [Access rules](#5-access-rules) |
| D15 | A parameter that wasn't supplied | `undefined_var` while running | As Go | An error before it runs |
| D16 | Functions that reach the outside | Whatever the host supplies | As Go | Only what you've listed, and only in background jobs |
| D17 | Regular expressions, dates, number formatting | Go's libraries | The rules in this document. Piece 2.17 compares them | As the crate |

**About D8.** As settled in [languages.md](../languages.md), `dtl-lang` by default gives `0.0` over an empty list as Go 1.6.0 does (`null` for `min` and `max`), and one setting turns on Lotaki's rule, where totals other than counts and sums are `null` over no rows because an average of `0` for a site without measurements looks like a measurement. The functions that give `null` there are `avg`, `avg_by`, `median`, `percentile`, `quantile`, `stdev`, `variance`, `cv`, `moving_avg`, `ewma`, `covariance`, `correlation` and `z_score`. `outlier_bounds` and `linreg` keep their object, with empty fields. `sum`, `sum_by`, `sum_where`, `sum_squares` and every count stay 0.

### Differences that are proposed

| ID | Case | Go 1.6.0 | The crate and Lotaki | Why |
|---|---|---|---|---|
| P1 | Ordering whole numbers above 2 to the 53rd, with `<`, in `match`, in `sort` | Turned into floats, so two different numbers can count as the same | Exact | `==` is exact, and the indexes order them exactly. Otherwise a search through an index and one without it find different rows |
| P2 | `null`, a bool, `1.9`, a list, an object or a moment as the index of a list | Counted as a number | `wrong_index` | The same hole as D2 |
| P3 | `==`, `!=`, names, lists and objects as patterns | Never fit a bool, `null`, a list or an object | Equality | `when != null` that never fits is a trap |
| P4 | Turning a function into text | Memory addresses | `wrong_type` | It can't be the same twice, and it leaks |
| P5 | `base64_decode` and `hex_decode` of bytes that aren't UTF-8 | A text with broken bytes | `bad_value` | A Rust text can't hold them |
| P6 | Dates outside the years 1 to 9999, and `as_int` of a float or text that doesn't fit | Wrong dates. The largest number on one kind of processor, something else on another *(the second was read)* | `bad_value` for dates, `overflow` for numbers | |
| P7 | `seq` with more than 10,000 entries | Cut to 10,000 without a word | `limit_size` | `range` gives an error for its own limit |
| P8 | A lambda parameter that gets no argument | Reads a name from outside if it has the same name | Always `undefined_var` | |
| P9 | A text over 16 MiB from `replace` or `regex::replace`, which have no check | Allowed | `limit_size` everywhere | |
| P10 | A time with an offset equal to the server's own, plus a day or a month | Follows the server's daylight saving, so the answer depends on where the server stands | An offset stays an offset. Only `dt_in_zone` brings in a zone | Two servers would store different values |
| P11 | The last digit of floats | Differs between ARM and Intel processors | One answer everywhere, see below | Same reason |
| P12 | Errors while running | No position, Go's type names | A position and DTL's type names | |
| P13 | Asking which names and functions an expression uses | Leaves out `$names` and `dataset::query` | Has both | Lotaki refuses `query` by this list |

Two bugs in 1.6.0 are fixed on the branch, and the crate follows the branch:

| ID | Case | Go 1.6.0 | Branch and crate |
|---|---|---|---|
| G1 | Two `{ }` parts next to each other: `"{first}{last}"` | The text ends after the first | Both |
| G2 | A comment that ends in a lone `\r` | Swallows the next line | Ends there |

**About P11.** Compiled for ARM, Go merges `x * y + z` into one step with one rounding. For Intel it doesn't. Building the library both ways on one machine gave different last digits in `linreg`, `percentile`, `correlation`, `ewma`, `covariance`, `sum_squares`, `variance`, `outlier_bounds`, `lerp`, `stdev`, `cv`, `z_score`, `hypot`, `tan`, `sin` and `histogram`. No Intel machine was used. The crate must never merge these steps, and must use its own `sin`, `exp`, `log` and `pow` from one Rust library, not the operating system's. Cases with such a value have a `close` mark, and the difference may be one part in 10 to the 12th.

### Types inside Lotaki

*(proposed, except where a row above decides it)* A column has a type and may or may not be empty. Every expression gets a type in the same way, written here as `int`, or `int?` when it may be empty.

- **An empty value has to be dealt with before** an ordering, arithmetic, `in` on its right side, and a condition. `==`, `!=`, `??`, `is_null`, `is_blank`, `coalesce`, `default` and `if x == null then ... else ...` deal with it.
- **A condition has to be a bool** in `if`, `and`, `or`, `not`, `filter`, in an access rule, a check and a filter: `not_a_condition`. The crate goes by what counts as true. In a rule that's how `role`, a text, would let a guest in.
- `in` needs a list or an object on the right, with entries of a type that can equal the left side.
- `+` joins two texts or adds two numbers. Use `++` to join a text with something else.
- A moment minus a moment, a list plus a list, and the like are `type_mismatch`. Use `diff`, `duration_between` and `concat`.
- A `match` still needs `_`.
- JSON columns hold any type, so these checks happen while running, with the crate's rules. **Except in an access rule,** which has [stricter rules](#values-out-of-json-in-an-access-rule). By the crate's rules the text `"false"` counts as true and would open the row *(proposed)*.
- UUID, date and bytes columns have no DTL type. A UUID and a date compare with their own kind and with a text written in the expression, which is checked when you save it. Bytes can only be compared with `==` and measured with `len`. In the crate the host hands them in as texts.

**Exact decimals.** `type_of` says `"decimal"`.

- `+`, `-`, `*` with a decimal or an int give a decimal. `==` and ordering work between decimals and ints, exactly.
- `/` gives a decimal with as many digits after the point as the column type allows, rounded half away from zero, as `round` does.
- A decimal together with a float is `type_mismatch`, because the float has already lost the exact value. Convert one with `as_float`. A number written in the expression, such as `1.5`, is read as a decimal when the other side is one.
- `sum`, `min` and `max` of decimals are decimals. As text it has all its digits, without an exponent.
- The largest size and the number of digits are settled with the column type in piece 1.8.

## 5. Access rules

This section is about access rules only *(decided, details proposed)*. Filters, checks and computed columns use the ordinary two answers.

### Three answers

An access rule ends in **yes**, **no** or **unknown**. Unknown never opens anything.

- A table opens when at least one `allow` rule says yes and every `require` rule says yes.
- `not unknown` is unknown. Without that, `require not person.blocked` would let somebody in because the block couldn't be found.
- When you ask why, an administrator sees what couldn't be found out.

**What makes a value unknown:**

| Cause | Which value |
|---|---|
| The person doesn't have the fact | That fact |
| The value was erased | That column |
| A chain of links is longer than 32 | The answer about the chain |
| The clock is in doubt | `now()`, `today()`, `time::now()`, and a role or share with a start or an end |
| A plugin the rule needs is missing | What it would have answered |
| The task didn't say what it's for | `purpose` |
| An error while the rule runs, `raise` included | The smallest part that failed |
| A limit is reached | The whole rule |

**A column that's really empty isn't unknown.** It's `null`, and `null` has clear answers: `site == null` is yes. The same goes for a list that has no entries.

A missing fact isn't `null` either, even though the person's record has no such field. So `person.level ?? 0` stays unknown. If it became 0, a rule with `not` around it would open.

Some facts are always there, such as the person's ID and tenant. The schema lists which facts can be missing.

### How unknown moves

One rule covers most of it: **anything worked out from an unknown is unknown.** That holds for comparisons, arithmetic, texts, `==` with itself, `is_null`, `coalesce` and every other function. These are the exceptions, because the answer is certain whatever the value is.

In the tables, Y is yes, N is no and ? is unknown.

**`a and b`**, `a` down, `b` across:

|  | Y | N | ? |
|---|---|---|---|
| **Y** | Y | N | ? |
| **N** | N | N | N |
| **?** | ? | N | ? |

**`a or b`**, `a` down, `b` across:

|  | Y | N | ? |
|---|---|---|---|
| **Y** | Y | Y | Y |
| **N** | Y | N | ? |
| **?** | Y | ? | ? |

**`not a`** (and `!a`):

| Y | N | ? |
|---|---|---|
| N | Y | ? |

**Comparisons.** `null` is a column that's empty, 1 and 2 stand for any two values in that order:

| Left | Right | `==` | `!=` | `<` | `<=` | `>` | `>=` |
|---|---|---|---|---|---|---|---|
| 1 | 1 | Y | N | N | Y | N | Y |
| 1 | 2 | N | Y | Y | Y | N | N |
| 1 | ? | ? | ? | ? | ? | ? | ? |
| ? | 1 | ? | ? | ? | ? | ? | ? |
| ? | ? | ? | ? | ? | ? | ? | ? |
| ? | the same ? | ? | ? | ? | ? | ? | ? |
| `null` | 1 | N | Y | ? | ? | ? | ? |

`null == null` is yes and `null != null` is no. `?` against `null` is unknown for both. Ordering a `null` is an error, so unknown. With a schema that's refused when you save it.

**`x in [a, b]`**, where each entry is equal to `x`, different, or unknown:

| `a` | `b` equal | `b` different | `b` ? |
|---|---|---|---|
| equal | Y | Y | Y |
| different | Y | N | ? |
| ? | Y | ? | ? |

When `x` itself is unknown, or the whole list is, the answer is unknown, even for an empty list. `x in []` is no. **`x in null` is unknown,** and so is `x in` anything that isn't a list. Outside access rules both are no. With a no, `not x in data.flags` would open every row without flags.

#### Values out of JSON in an access rule

*(proposed)* The schema doesn't know what's in a JSON column, so the place decides what a value has to be. If it's something else, the answer is unknown. Nothing is converted.

| Place | It has to be |
|---|---|
| A condition, `and`, `or`, `not`, `if` | A bool |
| `==` and `!=` | Of the other side's type, or empty |
| `<` and the other orderings | Of the other side's type |
| Arithmetic | A number |
| Right of `in` | A list |
| Left of `in` | Of the type of the entries, each one by itself |
| `??`, `coalesce`, `default`, `is_null`, `is_blank`, `type_of`, `is empty` | Anything, or nothing |
| `lower`, `upper`, `trim`, `contains`, `starts_with`, `ends_with` | A text, for each argument |
| `len` | A text or a list |
| `some`, `every`, `includes`, `count_where` | A list, and its entries are values out of JSON again |
| `has_key` | An object |
| `as_int`, `as_float` | A number or a text |
| `as_string` | A text, a number or a bool |
| `as_bool` | A bool |

A value out of JSON in any other function is `type_mismatch` when you save the schema. So is one that comes back from `path::get` or a lambda and goes on into another function. If a rule needs more than this, give the value a column of its own.

**`a ?? b`**. An unknown isn't empty, so `b` never replaces it:

| `a` | Result |
|---|---|
| Y, N or any other value | `a` |
| `null` | `b`, which may be Y, N or ? |
| ? | ? |

**`if c then a else b`**. All 27 combinations:

| `c` | `a` | `b` = Y | `b` = N | `b` = ? |
|---|---|---|---|---|
| Y | Y | Y | Y | Y |
| Y | N | N | N | N |
| Y | ? | ? | ? | ? |
| N | Y | Y | N | ? |
| N | N | Y | N | ? |
| N | ? | Y | N | ? |
| ? | Y | ? | ? | ? |
| ? | N | ? | ? | ? |
| ? | ? | ? | ? | ? |

Without `else`, a no gives `null`, which ends as no.

**`match`**:

| What happens | Result |
|---|---|
| The value being matched is unknown | ?, even if the first arm is `_` |
| An arm fits before any unknown pattern is reached | That arm's result, which may be ? |
| An unknown pattern is reached | ? |
| An unknown result in an arm that isn't chosen | It doesn't matter |

**Lists and objects** can hold an unknown. Reading an entry or a field that's known gives a known value. Comparing the whole list, measuring it, or handing it to a function gives unknown.

**`some` and `every`** work like a chain of `or` and of `and`. `some(xs, f)` is yes when one entry says yes, even next to an unknown. `filter`, `count_where` and all other functions that take a lambda give unknown as soon as the lambda does.

**`let`** carries an unknown along. One that's never used does no harm.

**`try`** catches errors as usual and never an unknown. Inside a `try` an error behaves as in Go, so `try (1 / 0 > 1 or a) catch false` is no even when `a` is yes. Outside a `try`, `1 / 0 > 1 or a` is yes when `a` is.

**Running order.** `and` and `or` may stop early when the left side settles it. When it's unknown the right side has to run. An answer never depends on the order of the two sides, except when a limit is reached.

**The end of a rule.** A rule has to be a bool when you save it. If it gives `null` through an `if` without `else`, that's no.

`if` with an unknown condition is unknown even when both branches agree, and so is a list that can't have the value in it because it's empty. A cleverer rule would open a little more and be harder to explain. It's never wrong to be stricter here.

### Checks aren't rules

A check on a row has two answers. False or an error refuses the write. A check that reads an erased value is skipped.

## 6. Limits

| Limit | Go 1.6.0 | The crate's default *(proposed)* | Lotaki *(proposed)* | Error |
|---|---|---|---|---|
| Length of the source | None | 1 MiB | 64 KiB | `source_too_long` |
| Nesting of expressions and types | 256 | 256 | 256 | `too_deep` |
| Operators in a row, such as `a or b or ...` | 256 values, because each one nests | 256 | 256 | `too_deep` |
| Texts inside texts | 64 | 64 | 64 | `too_deep` |
| Calls inside calls | 1,000 by default, or what the host sets | 1,000 | 1,000 | `limit_depth` |
| Steps | None that a host can set | None | 1 million for one row, 100 million for a saved function | `limit_steps` |
| Time | Off unless the host sets it | Off | What's left of the request | `limit_time` |
| Memory in use at once | None | None | 16 MiB for one row, 256 MiB for a saved function | `limit_memory` |
| One text | 16 MiB, in most places | 16 MiB everywhere | The same | `limit_size` |
| One list, from `range`, spread, `concat`, `append`, `flat_map` | 10 million entries | The same everywhere | The same | `limit_size` |
| `seq` | 10,000 entries, cut | 10 million, then an error | The same | `limit_size` |
| `windows` | 10 million places in all | The same | The same | `limit_size` |
| `histogram` | 10,000 bins | The same | The same | `limit_size` |
| Depth of JSON, and of paths in `path::` and `deep_merge` | 64 | The same | The same | `limit_size` |
| Decimals in `format_number` and `format_percent` | 100 | The same | The same | `limit_size` |
| Indent in `json::stringify` | 32 | The same | The same | `limit_size` |
| `DEBUG` and `PRINT` | 1,000 entries, the rest dropped | The same, and the host can see how many were dropped | The same | None |

The numbers for steps and memory are guesses until piece 2.6 measures them.

- **Checks, rules, indexes and stored columns count steps and never look at a clock.** With a time limit, a slow moment could refuse a write that would be fine a second later, and a copy of the database could come to a different answer than the original.
- One step is one operation in the compiled form. A function that goes through a list also counts one step per entry, or a single call could run for seconds. Go checks the time at the first step and then every 256 steps, and never inside a built-in function *(read)*.
- Reading a source has to take time in line with its length. The Go branch still needs about 2 seconds to refuse a source of 58 KB, because it judges corrections. Put a test on that.
- Memory counts what the values take, at the moment they're made. Test it with `repeat`, `range`, spread and `reduce` that doubles a list.
- `limit_time`, `limit_depth`, `limit_steps` and `limit_memory` can't be caught by `try`. `limit_size` can.

## 7. The standard library

### How many there are

There are **224 functions and 40 other names**, 264 names in all, so the plan is right. A small Go program printed every entry of `stdlib.Shared()` with its name, number of arguments and description. A second script counted the `alias(...)` lines in the source. Each of those 40 names was found in the first list, and no two of the remaining 224 share the same code. Some of them still do the same thing under two names, such as `as_string` and `to_string`, `now` and `time::now`, or `time_bucket` and `start_of`.

`DEBUG` and `PRINT` are among the 224. `dataset::query` isn't, because the host supplies it.

`system::` names are old spellings. There are 34 of them. The other six have no prefix: `to_int`, `to_float`, `to_bool`, `to_date`, `to_datetime` and `format`.

### Rules that hold for all of them

- **Too many or too few arguments** is `wrong_arity`, found before running. `DEBUG` and `PRINT` accept any number.
- **A function that takes a text** turns whatever it gets into text first, so `upper(null)` is `""` and `len` is one of the few that don't. **One that takes a number** counts other things as arithmetic does: a bool is 1 or 0 and everything else is 0. `sqrt("4")` is `0.0`. A number with a fraction is cut where a whole one is needed.
- **One that takes a list** either fails with `wrong_type` or gives an empty answer. Which one it does isn't consistent, so look at the table.
- **One that takes a moment** also accepts a text. These are tried in order, written here for 2 January 2006: RFC 3339 with or without a fraction, `2006-01-02T15:04:05`, `2006-01-02T15:04` with or without an offset, `2006-01-02`, `2006-01-02 15:04:05`, `01/02/2006` (month first), `02/01/2006`, `02-Jan-2006`, `Jan 2, 2006` and `January 2, 2006` *(the list was read, and most of its entries were run)*. **Month first means that `01/02/2026` is 2 January and `13/02/2026` is 13 February.** `as_datetime` stops after `2006-01-02`. Without an offset it's UTC.
- **One that takes a lambda** goes by what counts as true. An error inside the lambda stops it.
- **Order.** Objects are gone through by key. `sort`, `sort_by`, `min` and `max` put numbers and bools first, then texts, then moments, then everything else in its original order, then `null`. NaN counts as the smallest number, so `min([1, as_float("nan")])` is NaN. `null` stays last with `"desc"`. Sorting is stable. Only `"desc"` in lower case reverses it, and any other word is ignored.
- **Numbers come back as floats** more often than you'd expect: `sum`, `max`, `min`, `round`, `floor`, `ceil`, `trunc`, `sign`, `clamp` and `mod` always give one for numbers.
- **Upper and lower case** change one code point into one other, with the simple mappings of Unicode 17. `upper("straße")` is `"STRAßE"`, `lower("ΑΣ")` is `"ασ"`, and `lower("İ")` is `"i"`. **Rust's own `to_uppercase` and `to_lowercase` give other answers**, so don't use them on whole texts.
- **Regular expressions** use RE2's syntax: no look-around and no back-references. `\w`, `\d` and `\b` know only ASCII, and `.` doesn't match a line break. Rust's `regex` crate treats `\w` as Unicode unless you turn that off. In a replacement, `$1x` means the group called `1x`, so write `${1}x`, with the brace escaped in a DTL text: `"$\{1}x"`.

### Stable, clock and random

| Mark | How many | Which |
|---|---|---|
| Stable | 218 | All others |
| Clock | 3 | `now`, `today`, `time::now` |
| Random | 3 | `random`, `random_int`, `id::uuid` |

A stable function can still give another answer after an upgrade. These depend on data that changes, so an index that uses them has to remember the version:

- Time zone data: `dt_in_zone`, and every date function on a moment that has a named zone.
- Unicode tables: `upper`, `lower`, `capitalize`, `title_case`, the other `_case` functions, `slugify`, `trim` and its relatives, `is_blank`, `word_count`, `normalize_space` and `regex::`.

### The table

It's built by a script from the registry and from the cases. "Empty input" is what comes back when the first argument is `null`, `""` or `[]` and the others are ordinary. "Errors" lists the kinds that came up in the cases, besides `wrong_arity`. Every function listed was run with an ordinary input, with each argument in turn replaced by `null`, `""`, `[]`, `{}`, `"abc"`, `true` and `-1.5`, and with the wrong number of arguments.


#### Conversions and basics (25)

| Function | Other names | What it does | Empty input: `null`, `""`, `[]` | Errors | Mark |
|---|---|---|---|---|---|
| `DEBUG(x, ...) -> any` |  | Records its arguments and returns the last one | All: `2` | None | Stable |
| `PRINT(x, ...) -> any` |  | The same as `DEBUG`, without a label | All: `1` | None | Stable |
| `abs(x) -> number` |  | Absolute value. An int stays an int, and the smallest int becomes a float | All: `0.0` | None | Stable |
| `as_bool(x) -> bool` | `to_bool` | By what counts as true, so `"false"` is true | All: `false` | None | Stable |
| `as_datetime(x, format?) -> datetime` | `to_date`, `to_datetime` | Parses a string or timestamp into a datetime | error `wrong_type`, error `bad_value`, error `wrong_type` | `bad_value`, `wrong_type` | Stable |
| `as_float(x) -> float` | `to_float` | Accepts `"inf"`, `"nan"`, `"0x1p4"` and `"1_0"` too | `0.0`, error `bad_value`, `0.0` | `bad_value` | Stable |
| `as_int(x) -> int` | `to_int` | Cuts off a fraction. Accepts `"1.5"`, `"1e3"` and `"1_000"`, not `" 7 "` or `"0x10"` | `0`, error `bad_value`, `0` | `bad_value` | Stable |
| `as_string(x) -> string` |  | The same as `to_string` | `""`, `""`, `"[]"` | None | Stable |
| `ceil(x) -> float` |  | Rounds up to the nearest whole number | All: `0.0` | None | Stable |
| `coalesce(a, b, ...) -> any` |  | First argument that is not null; null when every argument is null | `2`, `""`, `[]` | None | Stable |
| `default(x, fallback) -> any` |  | fallback when x is blank (see is_blank), otherwise x | All: `"x"` | None | Stable |
| `floor(x) -> float` |  | Rounds down to the nearest whole number | All: `0.0` | None | Stable |
| `is_blank(x) -> bool` |  | True when x is null, an empty or whitespace-only string, or an empty array or object | All: `true` | None | Stable |
| `is_null(x) -> bool` |  | True when x is null | `true`, `false`, `false` | None | Stable |
| `is_number(x) -> bool` |  | True when x is an int or non-NaN float | All: `false` | None | Stable |
| `len(x) -> int` |  | Characters in a text, entries in a list, keys in an object | All: `0` | `wrong_type` | Stable |
| `log(x) -> float` |  | Natural logarithm. Errors on non-positive input | All: error `bad_value` | `bad_value` | Stable |
| `log10(x) -> float` |  | Base-10 logarithm. Errors on non-positive input | All: error `bad_value` | `bad_value` | Stable |
| `now() -> datetime` |  | Current UTC date and time | Takes nothing | None | Clock |
| `power(base, exp) -> float` |  | base raised to the power of exp | All: `0.0` | None | Stable |
| `round(x, decimals?) -> float` |  | Rounds half away from zero. Always a float | All: `0.0` | None | Stable |
| `sqrt(x) -> float` |  | Square root. Errors on negative input | All: `0.0` | `bad_value` | Stable |
| `to_string(x) -> string` |  | See Turning a value into text | `""`, `""`, `"[]"` | None | Stable |
| `today() -> datetime` |  | Today's date at UTC midnight | Takes nothing | None | Clock |
| `type_of(x) -> string` |  | The name of the type. A lambda is `"unknown"` | `"null"`, `"string"`, `"array"` | None | Stable |

#### Numbers (21)

| Function | Other names | What it does | Empty input: `null`, `""`, `[]` | Errors | Mark |
|---|---|---|---|---|---|
| `atan2(y, x) -> float` |  | Angle in radians from the positive x-axis to the point (x, y) | All: `0.0` | None | Stable |
| `clamp(value, min, max) -> float` | `system::math::clamp` | Keeps a number between min and max, as a float | All: `0.0` | None | Stable |
| `cos(x) -> float` |  | Cosine of x, in radians | All: `1.0` | None | Stable |
| `ewma(values, alpha?) -> float` | `system::math::ewma` | Exponentially weighted moving average (default alpha 0.3) | All: `0.0` | None | Stable |
| `exp(x) -> float` |  | e raised to the power of x | All: `1.0` | None | Stable |
| `gcd(a, b) -> int` |  | Greatest common divisor of two integers | All: `18` | None | Stable |
| `hypot(a, b) -> float` |  | Length of the hypotenuse, without intermediate overflow | All: `4.0` | None | Stable |
| `is_finite(x) -> bool` |  | Whether the value is neither infinite nor not-a-number | All: `false` | None | Stable |
| `is_nan(x) -> bool` |  | Whether the value is the floating-point not-a-number | All: `false` | None | Stable |
| `lcm(a, b) -> int` |  | Least common multiple of two integers; 0 when either is 0 | All: `0` | `bad_value` | Stable |
| `lerp(a, b, t) -> float` | `system::math::lerp` | Linear interpolation between a and b at position t | All: `5.0` | None | Stable |
| `log2(x) -> float` |  | Base-2 logarithm. Errors on non-positive input | All: error `bad_value` | `bad_value` | Stable |
| `mod(a, b) -> float` |  | Remainder of a divided by b, taking the sign of a. Errors when b is zero | All: `0.0` | `divide_by_zero` | Stable |
| `moving_avg(values, window) -> float` | `system::math::moving_avg` | Mean of the last `window` values; uses every value when the window exceeds the array | All: `0.0` | None | Stable |
| `normalize(value, min, max) -> float` | `system::math::normalize` | Scales value into 0..1 across the range; 0 when min equals max | All: `0.0` | None | Stable |
| `random() -> float` |  | Random number in [0, 1). Not suitable for security purposes | Takes nothing | None | Random |
| `random_int(min, max) -> int` |  | A whole number from min to max, both included. Gives min when max is not larger | `null` counts as 0 | None | Random |
| `sign(x) -> float` |  | -1 when negative, 1 when positive, 0 when zero | All: `0.0` | None | Stable |
| `sin(x) -> float` |  | Sine of x, in radians | All: `0.0` | None | Stable |
| `tan(x) -> float` |  | Tangent of x, in radians | All: `0.0` | None | Stable |
| `trunc(x) -> float` |  | Discards the fractional part, rounding toward zero | All: `0.0` | None | Stable |

#### Statistics (9)

| Function | Other names | What it does | Empty input: `null`, `""`, `[]` | Errors | Mark |
|---|---|---|---|---|---|
| `correlation(xs, ys) -> float` | `system::stats::correlation` | Pearson correlation coefficient. Compares up to the shorter array's length | All: `0.0` | None | Stable |
| `covariance(xs, ys) -> float` |  | Population covariance, compared up to the shorter array's length | All: `0.0` | None | Stable |
| `cv(values) -> float` |  | Coefficient of variation: standard deviation over the mean. 0 when the mean is 0 | All: `0.0` | None | Stable |
| `linreg(xs, ys) -> object` |  | Least-squares fit as {slope, intercept, r2} | All: `{intercept: 0.0, r2: 0.0, slope: 0.0}` | None | Stable |
| `mode(values) -> any` |  | Most frequent value; the smallest of them when tied, null when empty | All: `null` | None | Stable |
| `outlier_bounds(values, factor?) -> object` | `system::stats::outlier_bounds` | Tukey fences as {lower, upper}, using factor x IQR (default 1.5) | All: `{lower: 0.0, upper: 0.0}` | None | Stable |
| `quantile(values, q) -> float` |  | Value at quantile q, given as a fraction from 0 to 1 | All: `0.0` | None | Stable |
| `sum_squares(values) -> float` |  | Sum of squared deviations from the mean | All: `0.0` | None | Stable |
| `z_score(value, values) -> float` | `system::stats::z_score` | Standard deviations between value and the mean of values; 0 when values is empty or has no spread | All: `-2.23606797749979` | None | Stable |

#### Texts (42)

| Function | Other names | What it does | Empty input: `null`, `""`, `[]` | Errors | Mark |
|---|---|---|---|---|---|
| `camel_case(s) -> string` |  | Converts to camelCase | All: `""` | None | Stable |
| `capitalize(s) -> string` | `system::text::capitalize` | Uppercases the first letter | `""`, `""`, `"[]"` | None | Stable |
| `char_at(s, i) -> string` |  | Character at position i, or an empty string when out of range | `""`, `""`, `"]"` | None | Stable |
| `contains(s, substr) -> bool` |  | Is the second text in the first. With a list first: is the value one of its entries. An object is turned into text | All: `false` | None | Stable |
| `count_occurrences(s, substr) -> int` |  | Number of non-overlapping occurrences | All: `0` | None | Stable |
| `ends_with(s, suffix) -> bool` | `system::text::ends_with` | Whether s ends with suffix | All: `false` | None | Stable |
| `extract_number(s) -> float` | `system::text::extract_number` | First number in the text, without its sign, or `null` | All: `null` | None | Stable |
| `format_currency(n, currency?, locale?) -> string` | `system::formatting::format_currency` | Formats a number as currency (USD, EUR, GBP, ...) | All: `"€0.00"` | None | Stable |
| `format_number(n, decimals?, separator?) -> string` | `system::formatting::format_number` | Formats a number with a thousands separator (default ',') | All: `"0.0"` | `limit_size` | Stable |
| `format_percent(n, decimals?) -> string` | `system::formatting::format_percent` | As a percentage. Multiplies by 100 only from -1 to 1, both left out | All: `"0.0%"` | `limit_size` | Stable |
| `index_of(s, substr) -> int` |  | Position of the first match, or -1. Works on texts and lists | All: `-1` | None | Stable |
| `join(arr, sep) -> string` |  | Joins array elements with a separator | All: `""` | `limit_size` | Stable |
| `kebab_case(s) -> string` |  | Converts to kebab-case | All: `""` | None | Stable |
| `last_index_of(s, substr) -> int` |  | Character position of the last occurrence, or -1 | All: `-1` | None | Stable |
| `left(s, n) -> string` |  | First n characters | `""`, `""`, `"[]"` | None | Stable |
| `lines(s) -> string[]` |  | Splits on line breaks, handling both LF and CRLF | `[]`, `[]`, `["[]"]` | None | Stable |
| `lower(s) -> string` |  | Converts to lowercase | `""`, `""`, `"[]"` | None | Stable |
| `mask(s, keep_last?, char?) -> string` |  | Hides all but the last characters (4 unless given). A shorter text is hidden whole | `""`, `""`, `"**"` | None | Stable |
| `match_regex(s, pattern) -> string[]` |  | Every match of pattern in s. Legacy spelling of regex::find_all | All: `[]` | `bad_value` | Stable |
| `normalize_space(s) -> string` |  | Trims and collapses every internal whitespace run to a single space | `""`, `""`, `"[]"` | None | Stable |
| `pad_left(s, length, char?) -> string` | `system::text::pad_left` | Fills up the start to a length. **Cuts a longer text**, keeping its end | `"000"`, `"000"`, `"0[]"` | `limit_size` | Stable |
| `pad_right(s, length, char?) -> string` | `system::text::pad_right` | Fills up the end to a length. **Cuts a longer text**, keeping its start | `"000"`, `"000"`, `"[]0"` | `limit_size` | Stable |
| `pascal_case(s) -> string` |  | Converts to PascalCase | All: `""` | None | Stable |
| `repeat(s, n) -> string` |  | Concatenates n copies of s | `""`, `""`, `"[][][]"` | `limit_size` | Stable |
| `replace(s, old, new) -> string` |  | Replaces every occurrence of old with new | `""`, `""`, `"[]"` | None | Stable |
| `reverse_text(s) -> string` |  | Reverses the string, preserving multi-byte characters | `""`, `""`, `"]["` | None | Stable |
| `right(s, n) -> string` |  | Last n characters | `""`, `""`, `"[]"` | None | Stable |
| `slugify(s) -> string` | `system::text::slugify` | A slug for a URL. Letters that are not ASCII are dropped | All: `""` | None | Stable |
| `snake_case(s) -> string` |  | Converts to snake_case | All: `""` | None | Stable |
| `split(s, sep) -> string[]` |  | Cuts at a separator. An empty one gives single characters | `[""]`, `[""]`, `["[]"]` | None | Stable |
| `starts_with(s, prefix) -> bool` |  | Whether s begins with prefix | All: `false` | None | Stable |
| `strip_prefix(s, prefix) -> string` |  | Removes prefix when present, otherwise returns s unchanged | `""`, `""`, `"[]"` | None | Stable |
| `strip_suffix(s, suffix) -> string` |  | Removes suffix when present, otherwise returns s unchanged | `""`, `""`, `"[]"` | None | Stable |
| `substr(s, start, length?) -> string` |  | Substring from start, measured in characters. Runs to the end when length is omitted | `""`, `""`, `"]"` | None | Stable |
| `title_case(s) -> string` | `system::text::title_case` | Uppercases the first letter of each word | `""`, `""`, `"[]"` | None | Stable |
| `trim(s) -> string` |  | Removes leading and trailing whitespace | `""`, `""`, `"[]"` | None | Stable |
| `trim_chars(s, chars) -> string` |  | Removes any of the given characters from both ends | `""`, `""`, `"[]"` | None | Stable |
| `trim_end(s) -> string` |  | Removes trailing whitespace | `""`, `""`, `"[]"` | None | Stable |
| `trim_start(s) -> string` |  | Removes leading whitespace | `""`, `""`, `"[]"` | None | Stable |
| `truncate(s, length, suffix?) -> string` | `system::text::truncate` | Shortens to a length, with a suffix (`...` unless given). The result can be longer than the length when the suffix is | `""`, `""`, `"[]"` | None | Stable |
| `upper(s) -> string` |  | Converts to UPPERCASE | `""`, `""`, `"[]"` | None | Stable |
| `word_count(s) -> int` |  | Number of whitespace-separated words | `0`, `0`, `1` | None | Stable |

#### Lists (56)

| Function | Other names | What it does | Empty input: `null`, `""`, `[]` | Errors | Mark |
|---|---|---|---|---|---|
| `append(arr, item, ...) -> array` |  | Copy of arr with one or more items added at the end | error `wrong_type`, error `wrong_type`, `[2, 3]` | `wrong_type` | Stable |
| `avg(arr) -> float` |  | Arithmetic mean | All: `0.0` | None | Stable |
| `avg_by(arr, fn) -> float` |  | Averages fn's result over every element; 0 when empty | error `wrong_type`, error `wrong_type`, `0.0` | `not_a_function`, `wrong_type` | Stable |
| `chunk(arr, size) -> array` |  | Splits into consecutive chunks of at most size | error `wrong_type`, error `wrong_type`, `[]` | `wrong_type` | Stable |
| `compact(arr) -> array` |  | Removes null elements | error `wrong_type`, error `wrong_type`, `[]` | `wrong_type` | Stable |
| `concat(a, b, ...) -> array` |  | Concatenates arrays end to end | error `wrong_type`, error `wrong_type`, `[2, 3]` | `wrong_type` | Stable |
| `count(arr) -> int` |  | Number of entries. 1 for a text that is not empty, and the number of keys for an object | `0`, `1`, `0` | None | Stable |
| `count_by(arr, fn) -> object` |  | Counts elements per fn result | error `wrong_type`, error `wrong_type`, `{}` | `not_a_function`, `wrong_type` | Stable |
| `count_where(arr, fn) -> int` |  | Number of elements for which fn returns true | All: `0` | `not_a_function` | Stable |
| `difference(a, b) -> array` |  | Elements of a that are not in b, without duplicates | error `wrong_type`, error `wrong_type`, `[]` | `wrong_type` | Stable |
| `distinct_by(arr, fn) -> array` |  | Keeps the first element for each distinct fn result | error `wrong_type`, error `wrong_type`, `[]` | `not_a_function`, `wrong_type` | Stable |
| `drop_while(arr, fn) -> array` |  | Remaining elements after the leading run for which fn returns true | All: `[]` | `not_a_function` | Stable |
| `every(arr, fn) -> bool` | `system::collections::every` | Does the lambda say yes for all entries. True for an empty list, false for anything that is not a list | `false`, `false`, `true` | `not_a_function` | Stable |
| `filter(arr, fn) -> array` |  | Keeps the elements for which fn returns true | error `wrong_type`, error `wrong_type`, `[]` | `not_a_function`, `wrong_type` | Stable |
| `find(arr, fn) -> any` | `system::collections::find` | First element for which fn returns true, or null | All: `null` | `not_a_function` | Stable |
| `find_index(arr, fn) -> int` | `system::collections::find_index` | Index of the first match, or -1 | All: `-1` | `not_a_function` | Stable |
| `first(arr) -> any` |  | First element, or null when empty | All: `null` | None | Stable |
| `flat_map(arr, fn) -> array` |  | Applies fn to each element and concatenates the resulting arrays | error `wrong_type`, error `wrong_type`, `[]` | `not_a_function`, `wrong_type` | Stable |
| `flatten(arr) -> array` |  | Flattens one level of nesting | error `wrong_type`, error `wrong_type`, `[]` | `wrong_type` | Stable |
| `group_by(arr, fn) -> object` |  | Groups elements into arrays keyed by fn's result | error `wrong_type`, error `wrong_type`, `{}` | `not_a_function`, `wrong_type` | Stable |
| `head(arr, n) -> array` |  | First n elements | error `wrong_type`, error `wrong_type`, `[]` | `wrong_type` | Stable |
| `histogram(values, bins?) -> array` | `system::collections::histogram` | Counts in equal steps, as `{bin, count, range_start, range_end}`. 10 steps unless given | All: `[]` | `limit_size` | Stable |
| `includes(arr, value) -> bool` | `system::collections::includes` | Whether the value is present | All: `false` | None | Stable |
| `index_by(arr, fn) -> object` |  | Keys each element by fn's result. Later elements win on collision | error `wrong_type`, error `wrong_type`, `{}` | `not_a_function`, `wrong_type` | Stable |
| `intersection(a, b) -> array` |  | Elements present in both, order following a, without duplicates | error `wrong_type`, error `wrong_type`, `[]` | `wrong_type` | Stable |
| `last(arr) -> any` |  | Last element, or null when empty | All: `null` | None | Stable |
| `map(arr, fn) -> array` |  | Applies fn to every element | error `wrong_type`, error `wrong_type`, `[]` | `divide_by_zero`, `not_a_function`, `undefined_var`, `wrong_type` | Stable |
| `max(arr) or max(a, b, ...) -> float` |  | Largest value, as a float when it is a number. Texts and moments work too. `null` is skipped | `null`, `""`, `null` | None | Stable |
| `max_by(arr, fn) -> any` |  | Element with the largest fn result, or null when empty | error `wrong_type`, error `wrong_type`, `null` | `not_a_function`, `wrong_type` | Stable |
| `median(arr) -> float` |  | Middle value, averaging the two middle values when the count is even | All: `0.0` | None | Stable |
| `min(arr) or min(a, b, ...) -> float` |  | Smallest value, as a float when it is a number. Texts and moments work too. `null` is skipped | `null`, `""`, `null` | None | Stable |
| `min_by(arr, fn) -> any` |  | Element with the smallest fn result, or null when empty | error `wrong_type`, error `wrong_type`, `null` | `not_a_function`, `wrong_type` | Stable |
| `partition(arr, fn) -> array` |  | Splits into [matching, not_matching] in one pass | error `wrong_type`, error `wrong_type`, `[[], []]` | `not_a_function`, `wrong_type` | Stable |
| `percentile(arr, p) -> float` |  | Value at percentile p, clamped to 0..100 | All: `0.0` | None | Stable |
| `pluck(arr, key) -> array` |  | Collects one key from every object, skipping elements that lack it | error `wrong_type`, error `wrong_type`, `[]` | `wrong_type` | Stable |
| `range(end) or range(start, end) -> int[]` |  | Integers from start (default 0) up to but excluding end | All: `[0, 1, 2, 3, 4, 5]` | `limit_size` | Stable |
| `reduce(arr, init, fn) -> any` |  | Folds the array into a single value, starting from init | error `wrong_type`, error `wrong_type`, `0` | `not_a_function`, `undefined_var`, `wrong_type` | Stable |
| `reverse(arr) -> array` |  | Reverses element order | error `wrong_type`, error `wrong_type`, `[]` | `wrong_type` | Stable |
| `seq(end) or seq(start, end, step?) -> int[]` | `system::collections::seq` | Whole numbers from start to end, end left out. Goes down when start is larger. Cut at 10,000 entries (P7) | All: `[0, 3, 6, 9]` | `limit_size` | Stable |
| `slice(arr, start, end?) -> array` |  | From start up to end, end left out. Negative counts from the end | error `wrong_type`, error `wrong_type`, `[]` | `wrong_type` | Stable |
| `some(arr, fn) -> bool` | `system::collections::some` | Whether fn returns true for any element | All: `false` | `not_a_function` | Stable |
| `sort(arr, dir?) -> array` |  | Sorts upwards, or downwards with `"desc"`. See the rules above | error `wrong_type`, error `wrong_type`, `[]` | `wrong_type` | Stable |
| `sort_by(arr, key, dir?) -> array` |  | Sorts by a field name or by what a lambda returns for each element, descending when dir is 'desc'. Stable; nulls last | error `wrong_type`, error `wrong_type`, `[]` | `not_a_function`, `wrong_type` | Stable |
| `stdev(arr) -> float` |  | Standard deviation of the whole population | All: `0.0` | None | Stable |
| `sum(arr) -> float` |  | Adds up a list, always as a float. Entries count as in arithmetic, so a text is 0 and `true` is 1 | All: `0.0` | None | Stable |
| `sum_by(arr, fn) -> float` |  | Sums fn's result over every element | error `wrong_type`, error `wrong_type`, `0.0` | `not_a_function`, `wrong_type` | Stable |
| `sum_where(arr, fn) -> float` |  | Sum of the elements for which fn returns true | All: `0.0` | `not_a_function` | Stable |
| `tail(arr, n) -> array` |  | Last n elements | error `wrong_type`, error `wrong_type`, `[]` | `wrong_type` | Stable |
| `take_while(arr, fn) -> array` |  | Leading elements while fn returns true | All: `[]` | `not_a_function` | Stable |
| `top_n(arr, n, key?) -> array` | `system::collections::top_n` | The n entries with the largest number, or the largest number under `key`. Texts count as 0 | error `wrong_type`, error `wrong_type`, `[]` | `wrong_type` | Stable |
| `union(a, b) -> array` |  | Elements present in either, in first-seen order, without duplicates | error `wrong_type`, error `wrong_type`, `[2, 3]` | `wrong_type` | Stable |
| `unique(arr) -> array` |  | Removes duplicates, preserving first-seen order | error `wrong_type`, error `wrong_type`, `[]` | `wrong_type` | Stable |
| `unzip(arr) -> array` |  | Turns an array of pairs back into [firsts, seconds]. Inverse of zip | error `wrong_type`, error `wrong_type`, `[[], []]` | `wrong_type` | Stable |
| `variance(arr) -> float` |  | Variance of the whole population | All: `0.0` | None | Stable |
| `windows(arr, size) -> array` |  | Overlapping consecutive windows of the given size | error `wrong_type`, error `wrong_type`, `[]` | `limit_size`, `wrong_type` | Stable |
| `zip(a, b) -> array` |  | Pairs elements positionally, stopping at the shorter array | error `wrong_type`, error `wrong_type`, `[]` | `wrong_type` | Stable |

#### Objects and paths (17)

| Function | Other names | What it does | Empty input: `null`, `""`, `[]` | Errors | Mark |
|---|---|---|---|---|---|
| `deep_merge(a, b, ...) -> object` |  | Recursive merge; later values win. Nested objects merge, arrays are replaced | All: error `wrong_type` | `wrong_type` | Stable |
| `entries(obj) -> array` |  | Object as [{key, value}] pairs, ordered by sorted key | All: `[]` | None | Stable |
| `from_entries(arr) -> object` |  | An object from `{key, value}` entries. Others are skipped | All: `{}` | None | Stable |
| `has_key(obj, key) -> bool` |  | Is the key there, even with `null` in it | All: `false` | None | Stable |
| `invert(obj) -> object` |  | Swaps keys and values. Later keys win when values collide | All: `{}` | None | Stable |
| `keys(obj) -> string[]` |  | Object keys, sorted | All: `[]` | None | Stable |
| `map_keys(obj, fn) -> object` |  | Applies fn to every key, keeping the values | All: `{}` | `not_a_function` | Stable |
| `map_values(obj, fn) -> object` |  | Applies fn to every value, keeping the keys | All: `{}` | `not_a_function` | Stable |
| `merge(a, b, ...) -> object` |  | Later values win. One level deep | All: error `wrong_type` | `wrong_type` | Stable |
| `omit(obj, keys) -> object` |  | Removes the listed keys | All: `{}` | None | Stable |
| `path::delete(obj, path) -> object` |  | Copy of obj with the dotted path removed | `null`, `""`, `[]` | `limit_size` | Stable |
| `path::flatten(obj) -> object` |  | Flattens nested objects into a single level keyed by dotted path | All: `{}` | `limit_size` | Stable |
| `path::get(obj, path, default?) -> any` |  | The value at a path such as `a.0.b`, or the default when nothing is there | All: `null` | None | Stable |
| `path::has(obj, path) -> bool` |  | Whether the dotted path resolves to a value | All: `false` | None | Stable |
| `path::set(obj, path, value) -> object` |  | Copy of obj with the dotted path set, creating intermediate objects as needed | All: `{b: {d: {e: 9}}}` | None | Stable |
| `pick(obj, keys) -> object` |  | Keeps only the listed keys | All: `{}` | None | Stable |
| `values(obj) -> array` |  | Object values, ordered by sorted key | All: `[]` | None | Stable |

#### Dates (26)

| Function | Other names | What it does | Empty input: `null`, `""`, `[]` | Errors | Mark |
|---|---|---|---|---|---|
| `business_days_between(from, to) -> int` | `system::datetime::business_days_between` | Weekdays between two moments. 0 when the second is earlier | error `wrong_type`, error `bad_value`, error `wrong_type` | `bad_value`, `wrong_type` | Stable |
| `day(dt) -> int` |  | Day of the month, 1-31 | error `wrong_type`, error `bad_value`, error `wrong_type` | `bad_value`, `wrong_type` | Stable |
| `day_of_week(dt) -> int` |  | Day of the week, 0 for Sunday through 6 for Saturday | error `wrong_type`, error `bad_value`, error `wrong_type` | `bad_value`, `wrong_type` | Stable |
| `day_of_year(dt) -> int` |  | Day of the year, 1-366 | error `wrong_type`, error `bad_value`, error `wrong_type` | `bad_value`, `wrong_type` | Stable |
| `diff(from, to, unit) -> int` | `system::datetime::diff` | Whole seconds, minutes, hours or days between two moments, cut towards zero | error `wrong_type`, error `bad_value`, error `wrong_type` | `bad_value`, `wrong_type` | Stable |
| `dt_add(dt, amount, unit) -> datetime` | `system::datetime::add` | Adds seconds, minutes, hours, days, weeks, months or years. 31 January plus a month is 3 March | error `wrong_type`, error `bad_value`, error `wrong_type` | `bad_value`, `wrong_type` | Stable |
| `dt_format(dt, format) -> string` | `format`, `system::datetime::format` | Replaces `YYYY`, `YY`, `MM`, `DD`, `HH`, `mm`, `ss`. See open point 15 | error `wrong_type`, error `bad_value`, error `wrong_type` | `bad_value`, `wrong_type` | Stable |
| `dt_in_zone(dt, zone) -> datetime` |  | Same instant expressed in an IANA zone such as 'America/New_York' | error `wrong_type`, error `bad_value`, error `wrong_type` | `bad_value`, `wrong_type` | Stable |
| `dt_parse(s, format) -> datetime` |  | Parses a string using YYYY, MM, DD, HH, mm, ss tokens. Errors when it does not match | All: error `bad_value` | `bad_value` | Stable |
| `dt_subtract(dt, amount, unit) -> datetime` | `system::datetime::subtract` | Subtracts amount of unit: seconds, minutes, hours, days, weeks, months, years. Errors on an unknown unit | error `wrong_type`, error `bad_value`, error `wrong_type` | `bad_value`, `wrong_type` | Stable |
| `duration_between(from, to, unit) -> float` |  | Time between two moments as a float: millisecond, second, minute, hour, day or week | error `wrong_type`, error `bad_value`, error `wrong_type` | `bad_value`, `wrong_type` | Stable |
| `end_of(dt, unit) -> datetime` |  | Last nanosecond of the minute, hour, day, week, month or year | error `wrong_type`, error `bad_value`, error `wrong_type` | `bad_value`, `wrong_type` | Stable |
| `from_unix(seconds) -> datetime` |  | Datetime from seconds since the Unix epoch, in UTC | All: `1970-01-01T00:00:00Z` | None | Stable |
| `hour(dt) -> int` |  | Hour, 0-23 | error `wrong_type`, error `bad_value`, error `wrong_type` | `bad_value`, `wrong_type` | Stable |
| `is_after(a, b) -> bool` |  | Whether a is strictly later than b | error `wrong_type`, error `bad_value`, error `wrong_type` | `bad_value`, `wrong_type` | Stable |
| `is_before(a, b) -> bool` |  | Whether a is strictly earlier than b | error `wrong_type`, error `bad_value`, error `wrong_type` | `bad_value`, `wrong_type` | Stable |
| `is_between(dt, start, end) -> bool` |  | Whether dt falls within [start, end], inclusive at both ends | error `wrong_type`, error `bad_value`, error `wrong_type` | `bad_value`, `wrong_type` | Stable |
| `is_business_day(dt) -> bool` | `system::datetime::is_business_day` | Whether the date falls Monday to Friday | error `wrong_type`, error `bad_value`, error `wrong_type` | `bad_value`, `wrong_type` | Stable |
| `iso_week(dt) -> int` |  | ISO 8601 week number, 1-53 | error `wrong_type`, error `bad_value`, error `wrong_type` | `bad_value`, `wrong_type` | Stable |
| `minute(dt) -> int` |  | Minute, 0-59 | error `wrong_type`, error `bad_value`, error `wrong_type` | `bad_value`, `wrong_type` | Stable |
| `month(dt) -> int` |  | Month, 1-12 | error `wrong_type`, error `bad_value`, error `wrong_type` | `bad_value`, `wrong_type` | Stable |
| `second(dt) -> int` |  | Second, 0-59 | error `wrong_type`, error `bad_value`, error `wrong_type` | `bad_value`, `wrong_type` | Stable |
| `start_of(dt, unit) -> datetime` |  | Start of the minute, hour, day, week, month or year. Weeks start on Sunday | error `wrong_type`, error `bad_value`, error `wrong_type` | `bad_value`, `wrong_type` | Stable |
| `time_bucket(dt, unit) -> datetime` | `system::datetime::time_bucket` | The same as `start_of` | error `wrong_type`, error `bad_value`, error `wrong_type` | `bad_value`, `wrong_type` | Stable |
| `to_unix(dt) -> int` |  | Seconds since the Unix epoch | error `wrong_type`, error `bad_value`, error `wrong_type` | `bad_value`, `wrong_type` | Stable |
| `year(dt) -> int` |  | Calendar year | error `wrong_type`, error `bad_value`, error `wrong_type` | `bad_value`, `wrong_type` | Stable |

#### Regular expressions, JSON, encoding, hashes, IDs (28)

| Function | Other names | What it does | Empty input: `null`, `""`, `[]` | Errors | Mark |
|---|---|---|---|---|---|
| `encoding::base64_decode(s) -> string` |  | Decodes standard base64. Errors on malformed input | `""`, `""`, error `bad_value` | `bad_value` | Stable |
| `encoding::base64_encode(s) -> string` |  | Standard base64 with padding | `""`, `""`, `"W10="` | None | Stable |
| `encoding::base64url_decode(s) -> string` |  | Decodes URL-safe base64. Errors on malformed input | `""`, `""`, error `bad_value` | `bad_value` | Stable |
| `encoding::base64url_encode(s) -> string` |  | URL-safe base64, using - and _ instead of + and / | `""`, `""`, `"W10="` | None | Stable |
| `encoding::hex_decode(s) -> string` |  | Decodes hexadecimal. Errors on malformed input | `""`, `""`, error `bad_value` | `bad_value` | Stable |
| `encoding::hex_encode(s) -> string` |  | Lowercase hexadecimal | `""`, `""`, `"5b5d"` | None | Stable |
| `encoding::url_decode(s) -> string` |  | Decodes percent-encoding. Errors on malformed input | `""`, `""`, `"[]"` | `bad_value` | Stable |
| `encoding::url_encode(s) -> string` |  | Percent-encodes a string for use in a URL query | `""`, `""`, `"%5B%5D"` | None | Stable |
| `hash::crc32(s) -> string` |  | CRC-32 checksum as lowercase hex. An error-detection checksum, not a secure hash | `"00000000"`, `"00000000"`, `"0d4cbb29"` | None | Stable |
| `hash::hmac_sha256(s, key) -> string` |  | HMAC-SHA256 signature as lowercase hex | `"5d5d139563c95b5967b9bd9a8c9b233a9dedb45072794cd232dc1b74...`, `"5d5d139563c95b5967b9bd9a8c9b233a9dedb45072794cd232dc1b74...`, `"8cf3d584bac42070e44f249a550910bd0077d18a9cc62a54c59c6758...` | None | Stable |
| `hash::md5(s) -> string` |  | MD5 digest as lowercase hex. Broken against collisions: use only for interop, never for security | `"d41d8cd98f00b204e9800998ecf8427e"`, `"d41d8cd98f00b204e9800998ecf8427e"`, `"d751713988987e9331980363e24189ce"` | None | Stable |
| `hash::sha1(s) -> string` |  | SHA-1 digest as lowercase hex. Broken against collisions: use only for interop, never for security | `"da39a3ee5e6b4b0d3255bfef95601890afd80709"`, `"da39a3ee5e6b4b0d3255bfef95601890afd80709"`, `"97d170e1550eee4afc0af065b78cda302a97674c"` | None | Stable |
| `hash::sha256(s) -> string` |  | SHA-256 digest as lowercase hex | `"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b...`, `"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b...`, `"4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f1116...` | None | Stable |
| `hash::sha384(s) -> string` |  | SHA-384 digest as lowercase hex | `"38b060a751ac96384cd9327eb1b1e36a21fdb71114be07434c0cc7bf...`, `"38b060a751ac96384cd9327eb1b1e36a21fdb71114be07434c0cc7bf...`, `"562109b054cb4428fc53607b107c0acdf91de434b990a0295f516ef2...` | None | Stable |
| `hash::sha512(s) -> string` |  | SHA-512 digest as lowercase hex | `"cf83e1357eefb8bdf1542850d66d8007d620e4050b5715dc83f4a921...`, `"cf83e1357eefb8bdf1542850d66d8007d620e4050b5715dc83f4a921...`, `"b25b294cb4deb69ea00a4c3cf3113904801b6015e5956bd019a8570b...` | None | Stable |
| `id::slug(text) -> string` |  | A slug for a URL. `untitled` when nothing is left | error `wrong_type`, `"untitled"`, error `wrong_type` | `wrong_type` | Stable |
| `id::uuid() -> string` |  | Freshly generated UUID v4 | Takes nothing | None | Random |
| `json::is_valid(s) -> bool` |  | Whether the string parses as JSON within the nesting limit | `false`, `false`, `true` | None | Stable |
| `json::parse(s) -> any` |  | From JSON. Whole numbers are ints, and too large ones are floats | error `bad_value`, error `bad_value`, `[]` | `bad_value` | Stable |
| `json::stringify(value, indent?) -> string` |  | As JSON, keys sorted. Whole floats lose their `.0`. The second argument is the indent | `"null"`, `"\"\""`, `"[]"` | `bad_value`, `limit_size` | Stable |
| `regex::escape(s) -> string` |  | Quotes regex metacharacters so s matches literally | `""`, `""`, `"\\[\\]"` | None | Stable |
| `regex::find(s, pattern) -> string` |  | First match, or null when there is none | All: `null` | `bad_value` | Stable |
| `regex::find_all(s, pattern) -> string[]` |  | Every match of the pattern in s | All: `[]` | `bad_value` | Stable |
| `regex::groups(s, pattern) -> object` |  | The groups of the first match by number and by name, or `null`. A group that took no part is `""` | All: `null` | `bad_value` | Stable |
| `regex::replace(s, pattern, replacement) -> string` |  | Replaces every match. $1 and ${name} expand to captured groups | `""`, `""`, `"[]"` | `bad_value` | Stable |
| `regex::split(s, pattern) -> string[]` |  | Splits s around every match of the pattern | `[""]`, `[""]`, `["[]"]` | `bad_value` | Stable |
| `regex::test(s, pattern) -> bool` |  | Whether the pattern matches anywhere in s | All: `false` | `bad_value` | Stable |
| `time::now() -> datetime` |  | Current UTC time | Takes nothing | None | Clock |

## 8. Open points

Each one has a recommendation. **All of them were taken as recommended on 30 December 2026, unless the owner objects**, together with P1 to P13. Where a recommendation says to fix Go, that's separate work in that project, and nobody has started it. Points 22 and 24 wait for the pieces they name. The cases follow a recommendation when it has an ID in [Where Rust differs](#4-where-rust-differs). For all others they still have Go's answer.

| # | What's contradictory or missing | Recommendation |
|---|---|---|
| 1 | Totals over no rows: `languages.md` says empty, Go says `0.0` (D8) | Empty in Lotaki, a setting in the crate |
| 2 | "Whole numbers are compared exactly however large" is true for `==` in Go and false for `<` (P1) | Exact everywhere, and fix Go. Until then the Go tests skip those cases |
| 3 | **Text equality and indexes disagree.** The storage plan normalises text in keys, so `é` in its two forms is one key. DTL's `==` tells them apart. `name == "é"` finds different rows with an index than without | Normalise text when it's stored, and texts written in an expression when it's saved. Then both agree and `==` stays a plain comparison of bytes |
| 4 | **`null` sorts first in an index and last in `sort`** | Leave both, and say so in the documentation of `sort`. DQL settles where it goes in a query |
| 5 | Overflow in the crate: the decision names Lotaki only (D3) | The same error in the crate. A second mode for wrapping isn't worth it |
| 6 | Patterns that never fit (P3) | Equality, and fix Go |
| 7 | `in` on a text or on `null` is silently false | Leave the crate as it is. Lotaki refuses it when you save it |
| 8 | `{}` counts as true and `[]` as false | Leave it. Lotaki asks for a real condition |
| 9 | `as_bool("false")` is `true` | Leave it, and have the editor warn. Changing it would silently change stored answers |
| 10 | `"a" + 1` is refused when both types can be seen and joins when they can't | Leave the crate. Lotaki always sees them. The message in Go also names `TO_STRING()` and `TO_NUMBER()`, which don't exist |
| 11 | A `match` needs `_` even when it covers everything, and a `match` with no arms at all is fine | Leave the first. Make the second `match_not_exhaustive` |
| 12 | `format_percent` multiplies by 100 only between -1 and 1, so `0.99` is 99.0% and `1` is 1.0% | Leave it for compatibility and warn in the description. Add nothing new before 1.0 |
| 13 | Dates like `01/02/2026` are guessed | Leave the crate. Lotaki refuses a text where a moment is needed unless `dt_parse` or `as_datetime` made it |
| 14 | Adding a month to 31 January gives 3 March | Leave it. It's what Go's library does, and stored answers depend on it |
| 15 | `dt_format` replaces `YYYY`, `MM` and so on, and hands the rest to Go. So `Jan`, `Mon`, `2`, `15`, `06` and other pieces of Go's own layouts are replaced as well: `dt_format(d, "Jan 2")` gives `Mar 5` | Only the seven tokens `YYYY`, `YY`, `MM`, `DD`, `HH`, `mm` and `ss` in the crate, with everything else copied. That's a difference, so it needs a yes. The cases still have Go's answer |
| 16 | The fields of a record type can go on several lines only if those lines aren't indented, though `SPEC.md` never says so | Allow indented lines in both |
| 17 | A parameter may be called `type` and then can't be read. `a.type` works, and `a.in`, `a.query` and all other keywords are refused, although `{in: 1}` is fine | Refuse the parameter name, and allow every keyword after a dot, as in the keys of an object |
| 18 | A lambda can call itself only if it has the name of a built-in function | Leave it out of the documentation. If recursion is wanted, add it properly |
| 19 | The smallest whole number can't be written | Allow it after a minus. It harms nobody |
| 20 | `slugify("---")` is `"---"`, and `id::slug("---")` is `"untitled"`. Both drop letters with accents: `Ünïcode` becomes `ncode` | Leave both as they are |
| 21 | Which offers of a correction are safe. The Go branch was still offering wrong ones | The rule in [Where an expression ends](#where-an-expression-ends), which offers less |
| 22 | The numbers in [Limits](#6-limits) for steps, memory and source length | Measure them in piece 2.6 |
| 23 | Whether the three-way details hold: strict `if`, `try` not catching an unknown, a limit stopping the whole rule | Have them reviewed together with the permissions design |
| 24 | Rules for decimals, and for UUID, date and bytes columns | Settle with the column types in piece 1.8 |
| 25 | **What a limit does to a rule.** `access.md` used to say something else | Settled: the whole rule is unknown, in both documents. An ordinary error stays in its smallest part |
| 26 | **Words in access rules that DTL doesn't have,** such as `is empty`, `within 15 minutes` and `has … where` | Settled: they belong to [access.md](access.md), which has a grammar for them. Lotaki's reader handles them and hands the expressions to `dtl-lang` |
| 27 | **A bracket that closes on a deeper line ends the block around it.** `let a = [1,` and `2]` on the next line is ordinary code, and the line after it is a syntax error. When another function follows, the first one silently gives `null` | Ignore indentation inside brackets, as Python does, in Go and in Rust. Everything that works today keeps its meaning. It needs a yes, because more programs are accepted |

## The case files

The programs that made them are in `tools/dtl/`. They still have the paths of the machine they ran on, and piece 2.1 turns them into something that runs in CI. A second runner, written separately, ran the 6,237 cases that need no special setup against a clean copy of Go 1.6.0 and got the same result for all of them. For errors it only checked that there was one, and not which.

| File | Cases | Of these, Rust differs | About |
|---|---|---|---|
| `lexical.json` | 63 | 6 | Characters, numbers, texts, comments |
| `grammar.json` | 307 | 13 | Every form, order of operators, line breaks, names used |
| `functions.json` | 155 | 4 | Named functions, scope, lambdas, records, namespaces, `DEBUG` |
| `operators.json` | 1,387 | 19 | 16 operators with each pair of the 9 types, and 3 in front |
| `operators_written.json` | 343 | 0 | The same with values written in the source, for the check before running |
| `numbers.json` | 54 | 11 | Division, overflow, very large numbers, NaN, mixing types |
| `index_and_field.json` | 120 | 8 | `a[i]`, `a.x` and `?.` on every type |
| `values.json` | 71 | 1 | What counts as true, values as text, equality |
| `match.json` | 199 | 22 | Each pattern on each type |
| `leftover.json` | 44 | 36 | Leftover text, and when to offer a correction |
| `stdlib.json` | 732 | 21 | Each function with an ordinary input, all 40 other names, and special cases |
| `stdlib_arguments.json` | 2,945 | 21 | Each function with each argument replaced by 7 others, and with too few and too many |
| `limits.json` | 28 | 0 | Each limit in Go |
| `access_rules.json` | 236 | 236 | The three answers, and 49 combinations of `allow` and `require`. Lotaki only |
| `schema.json` | 59 | 59 | Expressions checked against columns. Lotaki only |
| **All** | **6,743** | **457** | |

Each file is `{"format": 1, "cases": [...]}`. A case has:

| Field | Meaning |
|---|---|
| `name` | Unique in its file |
| `source` | The program |
| `call` | When it's there, `source` is a file of functions, registered under this name and called with `input` as arguments. Without it, `source` is a standalone expression and `input` holds its names |
| `functions`, `datasets`, `globals` | Functions the host has registered, what `query` returns for each name, and `global` |
| `max_depth`, `timeout_ms` | Limits to set |
| `go` | What version 1.6.0 gives. `{"unstable": true}` when it changes from run to run |
| `rust` | What the crate has to give, when it isn't the same as `go` |
| `lotaki` | What Lotaki has to give, when it isn't the same as the crate |
| `differs` | The ID of the row in [Where Rust differs](#4-where-rust-differs). A Go test skips the case |
| `close` | Floats may differ by this much, relative to their size |
| `only` | `"lotaki"`: Go can't run it |

A result is `{"value": ...}` or `{"error": {"stage", "kind"}}`, with `line` and `column` for the stages `parse` and `check`, and `correction` when one has to be offered. If there's a `correction` in the error it must be offered, and if there isn't, it mustn't. `output` is what `DEBUG` and `PRINT` collected, and `free` is the list of names the expression uses.

Whole numbers are written as they are. Other values carry a mark: `{"$float": "1.5"}`, `{"$int": "9007199254740993"}` for numbers that JSON readers get wrong, `{"$datetime": "2026-03-15T13:45:30Z"}`, `{"$bytes": "ff"}` for a text that isn't UTF-8, and `{"$function": true}`.

`access_rules.json` has `facts` and an `answer` of `yes`, `no` or `unknown`. `{"$unknown": "missing_fact"}` marks what isn't known. `rules` in the same file says when a table opens. `schema.json` has a list of `columns` (`?` means it may be empty), and for each expression where it's used and either its `type` or the error when it's saved. Its `status` says whether the case is decided or proposed.

**How they were made.** Every `go` value came from running version 1.6.0 with the time zone set to UTC, twice, to find answers that change. `rust` values with D1, G1 and G2 came from running the branch. The other `rust` and `lotaki` values, and both Lotaki files, were written by hand from this document. The access rules were also checked against Go: each unknown was replaced by seven different values in turn, and Go never contradicted a yes or a no.
