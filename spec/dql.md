# DQL: the specification

DQL is a query language. A query starts from a table and passes its rows through steps. You can write it as text or as a JSON or YAML document, and both say the same thing. This document says what a query means, so that you can build the Rust version (`dql-lang`, `dql-run`, `dql-sql`, pieces 2.8 to 2.17) and test it without reading the Go code.

It's half of piece 0.7. The other half is [dtl.md](dtl.md), for the expressions inside a query. The decisions it carries out are in [languages.md](../languages.md).

## How to read this

**Where the rules come from.** The Go library at version 1.4.0 (`56bf31d`) decides what DQL does today. It has no specification. Every rule about Go was checked by running it, twice where there are two ways: step by step in memory, and through the SQL it writes, with SQLite as the database. DTL 1.6.0 worked out the expressions. Rules without a check are marked:

| Mark | Meaning |
|---|---|
| *(read)* | Taken from the code and not run |
| *(decided)* | Settled in `languages.md`, `design.md`, `permissions.md` or `plugins.md` |
| *(proposed)* | Taken as recommended on 30 December 2026, and the owner can still object. Build it this way. Everything about the text of new steps is proposed unless it's marked decided |

**Three places it runs.** "Go" is the Go library. "The crate" is the Rust version used by any program, over data that has no schema. "Lotaki" is the crate inside the database, where tables, columns, types and access rules are known. Where the crate and Lotaki do the same, this document says "Rust" or nothing at all.

**Main rule.** *A query means what you get by running its steps one after another, in the order they're written.* An engine may do something else, such as send work to a database, use an index or swap two steps, as long as nobody can tell from the rows. Go breaks this rule in fourteen places, see [Where Go's planner changes the answer](#where-gos-planner-changes-the-answer).

**The cases.** `cases/dtl/` belongs to the other document. `cases/dql/*.json` holds 1045 cases for this one, described in [The case files](#the-case-files). When this text and a case disagree, stop and ask, because one of them is wrong.

**Words.** A *step* is one stage of a pipe. "Empty" means `null`. A *column that isn't there* counts as empty in the crate. A *name* is a column, table or other name. "First" and "last" are about the order of the rows as they arrive.

## 1. The document

### The pipe form

```json
{
  "mode": "pipe",
  "from": "asset",
  "pipe": [
    {"op": "filter", "where": {"field": "site", "op": "==", "value": "x"}},
    {"op": "sort", "by": [{"field": "id", "dir": "desc"}]},
    {"op": "limit", "n": 10}
  ]
}
```

| Key | Type | Meaning |
|---|---|---|
| `mode` | `"pipe"`, `"classic"` or left out | Left out means classic |
| `from` | Text, or an object | Where the rows come from, see below |
| `pipe` | List of steps | May be empty in Rust. Go refuses an empty one |
| `params` | List | Declared parameters. New in the document, see [Parameters](#parameters) |
| `parameters` | Object | Values for parameters |
| `write` | `insert`, `update`, `upsert`, `delete` | New. The query writes, see [Writing](#writing) |
| `on` | List of names | New. The unique value an `upsert` matches on |
| `all` | `true` | New. An `update` or `delete` of every row |
| `viz` | `{type, config, autoViz}` | How to draw the result. It never changes the rows |
| `expand` | `true`, or a list of columns | Old way to bring related rows along, see [`with`](#with) |
| `projectId` | Text | Passed to the host |
| `withFormulas`, `withFunctions` | `true`, list of texts | Asks the host to load the formulas saved with the table, and named functions *(read)* |
| `omit_pipe_stats` | `true` | Leaves numbers about each step out of the answer. The only key with underscores |

`from` is one of these. The last two are new.

| Form | Text |
|---|---|
| `"asset"` or `{"dataset": "asset"}` | `source asset` |
| `{"call": "kg.related_to", "args": ["$id"], "named": {"depth": 2}}` | `source kg.related_to($id, depth: 2)` |
| `{"walk": "asset", "start": ["a-1"], "links": ["part_of"], ...}` | `source walk asset("a-1") via part_of` |

**A step** is an object with `op`, two keys every step may have, and the keys of its kind.

| Key | Meaning |
|---|---|
| `op` | Which step. Upper and lower case matter |
| `id` | A name for its result. Letters, digits and `_`, not starting with a digit, and used once in the pipe |
| `from` | The `id` of an *earlier* step. This step then gets that step's rows and not those of the step just before it |

In a pipe inside a step (`branch`, `merge`, `intersect`, `except`) `id` and `from` only see the steps of that same inner pipe *(proposed)*. Go doesn't check them there and ignores them *(read)*.

**Keys nobody knows** are ignored by Go without a word, such as `"limt": 5`. Documents that work today have to keep working, so the crate drops the key and gives the warning `unknown_key`. Lotaki does the same for a query you send, and refuses to *save* a query with one *(proposed)*.

**Two forms at once are an error** *(proposed)*. A condition with both `field` and `or` is `bad_shape`. Go uses the first and ignores the second.

### JSON and YAML

A YAML document is read as YAML 1.2 with the core schema and then treated as the same JSON. So `no` and `on` are texts and not `false` and `true`. Anchors and aliases are allowed up to 1 MiB after they're written out. Tags, keys that aren't texts, and a key that appears twice are `bad_document`. A key twice in JSON is the same error *(proposed)*. The Go library has no YAML reader. It only recognises YAML in its editor support *(read)*, so there's nothing to compare with.

Whole numbers in JSON are 64 bits with a sign. `1.0` and `1e3` are floats. A whole number that doesn't fit is `bad_number`, never rounded *(proposed)*. The crate reads numbers in full and not through a float.

### The classic form

The older form has no steps. Its keys can be in any order and always run in the same one.

```json
{
  "from": "asset",
  "select": ["id", "site"],
  "where": {"field": "price", "op": ">", "value": 6},
  "orderBy": [{"field": "id", "dir": "desc"}],
  "limit": 10,
  "offset": 0
}
```

| Key | Type |
|---|---|
| `join` | List of `{dataset, alias, on: {left, right}, type}`, with `inner`, `left`, `right`, `full` or `cross` |
| `where`, `having` | A condition |
| `computed` | List of `{name, expr}` |
| `groupBy` | List of names |
| `aggregate` | List of `{fn, field, expr, args, as}` |
| `select` | List of names or `{field, expr, as}` |
| `orderBy` | List of `{field, expr, dir}`. `dir` left out is `asc` |
| `limit`, `offset` | Whole numbers |

**It means the pipe you get from this table.** Take the lines in order and leave out those whose key isn't there. 1,500 classic queries made at random gave the same rows in Go as the pipe made from them by this table.

| | From | Becomes |
|---|---|---|
| 1 | Each `join`, in order | [`join`](#join). `cross` becomes `crossJoin`, and its `on` is dropped. For `alias`, see below |
| 2 | `where` with no expression and no computed column in it | `filter` |
| 3 | Each `computed`, in order | `compute` |
| 4 | Any other `where` | `filter` |
| 5 | `groupBy` with `aggregate` | `aggregate` with `keys` |
| 6 | `having` | `filter` |
| 7 | `orderBy` | `sort` |
| 8 | `offset` above 0 | `skip` |
| 9 | `limit`, or **100** when there's none | `limit` |
| 10 | `select`, when there's no `aggregate` | `project`, with every computed column that isn't in the list added at the end |

- **`alias` in a join** *(proposed)*: when the query uses `alias.column`, the join gets `as` with that name, each `alias.column` becomes `alias_column`, and a `rename` before the `project` takes the prefix off again. A `select` of `alias.column` gives a column called `column`. Go understands `alias.column` in `where`, `orderBy` and `groupBy`, and leaves it out of `select` without a word. A plain name that both tables have is refused by the database in Go, and is `ambiguous_column` in Rust.
- The limit of 100 only belongs to the classic form. A pipe has no limit unless you write one *(proposed)*. Go cuts a pipe at 100 rows when the database can run all of it, and at 100,000 otherwise.
- In Go a limit above 10,000 becomes 10,000 and the answer says there's more. The crate leaves such a cap to the host. Lotaki has no cap and streams.
- `having` without `aggregate` is `bad_shape`, as in Go. `groupBy` without `aggregate` is too *(proposed)*. Go returns one row of each group, and which one isn't settled.
- With `mode` set to something other than `pipe` or `classic`, Go reads the document as classic. Rust says `unknown_word`. A document with `pipe` and no `mode` is read as classic by Go, which ignores the pipe, and is `bad_shape` in Rust. So is a pipe document with `where`, `limit` or another classic key at the top *(proposed)*.
- There's no text for the classic form. Writing a classic document as text gives the text of its pipe.

### Conditions

A condition is one of these. The text form is in the second column.

| Document | Text |
|---|---|
| `{"field": "a", "op": "==", "value": 1}` | `a == 1` |
| `{"and": [c1, c2]}` | `c1 and c2` |
| `{"or": [c1, c2]}` | `c1 or c2` |
| `{"not": c}` | `not c` |
| `{"expr": "a * 2 > 5"}`, or only the text `"a * 2 > 5"` | `` `a * 2 > 5` `` |

An empty object, an empty `and` or `or`, and a missing condition are `bad_shape`. Go lets the first three through: every row in memory, and broken SQL in the database.

| Operator | True when | Value |
|---|---|---|
| `==` `!=` | They're equal, or not | Any |
| `>` `>=` `<` `<=` | In that order | Number, text, time |
| `in` `not_in` | Equal to one of them, or to none | List |
| `between` | `a >= first and a <= second` | List of exactly two |
| `is_null` `is_not_null` | Empty, or not. Never unknown | None |
| `starts_with` `ends_with` `contains` | The text does, minding upper and lower case | Text |
| `istarts_with` `iends_with` `icontains` | The same without minding it | Text |
| `like` `not_like` | Matches a pattern: `%` is any number of characters, `_` is one, and `\` makes the next one ordinary | Text |
| `ilike` `not_ilike` | The same without minding upper and lower case | Text |

- `%` and `_` have no special meaning in the `starts_with` family.
- *Without minding case* means that both sides go through Unicode's simple case folding, one character at a time. `ß` isn't `ss`. Postgres goes by the database's language, so results there can differ for letters outside ASCII.
- Values are compared as in [DTL](dtl.md#equality), except for empty values, which follow [section 5](#5-empty-values). Whole numbers are exact, `1` equals `1.0`, texts go byte by byte, and two different types are never equal.
- Ordering two different types: Lotaki refuses it before anything runs, `type_mismatch` *(decided)*. In the crate it's false *(proposed)*. Go compares both as texts in memory, and leaves it to the database in SQL.
- A pattern operator on a value that isn't text: `type_mismatch` in Lotaki. The crate turns the value into text first, as Go does.
- An unknown operator is `unknown_operator`, always. In Go's memory it's false for every row.
- **An expression** is worked out with DTL's rules, and the answer becomes yes or no. In Lotaki it has to be a yes or no already (`not_a_condition` in `dtl.md`), and one that can be empty has to say what empty means (`may_be_empty`). The crate does what Go does: `null`, `false`, 0, `""`, `"0"` and `"false"` count as no, everything else as yes. **That's not DTL's own rule,** where `"0"` counts as yes and `[]` as no, see [Open points](#9-open-points).
- Conditions nest up to 64 levels, `too_deep`.

### Parameters

A parameter stands for one value. It's written `$name`, with letters, digits and `_`, not starting with a digit.

**Where.** Anywhere this document asks for a value: in a condition, a `limit`, an interval, a list in `rows`, an argument. In an expression `$name` is a DTL name with the parameter's value. It can't stand for a column, a table, a direction or a step. Go replaces parameters only as a whole value in a condition: `$n` in an expression is an unknown name there, and in `limit` it's an error.

**In a document** a text that looks exactly like a parameter is one. Go does the same in conditions.

| You want | Document | Text |
|---|---|---|
| The parameter `x` | `"$x"` | `$x` or `"$x"` |
| The text `$x` | `{"$text": "$x"}` | `'$x'` |
| The text `$5 off` | `"$5 off"`, since it doesn't look like a parameter | `"$5 off"` |

`{"$text": ...}` is new. `in` takes a parameter that holds the whole list: `id in $ids`. A parameter inside a list, `(1, $x)`, stands for one entry.

In the `args` of `callFunction`, `"$n"` means *the column* `n`, as in Go. A parameter there is `{"$param": "n"}` *(proposed)*.

**Declaring them** is optional for a query you send and needed for one you save *(proposed)*.

```dql
param site: string required description "Which site"
param n: int64 = 20
source asset
| where site == $site
| limit $n
```

```json
{
  "mode": "pipe",
  "params": [
    {"name": "site", "type": "string", "required": true, "description": "Which site"},
    {"name": "n", "type": "int64", "default": 20}
  ],
  "from": "asset",
  "pipe": [
    {"op": "filter", "where": {"field": "site", "op": "==", "value": "$site"}},
    {"op": "limit", "n": "$n"}
  ]
}
```

- Types are `string`, `int32`, `int64`, `float`, `bool` and `datetime`, the six names Go has for them. Go declares the type and never uses it: nothing checks a type, fills in a default or misses a required one *(read)*.
- A value of the wrong type is `parameter_type`. A whole number is fine for `float`, and a text with a full date and time is fine for `datetime`. A text never becomes a number. A list is fine where every entry is, since `in` needs one *(proposed)*.
- A parameter without a value takes its default. **Without a default either it's `missing_parameter`, always** *(decided)*. Go keeps the text `$site` and compares with that.
- `null` is a value. `required` means that `null` isn't allowed: `empty_parameter` *(proposed)*.
- A value for a parameter nobody uses is the warning `unused_parameter`.
- In an `update` or `delete` there's more, see [Empty values in a write](#empty-values-in-a-write).

`parameters` in the document, or `given` in text, hold values inside the query. A value handed over next to the query wins.

### The answer

| Part | Meaning |
|---|---|
| `rows` | The rows. Every row has every column, and an empty one is `null`. In Go a key can be missing |
| `columns` | Name, type and where it came from (`raw`, `computed`, `aggregate`), in the order of the last step. Also when there are no rows |
| `has_more` | True when a `limit` left rows out |
| `incomplete` | New. True when a search or a walk ran out of budget *(decided)*, with the step that did |
| `warnings` | New. A code, a place and a message for each |
| `stats` | For each step: rows in, rows out, time. Go also puts up to five rows of data into it *(read)*. Rust leaves the rows out |
| `changed` | For a write: how many rows |

## 2. The text

### Characters

- The text is UTF-8. Spaces, tabs and line ends only separate things. A step may go over several lines, and two steps may share one.
- `--` starts a comment that ends with the line. New: in Go it's an error in most places. After the steps whose leftovers Go ignores it's accepted, and a `|` later on that line still starts a step there. Here it's part of the comment, so you get the warning `comment_hides_steps` when a comment has a `|` in it.
- **Names** start with a letter or `_`, and go on with letters, digits, `_`, `.` and `:`. Letters are Unicode's. A name can also be written in quotes or backticks: `"unit price"`. Table names can't be in backticks, as in Go. In `param` and in the arguments of a source, a name ends at the first `:`, so `depth: 2` is the name `depth`.
- **Words of the language** can be in upper or lower case, `WHERE` or `where`. Names can't.
- **Whole numbers** are 64 bits: `10`, `-3`. **Floats** have a point: `1.5`, `2.0`. There's no exponent. `1.2.3` and a whole number that's too large are `bad_number`.
- `true`, `false` and `null` in any case are values.

**Texts** come in two forms.

| Form | Rule |
|---|---|
| `"..."` | As in Go: everything up to the closing quote stays as it is. `\` protects a quote after it and *stays in the text*, so `"it\"s"` is the five characters `it\"s`. A text that ends in `\"` is `bad_escape`, because Go drops the end |
| `'...'` | New. `\'`, `\\`, `\n`, `\r`, `\t` and `\u{1F600}` stand for one character each. Any other `\` is `bad_escape`. It's never a parameter |

**Expressions** go in backticks: `` `price * 2` ``. If the expression has a backtick in it, use two or more on each side with one space inside: ``` `` a ++ "`" `` ```. DTL reads what's inside, and errors point into it.

**JSON** stands in the text as it is: `{"a": 1}`, `[1, 2]`. As a value in a condition it needs the word `json` before it, because Go reads `a == {"x":1}` as a text.

### Grammar

The notation is EBNF: `[ ]` is optional, `{ }` is any number of times, `|` is either. Words in quotes are words of the language. `NAME`, `INT`, `NUMBER`, `TEXT`, `EXPR` (backticks), `OBJECT` and `LIST` (JSON), and `PARAM` (`$name`) are the pieces above. An `INT`, `NUMBER` or `TEXT` can always be a `PARAM` too.

```ebnf
query      = { header } , head , { "|" , step } ;
header     = "param" , NAME , ":" , type , [ "required" ] , [ "=" , value ] , [ "description" , TEXT ]
           | "given" , NAME , "=" , ( value | LIST )
           | "option" , option , "=" , ( value | OBJECT | LIST ) ;
type       = "string" | "int32" | "int64" | "float" | "bool" | "datetime" ;
option     = "projectId" | "viz" | "expand" | "withFormulas" | "withFunctions" | "omitPipeStats" ;

head       = "source" , source
           | "insert" , NAME
           | "upsert" , NAME , "on" , names
           | ( "update" | "delete" ) , NAME , [ "all" ] ;
source     = NAME
           | NAME , "(" , [ argument , { "," , argument } ] , ")"
           | "walk" , NAME , "(" , value , { "," , value } , ")" , "via" , names , { walkopt } ;
argument   = value | NAME , ":" , value ;          (* named ones last *)

step       = [ "@" , ID ] , [ "from" , "@" , ID ] , body ;
pipe       = "(" , [ [ "|" ] , step , { "|" , step } ] , ")" ;
names      = NAME , { "," , NAME } ;
as         = "as" , NAME ;

condition  = conj , { "or" , conj } ;
conj       = neg , { "and" , neg } ;
neg        = "not" , neg | "(" , condition , ")" | EXPR | test ;
test       = NAME , ( "==" | "!=" | ">" | ">=" | "<" | "<=" ) , value
           | NAME , textop , value
           | NAME , ( "in" | "not_in" ) , ( "(" , { value , [ "," ] } , ")" | PARAM )
           | NAME , "between" , value , "and" , value
           | NAME , ( "is_null" | "is_not_null" | "is" , [ "not" ] , "null" ) ;
textop     = "like" | "not_like" | "ilike" | "not_ilike" | "contains" | "icontains"
           | "starts_with" | "ends_with" | "istarts_with" | "iends_with" ;
value      = INT | NUMBER | TEXT | PARAM | "true" | "false" | "null"
           | NAME                                  (* a bare word is a text *)
           | "json" , ( OBJECT | LIST )
           | OBJECT ;                              (* its letters as a text, as in Go. Refused where setvalue is *)
order      = key , { "," , key } ;
key        = ( NAME | "expr" , EXPR ) , [ "asc" | "desc" ] , [ "nulls" , ( "first" | "last" ) ] ;

body =
    ( "where" | "filter" ) , condition
  | "select" , ( "except" , names | item , { "," , item } )
  | "rename" , NAME , "->" , NAME , { "," , NAME , "->" , NAME }
  | "drop" , names
  | "compute" , NAME , "=" , ( EXPR | "formula" , EXPR | INT | NUMBER | TEXT )
  | "sheet" , formula , { "," , formula } , { "onError" , ( "fail" | "null" ) | "budget" , INT }
  | "transform" , entry , { "," , entry } , { "drop" , names | "replace" }
  | "cast" , cast , { "," , cast }
  | "dropNulls" , [ ( names | "*" ) , [ "any" | "all" ] ]
  | "fillNulls" , [ names ] , ( "with" , value | "method" , fillmethod , [ "value" , value ] ) , { "partitionBy" , names | "orderBy" , order }
  | "flatten" , NAME , { as | "index" , NAME | "keepEmpty" }
  | "unnestObject" , NAME , { "prefix" , NAME | "drop" }
  | "nest" , "by" , names , "into" , NAME , [ "include" , names ]
  | "pivot" , NAME , "," , ( NAME | pivotfn , "(" , NAME , ")" ) , ( "for" , names | "single" ) , { "fill" , value | "prefix" , NAME }
  | "unpivot" , [ names ] , "to" , "(" , NAME , "," , NAME , ")" , [ "keep" , names ]
  | "distinct" , [ "by" , names ]
  | "dedupe" , [ "by" ] , names , { "keep" , ( "first" | "last" ) | "orderBy" , order }
  | "sample" , ( INT | "ratio" , NUMBER ) , { "seed" , INT | "method" , ( "random" | "systematic" ) }
  | "assert" , EXPR , { "overall" | "message" , TEXT }
  | "timeBucket" , NAME , "by" , TEXT , as , { "tz" , TEXT | "origin" , TEXT }
  | "gapfill" , NAME , "by" , TEXT , { "start" , TEXT | "end" , TEXT | "method" , ( "null" | "zero" | "lastValue" ) | "with" , value | "groupBy" , names | "carry" , names }
  | "sort" , order
  | ( "limit" | "skip" ) , INT
  | "topPerGroup" , INT , [ "by" , names ] , "orderBy" , order
  | ( "groupBy" | "group_by" ) , names
  | "aggregate" , total , { "," , total } , [ "by" , names ]
  | "histogram" , NAME , ( "bins" | "," ) , INT , { "min" , NUMBER | "max" , NUMBER | "count" , NAME | "start" , NAME | "end" , NAME }
  | "window" , windowfn , "(" , [ NAME , { "," , ( "offset" , INT | "default" , value ) } ] , ")" , [ "over" , "(" , { "partitionBy" , names | "orderBy" , order } , ")" ] , as
  | "lookup" , NAME , on , { side | "left" | "inner" | "cache" , INT }
  | "join" , ( "inner" | "left" | "right" | "full" ) , NAME , on , { side }
  | "asofJoin" , NAME , on , [ "by" , NAME , "==" , NAME ] , { side | "backward" | "forward" | "nearest" | "tolerance" , TEXT }
  | "crossJoin" , NAME , { side }
  | "intersect" , pipe , { "," , pipe } , [ "by" , names ]
  | "except" , pipe , "," , pipe , [ "by" , names ]
  | "merge" , pipe , { "," , pipe }
  | "branch" , EXPR , "then" , pipe , [ "else" , pipe ]
  | "tap" , [ NAME ]
  | "callFunction" , NAME , { "mode" , ( "perRow" | "batch" ) | "pure" | "args" , OBJECT | "literal" | as }
  | "callApp" , NAME , [ "." , NAME ] , [ OBJECT ] , { "capability" , NAME | "each" | "dataset" , NAME }
  | "algo" , NAME , [ OBJECT ]
  | "asOf" , TEXT
  | "match" , names , "for" , TEXT , [ as ]
  | "near" , NAME , "to" , ( TEXT | LIST | "point" , "(" , NUMBER , "," , NUMBER , ")" ) , { "within" , NUMBER | as }
  | "walk" , names , { walkopt }
  | "with" , NAME , { side | "orderBy" , order }
  | "set" , NAME , "=" , setvalue , { "," , NAME , "=" , setvalue }
  | "rows" , ( PARAM | LIST )
  | "returning" , ( "*" | names ) ;

item       = "*" | NAME , [ as ] | NAME , "=" , EXPR ;
formula    = NAME , "=" , [ "reduce" ] , EXPR ;
entry      = NAME , ( "=" , EXPR | "from" , NAME ) ;
cast       = NAME , "to" , ( "int" | "float" | "bool" | "string" | "timestamp" ) , [ "or" , ( "null" | "skip" | "fail" ) ] ;
fillmethod = "value" | "zero" | "mean" | "lastValue" | "nextValue" ;
pivotfn    = "sum" | "avg" | "count" | "min" | "max" | "first" | "last" ;
total      = NAME , "(" , ( "*" | NAME | "expr" , EXPR ) , { "," , ( value | "expr" , EXPR ) } , ")" , as
           | "expr" , EXPR , as ;
windowfn   = "row_number" | "rank" | "dense_rank" | "lag" | "lead" | "first_value" | "last_value" ;
on         = "on" , NAME , "==" , NAME ;           (* this side, the other side *)
side       = as | "select" , names | "where" , "(" , condition , ")" | "limit" , INT ;
walkopt    = "out" | "in" | "both" | "from" , NAME , "(" , value , { "," , value } , ")" | "to" , NAME
           | "depth" , INT , [ "to" , INT ] | "rule" , NAME | "path"
           | "budget" , { "rows" , INT | "bytes" , INT | "ms" , INT } | as ;
setvalue   = EXPR | INT | NUMBER | TEXT | PARAM | "true" | "false" | "null" | "json" , ( OBJECT | LIST ) ;
```

A recogniser built from this grammar, word for word, accepts all texts in the cases that the reader accepts, and 3,000 more made at random. The only exception is the older names listed below.

Rules the grammar can't show:

- **Text left over after a step is an error** *(decided)*: `unexpected`, at the first piece. Go ignores it, so `limit 5 of them` is a limit of 5.
- The parts in `{ }` can be in any order and each at most once.
- A word of the language is only one where the grammar expects it. `select limit` selects a column called `limit`. The writer puts such names in quotes.
- In a condition, backticks are always an expression and `not` is always the operator. A column called `not`, or one with a space, goes in quotes there.
- `and` binds tighter than `or`. `not` covers the one condition after it, so `not a == 1 and b == 2` is `(not a == 1) and b == 2`.
- These names from Go keep working and are written in the first form: `filter`, `drop_nulls`, `fill_nulls`, `unnest_object`, `time_bucket`, `top_per_group`, `group_by`, `asof_join`, `cross_join`, `call_function`, `call_app`, `as_of`.
- `callApp a.b` is an app called `a.b`, because a name may have a point in it. A method needs the app in quotes: `callApp "a".b`.
- Commas in `in (...)` may be left out, as in Go. The writer puts them in.
- A bare word as a value is a text, `site == x`. You get the warning `bare_word_is_column` when the table has a column of that name *(decided)*. In `set` it's an error.

### Texts of today that mean something else here

Go ignores what's left at the end of many steps. Most of that is refused here. Some of it has a meaning in this grammar, and then the same text gives another answer **without an error**. Those are the rows from `aggregate ... by` on. Of 29,070 texts changed at random that both accept, 1,453 gave another document. So don't trust your eye: the program in piece 2.16 reads each of your saved texts with both readers and lists every difference, before it runs anything.

| Text | Go | Rust | |
|---|---|---|---|
| `a in ($x)` | The two texts `$` and `x` | The parameter `x` | *(proposed)* |
| `a in ('x')` | The three texts `'`, `x`, `'` | The text `x` | *(proposed)* |
| `limit 5 of them`, `select a b`, `sort x up`, and every other leftover | Ignored | `unexpected` | *(decided)* |
| `limit 1.5` | 0 | `unexpected` | *(proposed)* |
| `select a,,b`, `distinct by`, `select a as` | The gap is skipped | `unexpected` or `missing` | *(proposed)* |
| `a in 1`, `a between 1`, `a is empty`, `a ! b`, `a = 1` | Accepted, and then no row matches or the database fails | `unexpected`, `missing` or `unknown_operator` | *(proposed)* |
| `"tail\""` | The end is cut off | `bad_escape` | *(proposed)* |
| `aggregate count(*) as c by site` | One total | One row for each site | *(proposed)* |
| `select except tags, meta` | Two columns, `except` and `meta` | Every column but those two | *(proposed)* |
| ``select id, twice = `id * 2` `` | An empty column `twice` | The calculation | *(proposed)* |
| `dedupe by site orderBy id desc` | The first to arrive | The highest `id` | *(proposed)* |
| `dropNulls price, any` | Column `price`, with the word `any` | The columns `price` and `any` | *(proposed)* |
| ``sort expr `0 - id` `` | By a column called `expr` | By the expression | *(proposed)* |
| `callApp report each`, `flatten tags index i keepEmpty` | The end is ignored | It counts | *(proposed)* |
| `sort price desc -- dearest first \| limit 1`, on one line | Sorts and gives one row | The comment goes to the end of the line, so every row. With the warning `comment_hides_steps` | *(proposed)* |
| `a in (json {"x": 1})` | Two texts | One object | *(proposed)* |

### The standard layout

Turning a document into text gives one text, and reading it back gives the same document. That was checked with 120,000 documents made at random, covering every step. *The same* means the same in **normal form**:

- `from` is an object. Keys with the default value are left out: `kind: "expr"`, `scope: "row"`, `batch: true`, and `false` for every yes or no except `any` in `dropNulls` and `batch`. So are empty lists, empty objects and `null`, except as `value` in a condition or in `fillNulls` and `gapfill`.
- A list of names in `select` becomes `{"field": name}`. A select of nothing is `*`. Every `dir` is there, in lower case. Function names in `aggregate` are in upper case, and a total without `field` and `expr` has `field: "*"`.
- `and` or `or` with one part is that part. `to` in `gapfill` is `end`.

The layout:

1. Headers first, one on each line: `option` in the order of the grammar's list but `viz` last, then `param` in the order they're declared, then `given` by name.
2. The head on its own line.
3. Each step on its own line, starting with `| `. Inner pipes stay on that line: `(limit 3 | tap)`.
4. One space between pieces, `, ` in lists, none inside brackets. One line end at the end of the text.
5. Words as they're written in the grammar, optional parts in the order of the step's section below. `asc` isn't written. `where` and not `filter`, `is null` and not `is_null`.
6. A name stays bare when it's a name by the rules above and none of these words. Otherwise it's in quotes.
7. A text is in `"..."` when it has no quote, no backslash and no control character. Otherwise in `'...'`, with the escapes above. A text that looks like a parameter goes in `'...'` too.
8. A float always has a point and never an exponent: `0.00001`, `100000000000000000000.0`. Use the fewest digits that read back as the same float.
9. Brackets in conditions only where they're needed: around `or` in `and`, and around both after `not`.
10. JSON has `, ` and `: ` between its parts, and keeps the order of its keys.

The words that are put in quotes when they're names: `all`, `and`, `any`, `args`, `as`, `asc`, `backward`, `bins`, `both`, `budget`, `by`, `bytes`, `cache`, `capability`, `carry`, `count`, `cross`, `dataset`, `delete`, `depth`, `desc`, `drop`, `each`, `else`, `end`, `except`, `expr`, `false`, `fill`, `first`, `for`, `formula`, `forward`, `from`, `full`, `given`, `groupby`, `in`, `include`, `index`, `inner`, `insert`, `interval`, `into`, `is`, `json`, `keep`, `keepempty`, `last`, `left`, `limit`, `literal`, `max`, `message`, `method`, `min`, `mode`, `ms`, `nearest`, `not`, `null`, `nulls`, `on`, `onerror`, `option`, `or`, `orderby`, `origin`, `out`, `over`, `overall`, `param`, `partitionby`, `path`, `per`, `prefix`, `pure`, `ratio`, `reads`, `reduce`, `replace`, `returning`, `right`, `rows`, `rule`, `seed`, `select`, `set`, `skip`, `source`, `start`, `step`, `then`, `to`, `tolerance`, `true`, `tz`, `update`, `upsert`, `value`, `via`, `when`, `where`, `with`, `within`, `writes`.

## 3. The steps

There are **40 kinds of step** in Go, counted from its registry by a program. The same 40 are in the catalogue that its editor support uses, and the README's 39 is out of date. The text form covers 25 of them. Rust adds [`join`](#join), five steps for reading and three for writing.

The examples use these tables. `site` in `asset` is a plain text here.

**`asset`**

| `id` | `site` | `price` | `name` | `weight` | `ok` | `tags` | `meta` |
|---|---|---|---|---|---|---|---|
| 1 | x | 10 | Abc | 1.9 | `true` | `["p", "q"]` | `{"k": 1, "id": 9}` |
| 2 | x | `null` | `null` | `null` | `null` | `null` | `null` |
| 3 | y | 5 | abd | 2 | `false` | `[]` | `{}` |
| 4 | `null` | 10 | `""` | -1.7 | `true` | `["p"]` | `{"k": 2}` |

**`site`**

| `site` | `label` | `rank` |
|---|---|---|
| x | X1 | 1 |
| x | X2 | 2 |
| z | Z | 3 |
| `null` | N | 4 |

**`reading`**

| `at` | `kind` | `v` |
|---|---|---|
| 2026-03-28T23:30:00Z | a | 1 |
| 2026-03-29T01:10:00Z | a | 2 |
| 2026-03-29T01:20:00Z | b | 3 |
| 2026-03-29T04:00:00Z | a | `null` |

### What holds for every step

- **Columns.** A step gets rows with a fixed set of columns and gives rows with a fixed set. Columns keep their order, and new ones go at the end. A step that sets a column that's already there replaces it in place.
- **Unknown columns.** Lotaki refuses them before running: `unknown_column` *(decided)*. The crate has no schema, so they're empty, as in Go's memory. The sections don't repeat it.
- **Order.** The crate starts with the order its source gives. Lotaki starts with the order of the IDs, unless the source is a search or walk, which say it themselves. A step keeps the order unless its section says otherwise. "Not promised" means the crate and Lotaki may give any order, so add a `sort`.
- **No rows in, no rows out,** unless the section says otherwise.
- **Streams** says whether rows can leave before the last one came in. A step that doesn't stream moves to disk when it gets big *(decided)*. Go stops at 100,000 rows without telling you, see [Limits](#8-limits).
- **Errors** lists what's special. Every step can give `bad_shape`, `unknown_word` and `bad_value` for its own keys, before anything runs.
- **Mistakes in an expression** are `bad_expression` before running and `row_error` while running, with DTL's error inside.

### Keys of every step

`names` is a list of texts, `cond` a [condition](#conditions), `order` a list of `{field or expr, dir, nulls}`, `expr` a DTL expression as text, `pipe` a list of steps. `id` and `from` may be in all of them. In the sections below, a document line shows every key with an example or its default, and `...` stands for a list.

| `op` | Needed | May be there, and what it is without |
|---|---|---|
| `filter` | `where` cond | |
| `project` | `select` list, or `drop` names | Neither: `*` |
| `rename` | `map` object of texts, not empty | |
| `drop` | `columns` names | |
| `compute` | `as` text, `expr` expr | `kind` `"expr"`. With `"formula"`: `formula` and no `expr` |
| `sheet` | `formulas` list of `{as, expr}` or `{as, reduce}` | `onError` `"fail"`, `columnBudgetBytes` 0 |
| `transform` | `compute` list of `{as, expr}` or `{as, from}` | `drop` none, `replace` false |
| `cast` | `casts` list of `{field, to}` | In an entry, `onError` `"null"` |
| `dropNulls` | | `columns` all, `any` true |
| `fillNulls` | | `columns` all, `method` `"value"`, `value` null, `partitionBy` none, `orderBy` order of arrival |
| `flatten` | `field` text | `as` replaces `field`, `indexAs` none, `preserveEmpty` false |
| `unnestObject` | `field` text | `prefix` `""`, `drop` false |
| `nest` | `by` names, `into` text | `include` every column not in `by` |
| `pivot` | `columnKey` text, `valueField` text | `rowKeys` none, `aggregate` `"first"`, `fillValue` null, `prefix` `""` |
| `unpivot` | `nameAs` text, `valueAs` text | `idCols` none, `valueCols` all the others |
| `distinct` | | `by` all columns |
| `dedupe` | `by` names | `keep` `"first"`, `orderBy` order of arrival |
| `sample` | `n` whole number, or `ratio` number | `seed` 0, `method` `"random"` |
| `assert` | `expr` expr | `scope` `"row"`, `message` none |
| `timeBucket` | `field`, `interval`, `as` texts | `tz` `"UTC"`, `origin` 1970-01-01 |
| `gapfill` | `field`, `interval` texts | `start` first time, `end` last time, `method` `"null"`, `value` null, `groupBy` none, `carry` none |
| `sort` | `by` order | |
| `limit`, `skip` | `n` whole number | |
| `topPerGroup` | `n` whole number, `by` order | `partitionBy` none |
| `groupBy` | `keys` names | |
| `aggregate` | `aggs` list of `{fn, as}` | `keys` from `groupBy`. In an entry, `field`, `expr`, `args` |
| `histogram` | `field` text, `bins` whole number | `min`, `max` from the data, `asCount` `"count"`, `asStart` `"binStart"`, `asEnd` `"binEnd"` |
| `window` | `fn` text, `as` text, and `orderBy` order or `field` text, by function | `partitionBy` none, `offset` 1, `default` null |
| `lookup` | `dataset` text, `on` `{left, right}` | `as` none, `select` all, `mode` `"left"`, `where` none, `limit` none, `cacheTtlMs` 0 |
| `join` | `type` text, `dataset` text, `on` `{left, right}` | `as` none, `select` all, `where` none, `limit` none |
| `asofJoin` | `dataset`, `leftTime`, `rightTime` texts | `leftKey` and `rightKey` none, `direction` `"backward"`, `tolerance` none, `as`, `select`, `where`, `limit` as `lookup` |
| `crossJoin` | `dataset` text | `as`, `select`, `where`, `limit` as `lookup` |
| `intersect` | `sources` list of at least two `{pipe}` | `by` all columns |
| `except` | `left` `{pipe}`, `right` `{pipe}` | `by` all columns |
| `merge` | `sources` list of `{pipe}` | |
| `branch` | `when` expr, `then` pipe | `else` passes rows on |
| `tap` | | `label` none |
| `callFunction` | `name` text | `args` none, `as` none, `mode` `"perRow"`, `pure` false, `literalArgs` false |
| `callApp` | `appId` text | `method` `"transform"`, `payload` none, `capability` none, `batch` true, `dataset` none |
| `algo` | `name` text | `params` none |
| `asOf` | `at` time | |
| `match` | `columns` names, `for` text | `as` `"score"` |
| `near` | `field` text, `to` | `within` none, `as` `"score"` |
| `walk` | `links` names | `direction` `"out"`, `to` where the links end, `depthFrom` 1, `depth` 1, `rule` none, `path` false, `budget` the server's, `as` none |
| `with` | `link` text | `as` the link's name, `select` all, `where` none, `orderBy` by ID, `limit` none |
| `set` | `set` object, not empty | |
| `rows` | `rows` list of objects, or a parameter | |
| `returning` | `columns` names, or `["*"]` | |

An empty `by`, `columns`, `keys` or other list of names that's needed is `bad_shape`. One that may be left out is the same as not being there. Go accepts an empty `rowKeys` too.

### Filtering, choosing and naming columns

#### `filter`

**Document:** `{"op": "filter", "where": condition}`. **Text:** `where condition`.
**Columns:** the same. **Streams:** yes.

Keeps the rows for which the [condition](#conditions) is true. Unknown isn't true.

```dql
source asset | where price != 10 | select id
```

| `id` |
|---|
| 3 |

**Empty values:** see [section 5](#5-empty-values). **Errors:** `unknown_operator`, `too_deep`, `type_mismatch`, `missing_parameter`.

#### `project`

**Document:** `{"op": "project", "select": [...]}` or `{"op": "project", "drop": [...]}`, not both. An entry in `select` is a name, `{"field", "as"}`, or `{"expr", "as"}`. **Text:** ``select a, b as c, d = `a + b` ``, `select *`, `select except a, b`.
**Columns:** the ones in the list, in that order. `*` stands for every column that came in. With `drop`, everything but those. **Streams:** yes.

```dql
source asset
| select id, twice = `id * 2`
```

| `id` | `twice` |
|---|---|
| 1 | 2 |
| 2 | 4 |
| 3 | 6 |
| 4 | 8 |

- An expression sees the columns that came in, not the ones made in the same step. In Go it works through SQL and disappears in memory.
- `*` with others keeps both: `select *, x = ...` adds a column. In Go's memory `select *` gives rows without any columns.
- The same name twice is `name_taken`. `*` with `as` ignores the `as`.
- In the crate an unknown column is left out of the row, which reads as empty. Go does the same.

#### `rename`

**Document:** `{"op": "rename", "map": {"old": "new"}}`. **Text:** `rename old -> new, old2 -> new2`.
**Columns:** the same with other names, in the same places. **Streams:** yes.

All of them happen at once, so two columns can swap names. Go goes through them in random order: out of 200 swaps, 176 gave one result and 24 another, and both lose a column. A new name that belongs to a column you don't rename replaces that column, as in Go. In Lotaki you get the warning `column_replaced`. Two old names for the same new one are `name_taken`.

#### `drop`

**Document:** `{"op": "drop", "columns": [...]}`. **Text:** `drop a, b`.
**Columns:** the others. **Streams:** yes. A name that isn't there is ignored in the crate.

#### `compute`

**Document:** `{"op": "compute", "as": "x", "expr": "..."}`, or `{"kind": "formula", "formula": "...", "as": "x"}`. **Text:** ``compute x = `expression` ``, ``compute x = formula `...` ``. A number or a text in quotes is read as an expression, as in Go, and written back in backticks.
**Columns:** one more, or one replaced. The expression sees the old value. **Streams:** yes.

```dql
source asset | compute k = `coalesce(price, 0) + 1` | select id, k
```

| `id` | `k` |
|---|---|
| 1 | 11 |
| 2 | 1 |
| 3 | 6 |
| 4 | 11 |

A formula is written like in a spreadsheet and goes to the host, which turns it into an expression *(read)*. Without a host for it: `not_supported`. **Empty values:** DTL counts an empty value as 0 in `price + 1`. Lotaki refuses that and asks what empty means *(decided)*. **Errors:** `bad_expression`, `row_error`.

#### `transform`

**Document:** `{"op": "transform", "compute": [{"as", "expr"} or {"as", "from"}], "drop": [...], "replace": true}`. **Text:** ``transform x = `expression`, y from column drop a, b replace``.
**Columns:** those that came in, plus the new ones, minus `drop`. With `replace`, only the new ones. **Streams:** yes.

Several columns in one step. They're worked out in order and each sees the ones before it. `from` copies a column. `drop` happens at the end.

```dql
source asset
| transform x = `id * 2`, y = `x + 1`, z from site drop tags, meta, ok, weight, price, name
```

| `id` | `site` | `x` | `y` | `z` |
|---|---|---|---|---|
| 1 | x | 2 | 3 | x |
| 2 | x | 4 | 5 | x |
| 3 | y | 6 | 7 | y |
| 4 | `null` | 8 | 9 | `null` |

**Errors:** as `compute`. An entry with both or neither of `expr` and `from` is `bad_shape`.

#### `sheet`

**Document:** `{"op": "sheet", "formulas": [{"as", "expr"} or {"as", "reduce"}], "onError": "fail", "columnBudgetBytes": 0}`. **Text:** ``sheet x = `expression`, total = reduce `sum(x)` onError null budget 1000000``.
**Columns:** one more for each formula, in the order they're written. **Streams:** no, except when there's no `reduce`.

Formulas that may use each other. `expr` gives a value for each row. `reduce` works on whole columns and gives one value that's put in every row. The step finds the order itself.

```dql
source asset
| select id, price
| sheet d = `id * 2`, t = reduce `sum(d)`, share = `d / t`
```

| `id` | `price` | `d` | `share` | `t` |
|---|---|---|---|---|
| 1 | 10 | 2 | 0.1 | 20 |
| 2 | `null` | 4 | 0.2 | 20 |
| 3 | 5 | 6 | 0.3 | 20 |
| 4 | 10 | 8 | 0.4 | 20 |

- In `reduce` a column is a list of its values: `sum(x)`, `max(x) - min(x)`, any DTL function on lists. `sum`, `avg`, `min`, `max` and `count` of one column leave empty values out. Other functions see them.
- **Over nothing but empties** a `sum` is 0 and a `count` is 0. The others are empty *(decided)*. In a Go sheet the sum is empty.
- In Go a total is handed to the database, which only knows the steps *it* ran. After `rename | where id == 2` the total still covers every row, and after `compute` it covers the old values. Rust uses the rows and values that arrive. In Go this happens in memory too.
- `onError: "null"` leaves a cell empty when its formula fails, and counts it. `fail` stops the query. The answer has at most the first 100 errors, with row numbers and without values.
- `columnBudgetBytes` limits the memory for columns, 0 is the default of the engine. Going over is `limit_memory` *(read)*.
- `parser.Validate` in Go refuses every document with a sheet, because it has no DTL at hand. Running one works.
- **Errors:** `circular` with the names in the circle, `name_taken`, `unknown_column` (in the crate too), `bad_shape` for both or neither of `expr` and `reduce`.

### Cleaning up

#### `cast`

**Document:** `{"op": "cast", "casts": [{"field", "to", "onError"}]}`. **Text:** `cast a to int, b to float or skip`.
**Columns:** the same, with other types. **Streams:** yes.

```dql
source texts
| cast s to int
```

| `id` | `s` |
|---|---|
| 1 | 7 |
| 2 | `null` |
| 3 | `null` |
| 4 | `null` |
| 5 | `null` |
| 6 | `null` |

| To | From | Becomes |
|---|---|---|
| `int` | Float | Cut towards zero: 1.9 is 1, -1.7 is -1 |
| | Text | A whole number. `"1.5"` and `" 7 "` fail |
| | Yes or no | 1 or 0 |
| `float` | Whole number, text | A float. Yes or no fails |
| `bool` | Number | 0 is no, everything else is yes |
| | Text | `true`, `t`, `1` and `false`, `f`, `0`, in lower, upper or title case |
| `string` | Anything | As DTL writes a value as text |
| `timestamp` | Whole number | Seconds since 1970 |
| | Text | A date and time, see [`timeBucket`](#timebucket) |

- `onError`: `null` (default) leaves it empty, **`skip` drops the whole row**, `fail` stops with `cast_failed`.
- An empty value stays empty and never fails.
- Go's message for `fail` has the value in it, `parsing "zz"`. Rust names the column and the row number.
- Go only notices an unknown `onError` when the first row arrives. Rust refuses it before.

#### `dropNulls`

**Document:** `{"op": "dropNulls", "columns": [...], "any": true}`. **Text:** `dropNulls a, b any`, `dropNulls * all`, `dropNulls`.
**Columns:** the same. **Streams:** yes.

Drops a row when one of the columns is empty (`any`, the default) or when all of them are (`all`). Without `columns` it looks at every column.

```dql
source asset | dropNulls price, site any | select id
```

| `id` |
|---|
| 1 |
| 3 |

#### `fillNulls`

**Document:** `{"op": "fillNulls", "columns": [...], "method": "value", "value": 0, "partitionBy": [...], "orderBy": [...]}`. **Text:** `fillNulls a, b with 0`, `fillNulls a method lastValue partitionBy site orderBy id`.
**Columns:** the same. **Streams:** `value` and `zero` do, and `lastValue` without `partitionBy` and `orderBy`.

```dql
source asset | fillNulls price method lastValue | select id, site, price
```

| `id` | `site` | `price` |
|---|---|---|
| 1 | x | 10 |
| 2 | x | 10 |
| 3 | y | 5 |
| 4 | `null` | 10 |

| Method | An empty value becomes |
|---|---|
| `value` (default) | `value` |
| `zero` | 0 |
| `mean` | The average of the numbers in the group. A column without numbers stays as it is |
| `lastValue` | The last value above it in the group |
| `nextValue` | The next value below it in the group |

`partitionBy` makes groups and empty keys are one group. `orderBy` decides what's above and below, and doesn't change the order of the rows. Without `columns`: every column. Go takes the columns of the first row *(read)*.

#### `dedupe`

**Document:** `{"op": "dedupe", "by": [...], "keep": "first", "orderBy": [...]}`. **Text:** `dedupe by a, b keep last orderBy c desc`.
**Columns:** the same. **Streams:** without `orderBy` and with `keep first`. **Order:** with `orderBy`, the rows come out in that order. With `keep last`, a row stands where the last one was.

One row for each different set of values in `by`. Empties count as the same.

```dql
source asset
| dedupe by price orderBy id desc
| select id, price
```

| `id` | `price` |
|---|---|
| 4 | 10 |
| 3 | 5 |
| 2 | `null` |

#### `sample`

**Document:** `{"op": "sample", "n": 100, "ratio": 0.1, "seed": 0, "method": "random"}`, with `n` or `ratio`. **Text:** `sample 100 seed 7`, `sample ratio 0.1 method systematic`.
**Columns:** the same. **Streams:** no. **Order:** as they came in.

A part of the rows. `n` at or above the number of rows gives all of them. `ratio` is above 0 and at most 1, and takes `rows * ratio` cut to a whole number, at least one. `systematic` takes every row at `floor(i * rows / n)`.

- The same seed gives the same rows. Without a seed it's 0, so it doesn't change either *(proposed)*.
- **Rust picks other rows than Go.** Go's random numbers come from its own library. Rust uses SplitMix64 started with the seed, and fills a reservoir: the first `n` rows go in, and row `i` (from 0) replaces place `r % (i + 1)` when that's below `n`. The cases check how many rows come back *(proposed)*.
- `n` of 0 or less is `bad_value`. Go returns every row for `-1`.

#### `assert`

**Document:** `{"op": "assert", "expr": "...", "scope": "row", "message": "..."}`. **Text:** ``assert `expression` overall message "..." ``.
**Columns:** the same. **Streams:** with `row`.

Stops the query with `assert_failed` when the expression isn't true. With `row` it's asked for each row. With `overall` it's asked once, with `count` for the number of rows and nothing else, also when there are none. The error has your message and the number of the row, starting at 0. An empty answer isn't true.

### Changing the shape

#### `flatten`

**Document:** `{"op": "flatten", "field": "tags", "as": "tag", "indexAs": "i", "preserveEmpty": true}`. **Text:** `flatten tags as tag index i keepEmpty`.
**Columns:** plus `as` and `indexAs`. Without `as` the value replaces the list. **Streams:** yes.

One row for each entry of a list.

```dql
source asset | flatten tags as tag | select id, tags, tag
```

| `id` | `tags` | `tag` |
|---|---|---|
| 1 | `["p", "q"]` | p |
| 1 | `["p", "q"]` | q |
| 4 | `["p"]` | p |

- `indexAs` counts from 0.
- A row with an empty value, an empty list or something that isn't a list gives nothing. With `preserveEmpty` it gives one row where the value and the index are empty. A column that can't hold a list is `type_mismatch` in Lotaki.

#### `unnestObject`

**Document:** `{"op": "unnestObject", "field": "meta", "prefix": "m_", "drop": true}`. **Text:** `unnestObject meta prefix m_ drop`.
**Columns:** plus one for each key, sorted by name. **Streams:** in Lotaki, where the column says which keys it has. In the crate the keys are only known at the end, so it doesn't *(proposed)*.

Turns the keys of an object into columns. A column with that name is replaced. `drop` takes the object away.

```dql
source asset | unnestObject meta prefix m_ | select id, m_k, m_id
```

| `id` | `m_k` | `m_id` |
|---|---|---|
| 1 | 1 | 9 |
| 2 | `null` | `null` |
| 3 | `null` | `null` |
| 4 | 2 | `null` |

A row whose value isn't an object keeps its columns and gets empties for the others. In Go it also keeps the old column, even with `drop`. In Rust `drop` always drops it, because every row has the same columns *(proposed)*. A JSON column with no known keys can't be used in Lotaki without naming them: `keys_needed`. Pick them with `compute` *(proposed)*.

#### `nest`

**Document:** `{"op": "nest", "by": [...], "into": "items", "include": [...]}`. **Text:** `nest by site into items include id, price`.
**Columns:** `by`, then `into`, a list of objects. **Streams:** no. **Order:** groups by their first row, and rows inside as they came.

```dql
source asset | nest by site into items include id, price
```

| `site` | `items` |
|---|---|
| x | `[{"id": 1, "price": 10}, {"id": 2, "price": null}]` |
| y | `[{"id": 3, "price": 5}]` |
| `null` | `[{"id": 4, "price": 10}]` |

Without `include` the objects have every column that isn't in `by`. Empty keys are one group. `into` with the name of a key is `name_taken` *(proposed)*. Go replaces the key.

#### `pivot`

**Document:** `{"op": "pivot", "rowKeys": [...], "columnKey": "month", "valueField": "price", "aggregate": "sum", "fillValue": 0, "prefix": "m_"}`. **Text:** `pivot month, sum(price) for site fill 0 prefix m_`. Without `rowKeys` you write `single`, and get one row.
**Columns:** `rowKeys`, then one for each different value in `columnKey`, sorted by name as text. **Streams:** no. **Order:** by the first row of each key.

Turns values into columns.

```dql
source asset | pivot site, sum(price) for id
```

| `id` | `""` | `x` | `y` |
|---|---|---|---|
| 1 | `null` | 10 | `null` |
| 2 | `null` | 0 | `null` |
| 3 | `null` | `null` | 5 |
| 4 | 10 | `null` | `null` |

- `aggregate` is `first` (default), `last`, `sum`, `avg`, `count`, `min` or `max`. It works as in [`aggregate`](#aggregate): `avg`, `min` and `max` skip empty values, and `count` counts the ones that aren't *(proposed)*. In Go `avg`, `min` and `max` count an empty value as 0 and `count` counts it too, so the average of 10 and nothing is 5.
- `first` and `last` take the row's value, also when it's empty.
- `fillValue` is for places where there were no rows. A place whose rows are all empty gets what the function gives over nothing: 0 for `sum` and `count`, empty for the others.
- An empty value in `columnKey` makes a column with the name `""` plus the prefix.
- A new column with the name of a row key is `name_taken` *(proposed)*.
- **Limits:** 1,000 columns, and 10 million cells: `limit_size` *(read)*.
- The columns depend on the data. So in Lotaki a later step may only name one with a `pivot` whose `columnKey` has known values. Otherwise it's checked while running *(proposed)*.

#### `unpivot`

**Document:** `{"op": "unpivot", "idCols": [...], "valueCols": [...], "nameAs": "k", "valueAs": "v"}`. **Text:** `unpivot price, weight to (k, v) keep id`.
**Columns:** `idCols`, `nameAs`, `valueAs`. **Streams:** yes. **Order:** for each row, the columns in the order they're listed.

Turns columns into rows.

```dql
source asset
| unpivot price, weight to (k, v) keep id
```

| `id` | `k` | `v` |
|---|---|---|
| 1 | price | 10 |
| 1 | weight | 1.9 |
| 2 | price | `null` |
| 2 | weight | `null` |
| 3 | price | 5 |
| 3 | weight | 2 |
| 4 | price | 10 |
| 4 | weight | -1.7 |

Without `valueCols`: every column that isn't in `idCols`, by name. Empty values give a row too. If the columns have different types the result is JSON in Lotaki, except whole numbers with floats, which become floats *(proposed)*.

### Order and size

#### `sort`

**Document:** `{"op": "sort", "by": [{"field" or "expr", "dir": "asc", "nulls": "last"}]}`. **Text:** ``sort a, b desc, expr `len(name ?? "")` nulls first``.
**Columns:** the same. **Streams:** no.

```dql
source asset | sort price | select id, price
```

| `id` | `price` |
|---|---|
| 3 | 5 |
| 1 | 10 |
| 4 | 10 |
| 2 | `null` |

- **Empties are last in both directions,** unless you say `nulls first` *(proposed)*. In memory Go treats an empty value as the lowest: first going up, last going down. In SQL it depends on the database: Postgres puts them last going up and first going down.
- Rows that are equal keep the order they came in. In Lotaki they came in by ID, so the ID breaks ties *(decided)*, and paging is steady.
- Texts are sorted by their bytes: `Z` comes before `a`, and `Zed`, `a_c`, `ab`, `abd`, `Öl` are in order. No before yes. Lists and objects can't be sorted: `type_mismatch` in Lotaki. The crate sorts them by their text, as Go does *(read)*.
- In a column with different types, the crate puts numbers first, then texts, then the rest *(proposed)*.
- Go accepts `expr` and ignores it. It reads any `dir` it doesn't know as `asc` in a pipe, and refuses it in the classic form.

#### `limit` and `skip`

**Document:** `{"op": "limit", "n": 10}`, `{"op": "skip", "n": 10}`. **Text:** `limit 10`, `skip 10`.
**Columns:** the same. **Streams:** yes. `limit` stops the steps before it.

`limit` keeps the first `n` rows and `skip` drops them. Below 0 is `bad_value`. They work on the rows that arrive, wherever they stand:

```dql
source asset | limit 2 | aggregate count(*) as c
```

| `c` |
|---|
| 2 |

`limit 0` gives no rows. In Go's memory it means *no limit*. Two limits give the smaller one and two skips add up. Through SQL, Go uses only the last of two.

#### `topPerGroup`

**Document:** `{"op": "topPerGroup", "n": 3, "by": [order], "partitionBy": [...]}`. **Text:** `topPerGroup 3 by site orderBy price desc`. Note that `by` in the text is `partitionBy` in the document.
**Columns:** the same. **Streams:** no. **Order:** groups by their first row, and the order you gave inside.

The first `n` rows of each group. Without groups, of everything.

```dql
source asset | topPerGroup 1 by site orderBy id desc | select id, site
```

| `id` | `site` |
|---|---|
| 2 | x |
| 3 | y |
| 4 | `null` |

`n` has to be above 0. Empties sort as in `sort`, and equal rows stay as they came.

#### `distinct`

**Document:** `{"op": "distinct", "by": [...]}`. **Text:** `distinct`, `distinct by a, b`.
**Columns:** the same. **Streams:** yes, and it remembers the keys it has seen.

Keeps the first row for each different set of values, over all columns or those in `by`. Empties are the same as each other. `1` and `1.0` are the same.

### Groups and totals

#### `groupBy`

**Document:** `{"op": "groupBy", "keys": [...]}`. **Text:** `groupBy a, b`.

Only sets the keys for the next `aggregate`. The rows go on unchanged. Any step in between makes it forget them, except `tap`, as in Go. `aggregate ... by a, b` says the same in one step and is what the classic form becomes. A `groupBy` that nothing uses gives the warning `groupby_unused` *(proposed)*.

#### `aggregate`

**Document:** `{"op": "aggregate", "keys": [...], "aggs": [{"fn", "field", "expr", "args", "as"}]}`. **Text:** ``aggregate count(*) as n, sum(price) as total, percentile(price, 90) as p90, countif(expr `price > 5`) as big, expr `total / n` as mean by site``.
**Columns:** the keys, then each total. **Streams:** no. **Order:** not promised.

```dql
source asset | aggregate count(*) as c, sum(price) as s, avg(price) as a, min(price) as lo, max(price) as hi
```

| `a` | `c` | `hi` | `lo` | `s` |
|---|---|---|---|---|
| 8.333333 | 4 | 10 | 5 | 25 |

| `fn` | Gives | Over nothing |
|---|---|---|
| `COUNT` | Rows with `*` or without `field`. Otherwise the values that aren't empty | 0 |
| `COUNT_DISTINCT` | Different values, without empties | 0 |
| `SUM` | The sum. Whole numbers stay whole, and too large is `overflow` | **0** |
| `AVG` | The average, a float | Empty |
| `MIN`, `MAX` | By the order of `sort` | Empty |
| `MEDIAN` | The middle value, or the average of two | Empty |
| `PERCENTILE` | `args: [p]`, 50 without. `p` up to 1 is a part, above 1 a percentage. Straight line between two values | Empty |
| `VARIANCE`, `STDEV` | Of a sample, divided by one less than the number. One value gives empty | Empty |
| `FIRST`, `LAST` | The first or last value that isn't empty | Empty |
| `ARRAY_AGG` | A list of the values that aren't empty | `[]` |
| `STRING_AGG` | The values as text with `args: [separator]` between them, `","` without | Empty |
| `COUNTIF` | Rows where `expr` is true. With only a `field`, where that counts as true | 0 |
| `SUMIF` | The sum of `field` where `expr` is true | 0 |
| `EXPR` | `expr` over lists of the columns, with the keys and the totals before it by name | Whatever it gives |

- **`expr` works for every function** in place of `field` *(proposed)*: ``sum(expr `price * 2`)``. Go only uses it for the last three and ignores it for the others, so that sum is 0.
- `SUMIF` without `expr` is `bad_shape`. Go gives 0.
- **Without keys you get exactly one row, also from no rows.** With keys, no rows give no rows. Empty keys are one group.
- The sum over nothing is 0 in Go's memory and empty in the SQL it writes. `languages.md` has settled 0 *(decided)*.
- In the crate, a text that's a number counts in `SUM` and `AVG`, and other texts are left out, as in Go's memory: "7", "zz" and "1.5" give 8.5. Lotaki refuses to add up texts: `type_mismatch`.
- `keys` here win over a `groupBy` before it. When Go sends the step to the database, it's the other way round, or the keys are lost.
- `FIRST`, `LAST`, `ARRAY_AGG` and `STRING_AGG` go by the order of the rows that arrive. Put a `sort` before it.
- **Errors:** `unknown_function`, `name_taken`, `bad_expression`, `overflow`.

#### `histogram`

**Document:** `{"op": "histogram", "field": "price", "bins": 10, "min": 0, "max": 100, "asCount": "count", "asStart": "binStart", "asEnd": "binEnd"}`. **Text:** `histogram price bins 10 min 0 max 100 count n start from_ end to_`. `histogram price, 10` is Go's form and still works.
**Columns:** `asStart`, `asEnd`, `asCount`. **Streams:** no. **Order:** by the start.

Counts values in ranges of the same width.

```dql
source asset | histogram price bins 2
```

| `binEnd` | `binStart` | `count` |
|---|---|---|
| 7.5 | 5 | 1 |
| 10 | 7.5 | 2 |

- A range includes its start and not its end, except for the last one, which includes both.
- `min` and `max` come from the data when you leave them out. When they're equal, each range is 1 wide.
- Values outside aren't counted. Go counts one that's less than a range below `min` in the first range.
- Empty values aren't counted. No rows give no rows. Rows without a single number give `no_range`, unless `min` and `max` are both given.
- `bins` is 1 to 10,000.

#### `window`

**Document:** `{"op": "window", "fn", "field", "offset", "default", "partitionBy": [...], "orderBy": [...], "as"}`. **Text:** `window lag(price, offset 2, default 0) over (partitionBy site orderBy id desc) as before`.
**Columns:** plus `as`. **Streams:** no. **Order:** as the rows came in.

A value for each row that depends on the others in its group.

```dql
source asset
| window row_number() over (partitionBy site orderBy id desc) as w
| select id, site, w
```

| `id` | `site` | `w` |
|---|---|---|
| 1 | x | 2 |
| 2 | x | 1 |
| 3 | y | 1 |
| 4 | `null` | 1 |

| `fn` | Gives |
|---|---|
| `row_number` | 1, 2, 3 in the order |
| `rank` | The same, but equal rows share a number and the next one jumps |
| `dense_rank` | The same without a jump |
| `lag`, `lead` | The value of `field` in the row `offset` before or after (1 without), or `default` when there's no such row |
| `first_value`, `last_value` | Of the *whole* group. In SQL `last_value` stops at the current row unless you say otherwise |

The first three need `orderBy`, and the others need `field`: `bad_shape`. `offset` has to be above 0. Go makes 1 of it. `default` isn't used for a row that's there and empty.

### Time

**A time** in a text is RFC 3339: `2026-03-29T01:10:00Z`, with a fraction or an offset if you like. A date alone, `2026-03-29`, is midnight in UTC *(proposed)*. A whole number, also inside a text, counts from 1970: seconds, or milliseconds from 10^12, microseconds from 10^15 and nanoseconds from 10^18. Anything else is `bad_time`. Go reads the digits at the start of a text and stops there, so `"2024-01-01"` is 2,024 seconds after 1970. Rust needs the whole text to fit.

**A time in a result** is written in UTC with `Z`, and with as many digits after the point as it needs. Go always cuts it to whole seconds, so buckets of 500 ms all come out as whole seconds.

**An interval** is a number and a unit, or several together from large to small: `90s`, `1h30m`, `1d`, `2w`. Units are `ns`, `us`, `ms`, `s`, `m`, `h`, and alone also `d` and `w`. Months and years are `bad_value`, because their length changes. So is 0.

#### `timeBucket`

**Document:** `{"op": "timeBucket", "field": "at", "interval": "1h", "as": "hour", "tz": "Europe/Stockholm", "origin": "..."}`. **Text:** `timeBucket at by "1h" as hour tz "Europe/Stockholm" origin "..."`.
**Columns:** plus `as`, a time. **Streams:** yes.

The start of the interval a time falls in.

```dql
source reading
| timeBucket at by "1h" as t
| select at, t
```

| `at` | `t` |
|---|---|
| 2026-03-28T23:30:00Z | 2026-03-28T23:00:00Z |
| 2026-03-29T01:10:00Z | 2026-03-29T01:00:00Z |
| 2026-03-29T01:20:00Z | 2026-03-29T01:00:00Z |
| 2026-03-29T04:00:00Z | 2026-03-29T04:00:00Z |

- Intervals are counted from `origin`, or from 1970-01-01 at midnight. That was a Thursday, so **weeks start on a Thursday**. For Mondays, use `origin "1970-01-05T00:00:00Z"`.
- **`tz` does nothing in Go.** It checks that the zone exists and then counts in UTC. In Rust, an interval of whole days follows the calendar of that zone, so a day can be 23 or 25 hours long. Shorter intervals are counted from midnight on 1970-01-01 in that zone, in real time *(proposed)*. With `origin`, days are counted from its date in that zone.
- An empty time gives an empty bucket *(proposed)*. Go stops with an error.
- **Errors:** `bad_time`, `bad_value` for an interval or zone.

#### `gapfill`

**Document:** `{"op": "gapfill", "field": "t", "interval": "1h", "start": "...", "end": "...", "method": "null", "value": 0, "groupBy": [...], "carry": [...]}`. **Text:** `gapfill t by "1h" start "..." end "..." with 0 groupBy site carry name`. `with v` is `method: "value"`.
**Columns:** the same. **Streams:** no. **Order:** groups by their first row, and by time inside.

Adds rows for intervals where nothing happened. Put it after `timeBucket` and `aggregate`.

```dql
source reading
| timeBucket at by "1h" as t
| groupBy t
| aggregate max(v) as v
| gapfill t by "1h" method lastValue
```

| `v` | `t` |
|---|---|
| 1 | 2026-03-28T23:00:00Z |
| 1 | 2026-03-29T00:00:00Z |
| 3 | 2026-03-29T01:00:00Z |
| 3 | 2026-03-29T02:00:00Z |
| 3 | 2026-03-29T03:00:00Z |
| `null` | 2026-03-29T04:00:00Z |

- There's a point at the first time and then one every interval, up to the last time, in each group. `start` and `end` replace the first and the last, and count themselves.
- A new row comes in for a point when no row's time is from that point up to the next one *(proposed)*. **Rows that came in are never lost** *(proposed)*. Go keeps at most one row for each point and drops the others without a word, also those outside `start` and `end`.
- The new row has the time, the `groupBy` values, and the `carry` columns from the row before it. The other columns are empty (`null`, the default), 0 (`zero`), the ones from the row before (`lastValue`), or `value`. `zero` and `value` only fill columns of that type and leave the others empty *(proposed)*. Go puts a 0 in a text column too.
- With no rows, no `groupBy` and both `start` and `end` you get every point *(proposed)*.
- **`from` can't be used in Go.** The start is called `from` there, which every step already uses for a step's ID, so it always fails. The new names are `start` and `end`. `to` is still read.
- An empty time is `bad_time`. An unknown `method` is `unknown_word`. Go does nothing about the second.
- More points than the limit is `too_many_rows`.

#### `asofJoin`

**Document:** `{"op": "asofJoin", "dataset": "quote", "leftTime": "at", "rightTime": "at", "leftKey": "kind", "rightKey": "kind", "as": "q", "select": [...], "direction": "backward", "tolerance": "5m", "where": condition, "limit": 100}`. **Text:** `asofJoin quote on at == at by kind == kind as q select p nearest tolerance "5m" where (p > 1) limit 100`.
**Columns:** as `lookup`. **Streams:** the rows do, and the other table is held in memory.

For each row, the row of the other table that was valid at that time.

```dql
source reading
| asofJoin quote on at == at as q select p
```

| `at` | `kind` | `v` | `q_p` |
|---|---|---|---|
| 2026-03-28T23:30:00Z | a | 1 | `null` |
| 2026-03-29T01:10:00Z | a | 2 | 10 |
| 2026-03-29T01:20:00Z | b | 3 | 20 |
| 2026-03-29T04:00:00Z | a | `null` | 30 |

- `backward` (default) takes the last one at or before, `forward` the first one at or after, `nearest` the closest, and the earlier one when both are as far.
- `tolerance` is the largest distance, included.
- Keys have to be equal, and an empty key matches nothing. Give both or neither.
- Several with the same time: `backward` takes the last of them and `forward` the first. `nearest` does the same on the side it picks.
- Every row stays. Without a match, or with an empty time, the new columns are empty. In the Go library they aren't there at all.

### Other tables

A step that names a table reads it with the caller's own access, as its own source, at the same moment as the rest of the query *(decided)*. `where` and `limit` work on the other table before anything is matched. `select` picks its columns.

**Names of the columns.** With `as: "s"` a column `label` comes in as `s_label`. Without `as` it comes in as `label` and replaces a column with that name. In Lotaki a replaced column gives the warning `column_replaced`.

#### `lookup`

**Document:** `{"op": "lookup", "dataset": "site", "on": {"left": "site", "right": "site"}, "as": "s", "select": [...], "mode": "left", "where": condition, "limit": 100, "cacheTtlMs": 0}`. **Text:** `lookup site on site == site as s select label inner where (rank > 1) limit 100 cache 1000`.
**Columns:** plus those of the other table. **Streams:** the rows do.

Brings in one row of another table. It never makes more rows.

```dql
source asset
| lookup site on site == site as s
| select id, s_label, s_rank
```

| `id` | `s_label` | `s_rank` |
|---|---|---|
| 1 | X2 | 2 |
| 2 | X2 | 2 |
| 3 | `null` | `null` |
| 4 | `null` | `null` |

- **When several rows match, the last one wins,** as in Go. In Lotaki last means the highest ID, or the last one by `limit` and `where` in that order. A match on a column that isn't unique gives the warning `several_matches` *(proposed)*. For all of them use [`join`](#join).
- An empty key matches nothing. `1` and `1.0` match.
- `left` (default) keeps rows without a match, with empty columns, and they're there also when the other table is empty. Go leaves the columns out in some of these cases, and the result is the same if you count missing as empty. `inner` drops the row.
- `cacheTtlMs` lets a host keep the other table for that long *(read)*. Lotaki ignores it with a warning, because an old copy would break "same moment" *(proposed)*.

#### `join`

New, because the classic form can multiply rows and no step of the pipe does it.

**Document:** `{"op": "join", "type": "inner", "dataset": "site", "on": {"left", "right"}, "as": "s", "select": [...], "where": condition, "limit": 100}`. **Text:** `join left site on site == site as s select label where (rank > 1)`.
**Columns:** plus those of the other table. **Streams:** `inner` and `left`.

```dql
source asset
| select id, site
| join left site on site == site as s select label
| sort id, s_label
```

| `id` | `site` | `s_label` |
|---|---|---|
| 1 | x | X1 |
| 1 | x | X2 |
| 2 | x | X1 |
| 2 | x | X2 |
| 3 | y | `null` |
| 4 | `null` | `null` |

One row for each pair that matches. `left` keeps rows without a match, `right` keeps the other table's, `full` both. An empty key matches nothing. **Order:** by the left row, then by the right one. Right rows without a match come at the end. Without `as`, a right column replaces a left one also when it's empty, as in Go's classic form.

#### `crossJoin`

**Document:** `{"op": "crossJoin", "dataset": "site", "as": "s", "select": [...], "where": condition, "limit": 100}`. **Text:** `crossJoin site as s select label`.
**Columns:** plus those of the other table. **Streams:** the rows do. **Order:** by the left row, then the right one.

Every row with every row of the other table. If that one is empty you get no rows. In Lotaki, a `crossJoin` where the other table has no `limit` and may have more than 1,000 rows gives a warning *(proposed)*.

#### `with`

See [New reading steps](#with-1).

### Pipes in a step

These four send the rows that arrive through one or more pipes. Every pipe gets the same rows. An empty pipe passes them on. Go refuses that in `merge` and `except`, where you write `tap` instead, and allows it in `intersect`. Rust refuses it in `merge`, as Go does, and allows it in `intersect` and `except` *(proposed)*. Pipes nest up to 8 levels, `too_deep` *(read)*.

A source in `sources`, `left` and `right` is `{"pipe": [...]}`.

#### `merge`

**Document:** `{"op": "merge", "sources": [{"pipe": [...]}, ...]}`. **Text:** `merge (where a == 1), (limit 3)`.
**Columns:** all of them, in the order they're first met. A column a pipe doesn't have is empty. Two pipes with different types for a column are `type_mismatch` in Lotaki. **Streams:** the output does, but the rows that came in are kept until the last pipe has read them. **Order:** the first pipe's rows, then the second's. A row can appear twice.

```dql
source asset
| select id, price
| merge (where price == 10), (compute z = `id * 2` | limit 1)
```

| `id` | `price` | `z` |
|---|---|---|
| 1 | 10 | `null` |
| 4 | 10 | `null` |
| 1 | 10 | 2 |

#### `branch`

**Document:** `{"op": "branch", "when": "expression", "then": [...], "else": [...]}`. **Text:** ``branch `id > 2` then (compute z = `1`) else (limit 1)``.
**Columns:** as `merge`. **Streams:** the first part. **Order:** the rows from `then`, and *after* them the rows from `else`.

Rows where the expression is true go through `then`, the others through `else`. Without `else` the others go on as they are. An empty answer isn't true.

```dql
source asset
| select id, price
| branch `id > 2` then (compute z = `1`)
```

| `id` | `price` | `z` |
|---|---|---|
| 3 | 5 | 1 |
| 4 | 10 | 1 |
| 1 | 10 | `null` |
| 2 | `null` | `null` |

#### `intersect`

**Document:** `{"op": "intersect", "sources": [...], "by": [...]}`, with at least two sources. **Text:** `intersect (where a == 1), (where b == 2) by id`.
**Columns:** those of the first pipe. **Streams:** no. **Order:** as the first pipe gave them.

Rows of the first pipe that are in all the others too, compared by the columns in `by` or by every column. Empties are the same as each other here, and doubles in the first pipe stay.

#### `except`

**Document:** `{"op": "except", "left": {"pipe": [...]}, "right": {"pipe": [...]}, "by": [...]}`. **Text:** `except (tap), (where price == 10) by id`.
**Columns:** those of the left pipe. **Streams:** no. **Order:** as the left pipe gave them.

Rows of the left pipe that aren't in the right one. Compared as in `intersect`.

```dql
source asset
| select id, price
| except (tap), (where id == 1) by price
```

| `id` | `price` |
|---|---|
| 2 | `null` |
| 3 | 5 |

#### `tap`

**Document:** `{"op": "tap", "label": "after the filter"}`. **Text:** `tap`, `tap "after the filter"`.
**Columns:** the same. **Streams:** yes. Does nothing. It gives the numbers about that place in the query a name.

### Calls

These three run something that isn't part of DQL. [Section 8](#who-may-call-out) says who may.

#### `callFunction`

**Document:** `{"op": "callFunction", "name": "demo::double", "args": {"x": "$price"}, "as": "z", "mode": "perRow", "pure": true, "literalArgs": false}`. **Text:** `callFunction demo::double mode batch pure args {"x": "$price"} literal as z`.
**Columns:** plus `as`. Without `as`: an object spreads into columns, and anything else goes into `_result`. **Streams:** with `perRow`.

```dql
source asset | callFunction demo::double args {"x": "$price"} as z | select id, z
```

| `id` | `z` |
|---|---|
| 1 | 20 |
| 2 | `null` |
| 3 | 10 |
| 4 | 20 |

- `perRow` (default) calls once for each row. `batch` calls once for all, with the rows in `rows` when `args` doesn't have that name, and the answer goes into every row, or becomes the rows when it's a list of objects *(read)*.
- `"$price"` in `args` is that column's value in this row. With `literalArgs` it's just a text.
- `pure` says that the same arguments give the same answer, so a call can be skipped or remembered. It's what a function's own mark says in Lotaki. If the two disagree it's `bad_value` *(proposed)*.
- **Errors:** `unknown_service`, `host_failed`.

#### `callApp`

**Document:** `{"op": "callApp", "appId": "report", "method": "transform", "payload": {...}, "capability": "...", "batch": true, "dataset": "..."}`. **Text:** `callApp "report".run {"a": 1} capability c each dataset d`. `each` is `batch: false`.
**Columns:** whatever the app gives. In Lotaki the app declares them, and otherwise they're JSON *(proposed)*. **Streams:** with `each`.

Sends the rows to an app and goes on with the rows it gives back. When it gives none back, the old ones go on. Go calls it even for no rows. `as` is accepted and ignored in Go, and `unknown_key` in Rust.

#### `algo`

**Document:** `{"op": "algo", "name": "first", "params": {...}}`. **Text:** `algo first {"k": 3}`.
**Columns:** whatever the algorithm says. **Streams:** no.

Runs an algorithm that the host has registered on all rows. **Errors:** `unknown_service` before running, `host_failed`.

### New reading steps

What they do and where they can go is *(decided)*. The keys, the words and the columns are *(proposed)*.

| Step | Where |
|---|---|
| `asOf` | Right after the source, once |
| `match`, `near`, `walk` | After the source, `filter`, `asOf` and each other. Not after a step that groups, limits, sorts or changes columns: `wrong_place` |
| `with` | Anywhere the row still has its link column |

Go skips the cases for them. They only work in Lotaki, or in a crate whose host has the index.

#### `asOf`

**Document:** `{"op": "asOf", "at": "2026-01-01T00:00:00Z"}`. **Text:** `asOf "2026-01-01T00:00:00Z"`, `asOf $t`.
**Columns:** the same.

Reads **the whole query** at an earlier moment: every table it names, searches and walks too. The answer is what a query at that moment would have given, with these exceptions:

- Access is today's *(decided)*. Today's rules have to say yes to the old version **and** to the row as it is now. So a note that was private in March stays closed as it was in March, and making a row private hides its past.
- **A row that's been deleted since** isn't there, except for full access *(decided)*. Otherwise deleting something would open it.
- **A column is hidden** if the rules hide it in the old version or in the row as it is now *(proposed)*.
- Tables and columns are today's. A column added later is empty *(proposed)*.
- `now()` is still the present moment. The moment you asked for is a parameter you already have *(proposed)*.
- What was erased stays erased *(decided)*.

It works for as long as history is kept for the table: `history_gone`. A moment in the future is `bad_value`. In a write it's `wrong_place`.

#### `match`

**Document:** `{"op": "match", "columns": ["note"], "for": "leaking pump", "as": "score"}`. **Text:** `match note, title for "leaking pump" as hit`.
**Columns:** plus `score`, or the name in `as`. A float, larger is better. **Streams:** yes. **Order:** as the rows came. Sort by the score yourself.

Keeps the rows whose text matches, with an index on those columns. Without one it's `needs_index`, and never a slow search in secret *(proposed)*.

- What counts as a match belongs to the index: how words are split, their endings, the language. By default a row needs at least one of the words. The score comes from the counts in `design.md`, which stay the same while you page through a result *(decided)*.
- An empty column never matches. A search for `""` or only spaces finds nothing.
- Hidden columns don't count for the match or the score *(decided)*.

#### `near`

**Document:** `{"op": "near", "field": "embedding", "to": ..., "within": 500, "as": "score"}`. **Text:** `near embedding to [0.1, 0.2]`, `near embedding to $v`, `near notes to "leaking pump"`, `near place to point(59.33, 18.06) within 500 as far`.
**Columns:** plus `score`, or the name in `as`. A float, larger is nearer. **Streams:** yes. **Order:** as the rows came.

| `field` holds | `to` | `score` | `within` |
|---|---|---|---|
| A vector | A list of numbers of the same length | The likeness that the index measures. For cosine -1 to 1, for others minus the distance | The lowest score allowed |
| A text with an index of meaning | A text, turned into a vector by the same model (in reads only; refused in `update` and `delete` with `not_allowed_here`, so a retry never calls an outside model twice) | The same | The same |
| A place | `{"lat", "lon"}`, written `point(lat, lon)` | Minus the distance in metres | The largest distance in metres |

- Without `within` it only adds the score, and drops rows where the field is empty. Follow it with `sort score desc | limit 10`. The engine sees these three together and uses the index.
- A vector of another length is `bad_value`, and so is a latitude outside -90 to 90 or a longitude outside -180 to 180.
- An index can miss a few vectors. `explain` shows how it searched. The answer says `incomplete` when the budget ran out *(decided)*.

**Two scores.** Using `match` and `near` together, or either twice, without names is `name_taken`, and so is a table with a column called `score`. The error says to use `as` *(decided)*.

#### `walk`

**Document, as a step:** `{"op": "walk", "links": ["part_of"], "direction": "out", "start": {"table": "folder", "ids": ["f-1"]}, "to": "asset", "depthFrom": 1, "depth": 3, "rule": "cheapest", "path": true, "budget": {"rows": 1000, "bytes": 1000000, "ms": 200}, "as": "p"}` (`start` is optional and names starting rows in another table for a step, such as in an `update` or `delete`, without clashing with stage-input `from`).
**As a source:** the same keys without `op`, plus `"walk": "asset"` and `"start": ["a-1"]`.
**Text:** `walk part_of, feeds in to asset depth 1 to 3 rule cheapest path budget rows 1000 bytes 1000000 ms 200 as p`, `walk folder in from folder("f-1") depth 1 to 3`, or `source walk asset("a-1") via part_of in depth 3`.

```dql
source walk asset("a1") via part_of in depth 3 | select id, depth, start_id, link_kind
```

| `id` | `depth` | `start_id` | `link_kind` |
|---|---|---|---|
| a2 | 1 | a1 | part_of |
| a3 | 2 | a1 | part_of |
| a4 | 2 | a1 | part_of |

Goes from the starting items along links to other items. As a step, the rows that arrive are the starting items, and after it you have the items it reached.

| Part | Meaning |
|---|---|
| `links` | Kinds of links to follow: a relationship from the schema or a link column. At least one. Unknown: `unknown_link` |
| `direction` | `out` (default) follows a link from where it's stored to where it points. `in` goes the other way. `both` does both |
| `depth` | How many steps at most, **1** without. `depth 0 to 3` also gives the starting items, and `depth 2 to 3` leaves out the first step. The highest is 100, `bad_value` |
| `to` | Which table to return. Needed when the links can end in more than one: `walk_needs_to`. Items of other tables are still walked through |
| `rule` | A walk rule by name, see below |
| `path` | Adds the way there |
| `budget` | Tighter limits than the server's. Never looser |

**Columns** that come back: every column of the reached table that you may read, and

| Column | Type | |
|---|---|---|
| `depth` | Whole number | Steps from the start |
| `start_id` | ID | The starting item it was reached from |
| `link_kind` | Text | The last link on the way. Empty at depth 0 |
| `cost` | Float | Only with a rule |
| `path` | List of IDs | Only with `path`, from the start to this item |

With `as p` these five are `p_depth`, `p_start_id` and so on. If the table has a column with one of these names and there's no `as`, it's `name_taken`.

- **Each item comes back once,** by the shortest way: the lowest cost with a rule, otherwise the fewest steps, then the start that came first, then the lowest ID on the way. So a circle ends by itself. A starting item that's reached from another one still has depth 0.
- **Order:** by depth, or by cost with a rule, then by ID.
- **Access** is checked at every item and every link before it's followed *(decided)*. What you may not see is neither returned nor walked through.
- **A budget that runs out** ends the walk and marks the answer `incomplete` *(decided)*. The rows that are there are right. In a write it's the error `limit_budget`, because half a change is worse than none *(proposed)*.
- **A rule** comes from a plugin and only counts where the schema names it, for one table of links or one walk *(decided)*. For each link it says follow, skip or stop, and at what cost. A cost is never negative. If the plugin isn't there it's `missing_plugin`, and the walk never runs without the rule *(decided)*. A rule the schema doesn't name here is `unknown_link`. It can only skip links that access already lets through. It gets each item with its hidden columns masked, so a cost worked out from one is unknown, and then the link isn't followed *(proposed)*.
- A start that doesn't exist, that you may not see, or that's `null` gives no rows. The three look the same, or you could find out what's hidden.

#### `with`

**Document:** `{"op": "with", "link": "site", "as": "s", "select": [...], "where": condition, "orderBy": [...], "limit": 10}`. **Text:** `with assets as top select id, price where (price > 6) orderBy price desc limit 1`.
**Streams:** yes, a batch at a time.

Brings related rows along, by a link from the schema.

```dql
source site | sort id | select id | with assets select id, price where (price > 6) orderBy price desc limit 1 as top
```

| `id` | `top` |
|---|---|
| s1 | `[{"id": "a1", "price": 10}]` |
| s2 | `[{"id": "a5", "price": 7}]` |

| Link | Columns |
|---|---|
| To one row, `site` | One for each column, `site_name`, or `s_name` with `as`. The link column stays |
| From many rows, `assets` | One column `assets`, or the name in `as`: a list of objects |

- `orderBy` and `limit` are for many rows and count for each row on its own. For a link to one they're `bad_shape`. Without `orderBy` it's by ID.
- An empty link gives empty columns, and no related rows give `[]`. A row that you may not see is treated as not there *(decided)*, and then a link to one is empty too.
- `where` picks what comes along. It never drops rows of the query.
- The row has to have its link column still, or its `id` for a link from many: `wrong_place`. A name that isn't a link is `unknown_link`.

`expand` in old documents becomes this: `"expand": ["site"]` is a `with site` at the end for a column that's a link. Go puts what it finds next to the rows, in `_meta`, for people, teams and tables *(read)*. That's another shape, so the crate leaves `expand` to its host and hands it on unchanged. Lotaki refuses it when you save a query and says to write `with` *(proposed)*.

## Writing

New. Decided: the four kinds, the filters, `all`, `set` without bare words, `on`, and the rule for empty parameters. The rest is *(proposed)*. A write is one transaction: all of it or nothing.

| Text | Document |
|---|---|
| `insert asset` | `"write": "insert", "from": "asset"` |
| `upsert asset on code` | `"write": "upsert", "on": ["code"]` |
| `update asset`, `update asset all` | `"write": "update"`, with `"all": true` |
| `delete asset`, `delete asset all` | `"write": "delete"`, with `"all": true` |

| | Steps, in this order |
|---|---|
| `insert`, `upsert` | One `set` or one `rows`, then `returning` |
| `update` | Any of `where`, `match`, `near`, `walk`. Then one `set`, then `returning` |
| `delete` | Any of `where`, `match`, `near`, `walk`. Then `returning` |

Anything else is `wrong_place`. That includes `limit`: "the first ten" would need an order, and it's easy to change the wrong ten. `set`, `rows` and `returning` in a query that reads are `wrong_place` too.

### `set`

**Document:** `{"op": "set", "set": {"price": 5, "name": {"expr": "upper(name)"}, "meta": {"$json": {"k": 1}}}}`. **Text:** ``set price = 5, name = `upper(name)`, meta = json {"k": 1}``.

- A value is a number, a text in quotes, `true`, `false`, `null`, a parameter, JSON after the word `json`, or an expression in backticks. **A bare word is `bare_word`** *(decided)*, and the error offers both `"price"` and `` `price` ``.
- An expression sees the row as it was. ``set a = `b`, b = `a` `` swaps two columns. In `insert` there's no row yet, so it can only use parameters and functions.
- The value has to have the column's type: `type_mismatch`. A whole number is fine for a float. Setting a computed column or the version is `not_settable`.
- **A value worked out from something hidden is `not_allowed`** *(proposed)*. A column that you only see a part of, such as `last(4)`, is hidden here and in every other sentence of this page. ``set note = `salary` `` would make a hidden salary readable. It's refused when the query is checked if the column is always hidden from you, and otherwise as soon as one of the rows has it hidden. The error names the column and no row.
- The same column twice is `name_taken`.

### `rows`

**Document:** `{"op": "rows", "rows": [{...}, {...}]}` or `"rows": "$new"`. **Text:** `rows [{"code": "N1"}]`, `rows $new`.

For `insert` and `upsert`. Each object is a row, with the names of columns as keys. Values are taken as they are: no expressions, and a text like `$x` is a text. The one parameter stands for the whole list. An empty list changes nothing.

### `returning`

**Document:** `{"op": "returning", "columns": ["id", "price"]}` or `["*"]`. **Text:** `returning id, price`, `returning *`.

Gives the rows after the change, or for `delete` as they were. Only what you may read *(decided for every read)*. A row you may no longer see after the change counts in `changed` and isn't returned. Without `returning` the answer has no rows, only `changed`. It's the last step.

### The four kinds

**`insert`** adds rows. A column you leave out gets its default. Without one it's empty, or `value_needed` if it can't be. The ID is made for you when the table makes its own. A unique value that's taken is `not_unique`.

**`upsert`** needs `on`: one or more columns that are a unique value together, `not_a_unique` if not. If a row has these values, the *other columns you gave* are changed and the rest stay. If none has, it's an insert. Every row has to give all of `on`, and not `null`: `value_needed`. A column that's hidden from you, in any row, can't be in `on`: `not_allowed` *(proposed)*. You'd see which row changed, and so which one has the value. The same values twice in one write are `not_unique`. If the row is there and you may not see it, you get the same `not_unique` as an insert would.

**`update`** changes every row the steps before `set` found. A row that's found twice, by two walks, changes once. A row that already has these values isn't written again and doesn't count in `changed`. **A column that's hidden from you in that row can't be set** *(decided)*: `not_allowed`, unless an `allow update of` in the [access rules](access.md) names that column and is a yes for you. That goes for `upsert`, for a merge and for undo as well. If it's named, the row is written whatever it had *(proposed)*, with a new version, a line in the history and in the changes of a branch, and it counts. Otherwise `set salary = 5000` would tell you what you may not see, by `changed` or by a version that stayed the same. An `insert` may give a value for any column, since the row is new. **A column with a `level` or a `label` is the exception to both:** without the clearance you can't set it, in a new row either, and no `allow update of` gets past that. If that value is taken, `not_unique` names neither the column nor the row when the column can be hidden from you.

**`delete`** removes them. What happens to rows that link to them is in the schema.

**Which rows.** You can only change rows you may read, and an update has to be allowed on the row as it was and as it will be *(decided)*. A link can only be set to a row you may read, and otherwise you get the same error as for one that isn't there *(decided)*. Rows you may read and not change make the whole write fail with `not_allowed`. They're never skipped, or you'd think it had worked.

### No filter

An `update` or `delete` without a filter is `needs_filter`, unless you write `all` *(decided)*. A filter is a `where`, a `match`, a `near` with `within`, or a `walk` with `from`. These two aren't:

- `near` without `within`, since it lets every row with a value through.
- `walk` without `from` and without a filter before it, since it starts from every row.

`all` together with a filter is `bad_shape`. In an `update` or `delete`, `walk` may also carry `"start": {"table": "folder", "ids": ["f-1"]}` (in text: `walk folder in from folder("f-1") depth 1 to 3` or `from folder($ids)` where a list parameter is unwrapped one level and nested lists are `type_mismatch`), so a write can start its walk in another table without colliding with stage-input `"from"`. Both the starting row keys and every traversed `link` range (empty leaf scans included) join the transaction's conflict read-set. After a `walk`, the items it reached are changed and not the ones it started from. They have to be in the table that's written: `wrong_table`.

### Empty values in a write

A parameter that turned out empty must never widen an `update` or `delete`. Listing the ways it can go wrong failed four reviews, so this lists what's allowed. It holds for every condition of the write: in `where`, in a join or a walk, in a query inside it, and in backticks.

**Where a parameter may stand** *(proposed)*. In a condition, as the whole right side of one test on a column: `site == $site`, `price < $most`, `name contains $word`, `id in $ids`, `id not_in $ids`, with or without `not` in front. A fixed path into it, such as `$p.keep`, counts as the parameter. A number, a moment or a length of time may also stand in `+ - * /` on the right side: `created < now() - $age`. Outside conditions, a parameter in `update` or `delete` may stand as `for $q` in `match`, `to $v` and `within $limit` in `near` (with `$v` a vector or a `point`, never text that calls a model), and the starting IDs in `walk ... from`. Everywhere else it's `parameter_not_here`, found when the query is checked. So these are refused: a function around it (`split($ids, ",")`, `contains($ids, id)`, `some($ids, ...)`), a path that depends on the row (`$p[site]`), `??`, `coalesce`, `default`, `is_null($p)` and `$p is null`, `if` and `match`, a lambda, a parameter on the left, and one that's a condition by itself. Work it out in your program and hand in the result.

**What it may hold** *(the `null` is decided, the rest proposed)*. Otherwise it's `empty_parameter`, before the first row is read:

- Not `null`, and not a key that isn't there.
- Not a text that's empty or only white space. `name contains ""` fits every row, and `site != ""` nearly every one. Write the empty text in the query if you mean it.
- Not an empty list, and no entry in it that's `null`, an empty text, a list or an object (`to $v` in `near` takes a non-empty list of finite numbers on a vector column or a `point` object with finite `lat` and `lon` on a location column, and `within $limit` refuses a bound that lets every vector or place through, such as `<= -1.0` for cosine or `<= 0` metres for a distance unless positive). `"".split(",")` in JavaScript gives `[""]`, and a lookup that found nothing gives `[]` or `[null]`.
- An object (except a `point` object for `to $p` in `near`), or anything but a list to the right of `in` and `not_in`, is `type_mismatch`. DTL also takes an object there.

It doesn't matter whether the empty value would have changed every row or none. One rule for all of them is easier to remember. What's written out in the text, such as `not_in ()`, is meant.

**What this doesn't catch:** a list with the wrong IDs in it. `where id not_in $keep` still removes everything if none of them exist. The engine can't tell that from a real clean-up, and an error that depends on the data would break one that works today. `changed` says how many rows went, and the same conditions behind `source` show them first.

- A missing parameter is `missing_parameter`, as everywhere.
- In `set` an empty parameter is fine and empties the column.

### Which saved queries may write

A saved query says whether it may write, and by default it may not *(decided)*: `read_only`. This is a property of the saved query and not part of its text, so nobody can turn a reading query into a writing one by changing the text without also changing that. It also counts for a write that a saved query starts through `query(...)` or a function *(proposed)*.

### Not included

- **Insert from a query,** `insert archive | ...` with rows from another table. Do it in a function for now. It needs an answer to what happens when it reads the table it writes.
- **Adding to a number** without reading it. ``set n = `n + 1` `` is right, because the write checks that the row didn't change, but many at once have to try again. A special form for counters can come later.

## 5. Empty values

*(decided)* **DQL follows SQL: a comparison with an empty value is neither true nor false. It's unknown.** `not` leaves unknown as it is. A filter keeps a row only when the whole condition is true.

This is for conditions made of fields and operators. Inside backticks DTL's rules count: there `null == null` is true and `site != "A"` is true for an empty site. So these two aren't the same:

```dql
source asset
| where site != "x"
```

```dql
source asset
| where `site != "x"`
```

The first leaves out rows without a site and the second keeps them. The answer of an expression is then yes or no, never unknown, so `` not `ok` `` is true when `ok` is empty, in the crate as in Go. Lotaki asks you to say what empty means.

### Truth tables

| `and` | true | false | unknown |
|---|---|---|---|
| **true** | true | false | unknown |
| **false** | false | false | false |
| **unknown** | unknown | false | unknown |

| `or` | true | false | unknown |
|---|---|---|---|
| **true** | true | true | true |
| **false** | true | false | unknown |
| **unknown** | true | unknown | unknown |

| `not` | |
|---|---|
| true | false |
| false | true |
| unknown | unknown |

### Each operator

`e` is an empty column, `a` a value.

| Condition | Answer |
|---|---|
| `e == a`, `e != a`, `e > a`, `e >= a`, `e < a`, `e <= a` | unknown |
| `a == null`, `a != null`, `e == null`, and every other operator with `null` | unknown. You get the warning `compared_with_null` |
| `e is null`, `e is not null` | true, false |
| `e in (1, 2)`, `e not_in (1, 2)` | unknown |
| `a in ()`, `e in ()` | false |
| **`a not_in ()`, `e not_in ()`** | **true** |
| `a in (a, null)` | true |
| `a in (1, null)` where `a` isn't 1 | unknown |
| `a not_in (a, null)` | false |
| `a not_in (1, null)` where `a` isn't 1 | unknown, so no row ever matches |
| `e between 1 and 2` | unknown |
| `a between 1 and null` | false when `a < 1`, otherwise unknown |
| `e` with `like`, `contains`, `starts_with` and the others, also with `not_` | unknown |

The editor and the shell point it out when you use `!=`, `not_in` or `not` on a column that can be empty *(decided)*.

### Everywhere else

| Place | Empty values |
|---|---|
| `groupBy`, `distinct`, `dedupe`, `nest`, `pivot`, `intersect`, `except`, `partitionBy` | Are the same as each other: one group |
| `lookup`, `join`, `asofJoin` keys | Match nothing, not even another empty one |
| `sort`, `topPerGroup`, `window`, `dedupe` and `fillNulls` with `orderBy` | Last, in both directions, unless you say `nulls first` |
| Totals | Left out, see [`aggregate`](#aggregate). Over nothing `sum` and counts are 0, the others empty |
| `limit`, `skip`, `sample` | Rows with empty values count like any other |

### NaN

*(proposed)* A column in Lotaki never holds a NaN: writing one is `bad_value`. An expression can still give one, and in the crate a host can hand one in. It isn't empty. It behaves as in [dtl.md](dtl.md): it equals nothing, not even another NaN, every ordering with it is false, and it sorts as the smallest number. `min` therefore gives NaN if there's one, and `sum` and `avg` do as well. `groupBy`, `distinct` and `dedupe` put all of them in one group, or each would be a group of its own. Infinities are ordinary values at the two ends. JSON has neither, so in an answer sent as JSON they're the texts `"NaN"`, `"Infinity"` and `"-Infinity"`, and the column's type says float.

### What may be sent to a database

A database may only get a step if nobody can tell from the rows. These would show, so `dql-sql` keeps to them *(run on Postgres 17)*:

| | Allowed | Why |
|---|---|---|
| Sorting texts, comparing them with `<` and the like, `min` and `max` of a text | Only by bytes: `COLLATE "C"` in Postgres, `BINARY` in SQLite | With `en_US.utf8` the five texts above come out as `ab abd a_c Öl Zed` |
| Sums of whole numbers | With a check that the result fits, and `overflow` if not | Postgres goes on with a larger type |
| A whole number against a float | Never | It turns both into floats, and 9007199254740993 equals 9007199254740992.0 there |
| Ignoring upper and lower case | Only when the pattern is ASCII | Point 17 in [section 9](#9-open-points) |
| Anything with a NaN or an infinity | Only if the column can't have one | Postgres says that NaN equals NaN, and sorts it last |

### Where Go disagrees with itself

Go has two ways to run a step, and which one you get depends on the steps before it. Both columns were run. Rust follows the SQL side *(decided)*, except where the last column says something else.

| Case | Go in memory | The SQL Go writes | Rust | Test case |
|---|---|---|---|---|
| `not (price == 10)`, empty price | Row stays | Row goes | SQL | `where` |
| `not (price > 7)`, `not (a and b)`, `not (between)`, empty | Row stays | Row goes | SQL | `where` |
| `price != null`, `price > null` | Every row with a price | None | SQL | `where` |
| `price not_in ()`, empty price | Row goes | Row stays | SQL | `where` |
| `price not_in (10, null)`, price 5 | Row stays | None | SQL | `where` |
| `not (price in (10, null))`, price 5 or empty | Row stays | None | SQL | `where` |
| `starts_with`, `ends_with`, `contains` | Don't mind upper and lower case | Mind it | SQL | `where` |
| A number column equal to the text `"10"` | Equal | Up to the database | Not equal | `where` |
| A text column ordered against a number | As texts | Up to the database | Refused in Lotaki, false in the crate | |
| An unknown operator | No row | Error | Error | `where` |
| `{}`, an empty `and` or `or` | Every row | Broken SQL | Error | `where` |
| A column that doesn't exist | Empty | The database's error | Error in Lotaki, empty in the crate | `drop_nulls` |
| `SUM` over nothing | 0 | Empty | **0** | `aggregate` |
| Empty values in `sort` | Lowest | Up to the database | **Last** | `sort` |
| `limit 0` | Every row | None | SQL | `limit` |
| `select *` | Rows without columns | Every column | SQL | `select` |
| ``select x = `...` `` | Column missing | Works | SQL | `select` |

### Where Go's planner changes the answer

Go hands as many steps as it can to the database, and keeps one `where`, one `sort`, one `limit` and so on for them. A second one, or one in another order, changes the answer. In memory the same query is right, so Rust follows memory here. All were run.

| Query | Step by step | Go through SQL |
|---|---|---|
| `limit 2 \| limit 3` | 2 rows | 3 |
| `skip 1 \| skip 2` | Skips 3 | Skips 2 |
| `sort id desc \| sort price` | By price, then ID going down | By ID, then price |
| `limit 2 \| aggregate count(*)` | 2 | Counts every row |
| `skip 3 \| aggregate count(*)` | Counts what's left | No rows |
| `limit 2 \| groupBy site \| aggregate ...` | Groups of 2 rows | 2 groups of every row |
| `select id as price \| where price == 4` | Filters the new column | Filters the old one |
| `select id \| where price == 10`, `select id \| sort price` | The column is gone | Uses it anyway |
| `select id as price \| aggregate sum(price)` | Adds the new column | Adds the old one |
| `aggregate count(*) by site` on its own | One row for each site | One row |
| `groupBy price \| aggregate count(*) by site` | By site | By price |
| `limit 0` | *(memory is wrong here)* | No rows |
| `sheet` with `reduce` after a step in memory | Total over the rows that arrive | Total over the table, in memory too |
| A pipe without `limit` that the database can run | Every row | The first 100, and it doesn't say there are more |

## 6. Where Rust differs

Every difference from Go 1.4.0, apart from the two tables in section 5, which this one doesn't repeat. "As Go" means the crate does the same. If you find another difference, it's a bug or a missing row.

| ID | Case | Go 1.4.0 | The crate | Inside Lotaki | |
|---|---|---|---|---|---|
| Q1 | Conditions with an empty value | Two answers, see section 5 | SQL's | SQL's | *(decided)* |
| Q2 | Steps that the planner joins | Two answers, see section 5 | In the order written | The same | *(proposed)* |
| Q3 | Text left over after a step | Ignored | `unexpected` | The same | *(decided)* |
| Q4 | A parameter without a value | The text `$name` | `missing_parameter` | The same | *(decided)* |
| Q5 | Types, defaults and `required` of parameters | Declared and never used | Checked and used | The same | *(proposed)* |
| Q6 | Parameters outside conditions, and in text | Not possible | Anywhere a value goes | The same | *(decided for text)* |
| Q7 | More than 100,000 rows | Cut without a word. `count` over 100,005 rows is 100,000, and `truncated` stays false | No cap. The host may set one, `too_many_rows` | No cap *(decided)* | |
| Q8 | A pipe without `limit` | 100 rows, or all, depending on the planner | All | All, as a stream | *(proposed)* |
| Q9 | Keys in a document that nobody knows | Ignored | Ignored, with a warning | The same. An error when you save | *(proposed)* |
| Q10 | Unknown words: `dir` in a pipe, `mode`, `scope` and `onError` before the first row, `method` in `gapfill` | Something is picked, or it fails late | `unknown_word`, before running | The same | *(proposed)* |
| Q11 | A column that doesn't exist | Empty in memory, the database's error otherwise | Empty | `unknown_column` *(decided)* | |
| Q12 | Comparing different types | As text in memory | Never equal, and ordering is false | `type_mismatch` *(decided)* | *(proposed)* |
| Q13 | An expression as a condition | `"0"` and `"false"` count as no, `[]` as yes | As Go | Has to be a yes or no | *(proposed)* |
| Q14 | An empty value in an ordering or a sum in an expression | An error, or 0 | As Go | `may_be_empty` *(decided)* | |
| Q15 | `rename` that swaps | A random answer | All at once | The same | *(proposed)* |
| Q16 | `select` with an expression, in memory | The column is missing | Works | Works | *(proposed)* |
| Q17 | `expr` in `sort` | Ignored | Works | Works | *(proposed)* |
| Q18 | `expr` in `SUM`, `AVG` and the others | Ignored, the sum is 0 | Works | Works | *(proposed)* |
| Q19 | `SUMIF` without `expr` | 0 | `bad_shape` | The same | *(proposed)* |
| Q20 | `sum` in a `sheet` over nothing | Empty | 0 | 0 | *(decided)* |
| Q21 | `count`, `avg`, `min`, `max` in `pivot` | An empty value counts as 0 or as a row | Left out | The same | *(proposed)* |
| Q22 | `histogram` below `min` | Counted when it's less than a range away | Not counted | The same | *(proposed)* |
| Q23 | `timeBucket` with `tz` | No effect | Days of that zone | The same | *(proposed)* |
| Q24 | `timeBucket` with an empty time | Error | Empty | Empty | *(proposed)* |
| Q25 | A date without a time | A moment in 1970 | Midnight in UTC | The same | *(proposed)* |
| Q26 | Parts of a second in a bucket | Cut off | Kept | Kept | *(proposed)* |
| Q27 | `gapfill`: the start | Can't be given | `start`, `end` | The same | *(proposed)* |
| Q28 | `gapfill`: a second row in an interval, and rows outside the bounds | Dropped | Kept | Kept | *(proposed)* |
| Q29 | `gapfill` with 0 on a text column | 0 | Empty | Empty | *(proposed)* |
| Q30 | `gapfill` with a time it can't read | Counts from 1970 and ends with "row count exceeds maximum" | `bad_time` | `bad_time` | *(proposed)* |
| Q31 | `sample`: which rows | Go's random numbers | Written down here | The same | *(proposed)* |
| Q32 | `sample -1`, an `offset` below 1 in `window` | Every row, 1 | `bad_value` | `bad_value` | *(proposed)* |
| Q33 | Columns without a match in a join | Missing, and not always | There, and empty | The same | *(proposed)* |
| Q34 | An empty pipe in `except` | Error | All rows | All rows | *(proposed)* |
| Q35 | A query with no steps | Error | All rows | All rows | *(proposed)* |
| Q36 | `nest` or `pivot` making a column that's already a key | Replaces the key | `name_taken` | `name_taken` | *(proposed)* |
| Q37 | Checking a document with a `sheet`, without running it | Always refused | Works | Works | *(proposed)* |
| Q38 | Classic: a plain `where` on a computed column | The filter is dropped, every row comes back | Works | Works | *(proposed)* |
| Q39 | Classic: `select` of a column from a joined table | Left out | Works | Works | *(proposed)* |
| Q40 | Classic: `== null` | Refused, and accepted in a pipe | Accepted, matches nothing, with a warning | The same | *(proposed)* |
| Q41 | Classic: `groupBy` without totals | Any row of each group | `bad_shape` | `bad_shape` | *(proposed)* |
| Q42 | Classic: a limit above 10,000 | 10,000 | The host's choice | As written | *(proposed)* |
| Q43 | Values in error messages | Yes, in `cast` and times | Never | Never | *(proposed)* |
| Q44 | `like` with `\` | In memory it protects the next character. In SQL that's up to the database: Postgres does, SQLite doesn't | It does | It does | *(proposed)* |
| Q45 | Large whole numbers | Go through floats in some steps *(read)* | Exact. Too large is `overflow` | The same | *(decided for DTL)* |
| Q46 | `rows` with data in the numbers about each step | Up to five for each step *(read)* | No | No | *(proposed)* |
| Q47 | `callApp` with `as` | Ignored | `unexpected` | `unexpected` | *(proposed)* |
| Q48 | `limit` without `n` in a document | 0, so every row in memory and none in SQL | `bad_shape` | `bad_shape` | *(proposed)* |

A query that gave a *wrong* answer in Go can give another one in Rust. `languages.md` used to promise that every query that works today means the same, apart from leftover text. **Q2, Q7, Q8, Q15 to Q18, Q20 to Q31, Q38, Q39 and Q41 break that promise on purpose.** `languages.md` now says so.

## 7. Errors

```
error[LK118]: asset has no column "statsu"
  | where statsu == "active"
          ^^^^^^
Did you mean "status"?
```

An error has these parts. The same content comes as JSON *(decided)*.

| Part | |
|---|---|
| `kind` | One of the names below. **Programs may rely on it.** The words of the message may change |
| `code` | `LK` and a number, in Lotaki. One for each kind |
| `at` | Where. For text: line, column and length, counted in characters from 1, and the offset. For a document: a path such as `/pipe/2/where/value`, as in RFC 6901. For an error inside an expression, that place plus DTL's own |
| `step` | The number of the step, from 0, and its `id` |
| `row` | For errors while running: the number of the row in that step, from 0. Lotaki also gives the row's ID when the caller may read it |
| `message`, `suggestion` | A sentence each. The suggestion is there when it's certain enough |
| `dtl` | For `bad_expression` and `row_error`: the kind from [dtl.md](dtl.md#error-kinds) |

**A message never has a value from the data in it.** It may have what the author wrote in the query, and names of tables and columns that the caller may see. A table or column they may not see gives the same error as one that doesn't exist. Values of parameters stay out too, and so do the messages of an outside service, which go to the log. From phase 3 an error may list values in use when the caller may see them *(decided)*. That's a separate field called `values`, so a host can leave it out.

**All errors at once.** Reading stops at the first error in a step and goes on with the next step, up to 20. An error while running is one, and no rows come with it. In a stream, rows that were already sent don't count when an error follows, so the end always says whether it worked.

The numbers are *(proposed)*, apart from LK118 *(decided)*.

| Kind | Code | When |
|---|---|---|
| | | **Reading** |
| `unexpected` | LK101 | Something that doesn't belong there, including leftovers |
| `missing` | LK102 | Something isn't there |
| `missing_source` | LK103 | The query doesn't start with `source` or a write |
| `open_text` | LK104 | A text or expression that isn't closed |
| `bad_escape` | LK105 | |
| `bad_number` | LK106 | |
| `bad_document` | LK107 | JSON or YAML that can't be read |
| `unknown_step` | LK108 | |
| `unknown_operator` | LK109 | |
| `unknown_word` | LK110 | A mode, direction, method and so on that doesn't exist |
| `bare_word` | LK111 | A bare word in `set` |
| `too_deep` | LK112 | |
| `source_too_long` | LK113 | |
| | | **Checking** |
| `bad_shape` | LK114 | A key is missing, too many, or doesn't go with another |
| `bad_value` | LK115 | The right type, and a value that can't be used |
| `wrong_place` | LK116 | A step where it can't be |
| `unknown_table` | LK117 | |
| `unknown_column` | LK118 | |
| `ambiguous_column` | LK119 | In `has ... where` of an access rule: both tables have it. In a query the later column takes the place of the first, with a warning |
| `unknown_stage` | LK120 | `from` names no earlier step |
| `unknown_function` | LK121 | A total or window function that doesn't exist |
| `unknown_service` | LK122 | A function, app or algorithm the host doesn't have |
| `unknown_link` | LK123 | |
| `name_taken` | LK124 | Two things with one name |
| `type_mismatch` | LK125 | Types that don't go together |
| `bad_expression` | LK126 | DTL refused an expression |
| `circular` | LK127 | Formulas that need each other |
| `keys_needed` | LK128 | Columns that can't be known before running |
| `walk_needs_to` | LK129 | |
| `needs_index` | LK130 | |
| `missing_plugin` | LK131 | |
| `not_supported` | LK132 | This host doesn't have what the query needs |
| `not_allowed_here` | LK133 | An outside call in a live query and so on, see section 8 |
| | | **Parameters** |
| `missing_parameter` | LK140 | |
| `parameter_type` | LK141 | |
| `empty_parameter` | LK142 | |
| `parameter_not_here` | LK178 | A parameter in a write, somewhere other than the right side of a test |
| | | **Running** |
| `row_error` | LK150 | An expression failed for a row |
| `cast_failed` | LK151 | |
| `bad_time` | LK152 | |
| `assert_failed` | LK153 | With your own message |
| `no_range` | LK154 | A histogram without numbers |
| `overflow` | LK155 | |
| `host_failed` | LK156 | An outside call failed |
| `history_gone` | LK157 | |
| `too_many_rows` | LK158 | |
| `limit_time`, `limit_memory`, `limit_size`, `limit_budget` | LK159 to LK162 | See section 8 |
| `cancelled` | LK163 | |
| | | **Writing** |
| `needs_filter` | LK170 | |
| `read_only` | LK171 | A saved query that may not write |
| `not_allowed` | LK172 | Access |
| `not_a_unique` | LK173 | |
| `not_unique` | LK174 | |
| `value_needed` | LK175 | |
| `not_settable` | LK176 | |
| `wrong_table` | LK177 | |

Checks, bounds and hooks in the schema have their own errors, which come through unchanged.

Warnings have a `kind`, a place and a message, and never stop a query: `unknown_key`, `unused_parameter`, `bare_word_is_column`, `compared_with_null`, `may_leave_out_empties` (for `!=`, `not_in` and `not`), `column_replaced`, `several_matches`, `groupby_unused`, `comment_hides_steps`.

## 8. Limits

| Limit | Go 1.4.0 | The crate's default *(proposed)* | Lotaki *(proposed)* | Error |
|---|---|---|---|---|
| Length of a text or document | None | 1 MiB | 256 KiB, without the list in `rows` | `source_too_long` |
| Steps in a pipe | 32 | 32, the host can change it | 100, with those of inner pipes | `limit_size` |
| Conditions in conditions | 64 | 64 | 64 | `too_deep` |
| Pipes in pipes | 8 | 8 | 8 | `too_deep` |
| Rows held in memory by a step | 100,000, then cut | None. The host sets memory | Memory, then disk | `limit_memory` |
| Entries in `in (...)` | None | None | 100,000 | `limit_size` |
| Keys that `lookup` sends to a database at once | 1,000, otherwise the whole table is read *(read)* | The same, in pieces | Doesn't apply | None |
| New columns in `pivot` | 1,000 *(read)* | The same | The same | `limit_size` |
| Places in `pivot` | 10 million *(read)* | The same | The same | `limit_size` |
| `bins` | 10,000 | The same | The same | `bad_value` |
| Points in `gapfill` | 100,000 | 1 million | 1 million | `too_many_rows` |
| Errors kept by a `sheet` | 100 *(read)* | The same | The same | None |
| Depth of a `walk` | No such step | 100 | 100 | `bad_value` |
| Rows, bytes and time of a search or walk | No such step | The host's | Set on the server, and `budget` can lower it *(decided)* | The answer says `incomplete` |
| Time for a query | The host's | The host's | What's left of the request | `limit_time` |
| Rows changed by one write | No such thing | Doesn't apply | What a transaction can hold | From the core |

The limits of [DTL](dtl.md#6-limits) come on top, for each expression. Reading a text has to take time in line with its length: put a test on it.

A cancelled query stops at the next batch in every step, and an outside call is told.

**The tenant.** In the crate, the trait a data source implements takes the tenant's scope as a value that has to be there. In Go it can be missing, and then nothing is filtered. `dql-run` refuses to start without one *(decided)*.

### Who may call out

| Step | Calls | In the crate | In Lotaki |
|---|---|---|---|
| `callFunction` | A function | What the host registered | A function saved in the database, with the caller's access. One that's marked as reaching outside: only in a background job *(decided)* |
| `callApp` | An app | The same | Reaches outside: only in a saved function that runs in a background job, with an app you've listed *(decided)* |
| `algo` | An algorithm | The same | One from a plugin, with the plugin's rights |
| Any expression | `query(...)` | The same | With the caller's access, and it counts as a read *(decided)* |
| `compute` with a formula | The formula engine | The same | Not part of 1.0, `not_supported` *(proposed)* |
| A walk rule | A plugin | Not there | Where the schema names it *(decided)* |

Anywhere else it's `not_allowed_here`, before the query starts. In detail:

- **A live query** can't use the outside or random functions, because running it again would give something else *(decided)*. A `callFunction` with a stable function is fine.
- **A write** can't call the outside, since a transaction may run twice *(proposed)*.
- **What goes out** is the rows as the caller may see them. A masked value goes out masked *(proposed)*.
- In Go every step is marked as safe for live queries except the three calls, which ask the host. `merge`, `branch`, `intersect` and `except` are safe when what's inside them is *(read)*.

### Access and hidden values

- A row you may not read isn't there, in every step and in every table a step names *(decided)*.
- **A hidden value counts as hidden in filters, sorts, joins and totals too,** and arrives with a mark, so your app can tell it from an empty one *(decided)*. A comparison with it is unknown, a sort puts it with the empties, a key matches nothing, a total leaves it out. `is null` with it is unknown as well, or you could ask whether there's something there *(proposed)*.
- `groupBy` puts hidden values into one group of their own *(proposed)*.
- An expression that needs a hidden value gives a hidden value *(proposed)*.
- `explain` and errors name only what you may see.

## 9. Open points

All of these were taken as recommended on 30 December 2026, unless the owner objects. That includes the list in point 1. Point 20 is left for the pieces that give out error numbers.

| | Question | Recommendation |
|---|---|---|
| 1 | **"Every query that works today means the same" and "the steps run in order" can't both be true,** because Go's planner changes some answers. | Follow the order. List section 6 in the release notes, and offer a program that runs your saved queries both ways and shows the ones that differ. The owner should agree to the list under the table |
| 2 | **`languages.md` says that sums over nothing are 0 "as in DQL's Go version".** That's only so in memory. The SQL gives an empty value, and so does a `sheet` | Keep 0. Correct the sentence |
| 3 | **An expression as a condition has two rules for true.** DQL says that `"0"` is no and `[]` is yes. DTL says the opposite of both. So `` where `x` `` and `` where `not not x` `` can differ | Lotaki asks for a yes or no, so it doesn't matter there. Keep Go's rule in the crate, and change it with a new major version of the Go library |
| 4 | **`languages.md` counts typed parameters and defaults as something DQL has.** Go only has the declaration | Build it in Rust as written here. It's new work for piece 2.8 |
| 5 | **The classic form can multiply rows with a join, and no step can.** `languages.md` has no such step in its list | Add `join`. Without it a classic query with a join can't become text |
| 6 | **Empty values in `sort`.** Go has them first in memory and SQL has two customs | Last in both directions. It matches what people expect from "highest price first" |
| 7 | **`not_in` with an empty list parameter deletes everything,** and the decided rule on empty parameters doesn't cover it | Refuse it in `update` and `delete` |
| 8 | **`expand` and `with` do nearly the same** in two shapes | Leave `expand` to the crate's host. Lotaki only knows `with` |
| 9 | **`pivot` counts an empty value as 0** in `avg`, `min` and `max`, and `aggregate` doesn't | Make `pivot` do what `aggregate` does |
| 10 | **`lookup` takes the last match.** Most people expect the first, or an error | Keep it, since old queries rely on it, with a warning when the column isn't unique |
| 11 | **`with` for a link to one row:** columns next to each other, or an object | Columns, so that later steps can filter and sort by them |
| 12 | **`match` has no options:** words that nearly match, beginnings of words, all words or any, marked passages | Leave them out of the first version. Add them as optional parts after `for`, together with the index options in piece 3.11 |
| 13 | **Rows that you may read and not change** in an `update` | Refuse the whole write. The other choice, skipping them, hides mistakes |
| 14 | **Weeks start on a Thursday** in `timeBucket` | Keep it, or old numbers move. The editor offers the `origin` for Mondays |
| 15 | **Months and years** as an interval | Not in the first version. `dt` functions in an expression can do it |
| 16 | **Sorting texts** by bytes puts `Ö` after `z` and `Z` before `a` | Keep bytes as the rule. An order for a language is a later option on the column |
| 17 | **Postgres and SQLite ignore case differently** outside ASCII | `dql-sql` only sends such a condition to a database when the pattern is ASCII, and does the rest itself |
| 18 | **A misspelled key in a document** is only a warning, and `"wehre"` in a `lookup` changes the answer | A warning for queries that arrive, an error for saved ones. A new `"version": 2` in a document could make it an error everywhere |
| 19 | **Insert from a query,** counters, and a `limit` in `update` and `delete` | Not in the first version |
| 20 | **The numbers of the errors** | Give them out once, together with those of the core and DTL, before the first release |

## The case files

The programs that made them are in `tools/dql/`. This page was put together from the parts in `tools/dql/tmpl/`, and has been edited since, so change this page and not the parts.

| File | Cases | Go the same | Go differs | Go skips |
|---|---|---|---|---|
| `aggregate.json` | 16 | 10 | 6 | 0 |
| `algo.json` | 4 | 4 | 0 | 0 |
| `asof.json` | 15 | 0 | 0 | 15 |
| `asof_join.json` | 14 | 14 | 0 | 0 |
| `assert.json` | 7 | 7 | 0 | 0 |
| `branch.json` | 5 | 5 | 0 | 0 |
| `call_app.json` | 7 | 6 | 1 | 0 |
| `call_function.json` | 7 | 7 | 0 | 0 |
| `cast.json` | 11 | 11 | 0 | 0 |
| `classic.json` | 12 | 7 | 5 | 0 |
| `compute.json` | 11 | 11 | 0 | 0 |
| `cross_join.json` | 5 | 5 | 0 | 0 |
| `dedupe.json` | 7 | 7 | 0 | 0 |
| `delete.json` | 42 | 0 | 0 | 42 |
| `distinct.json` | 6 | 5 | 1 | 0 |
| `drop.json` | 5 | 5 | 0 | 0 |
| `drop_nulls.json` | 7 | 6 | 1 | 0 |
| `errors.json` | 15 | 0 | 0 | 15 |
| `except.json` | 6 | 5 | 1 | 0 |
| `fill_nulls.json` | 11 | 11 | 0 | 0 |
| `flatten.json` | 7 | 7 | 0 | 0 |
| `gapfill.json` | 12 | 8 | 3 | 1 |
| `group_by.json` | 8 | 7 | 1 | 0 |
| `hidden.json` | 21 | 0 | 0 | 21 |
| `histogram.json` | 8 | 7 | 1 | 0 |
| `insert.json` | 11 | 0 | 0 | 11 |
| `intersect.json` | 5 | 5 | 0 | 0 |
| `join.json` | 6 | 0 | 0 | 6 |
| `limit.json` | 9 | 5 | 4 | 0 |
| `lookup.json` | 10 | 10 | 0 | 0 |
| `match.json` | 11 | 0 | 0 | 11 |
| `merge.json` | 5 | 5 | 0 | 0 |
| `near.json` | 7 | 0 | 0 | 7 |
| `nest.json` | 5 | 5 | 0 | 0 |
| `order.json` | 15 | 0 | 0 | 15 |
| `parameters.json` | 11 | 4 | 1 | 6 |
| `pipeline.json` | 13 | 11 | 1 | 1 |
| `pivot.json` | 9 | 7 | 2 | 0 |
| `rename.json` | 7 | 6 | 1 | 0 |
| `round_trip.json` | 243 | 0 | 0 | 243 |
| `sample.json` | 9 | 8 | 1 | 0 |
| `saved.json` | 6 | 0 | 0 | 6 |
| `select.json` | 11 | 6 | 5 | 0 |
| `sheet.json` | 14 | 11 | 3 | 0 |
| `skip.json` | 8 | 6 | 2 | 0 |
| `sort.json` | 11 | 6 | 4 | 1 |
| `tap.json` | 4 | 3 | 1 | 0 |
| `text.json` | 166 | 128 | 38 | 0 |
| `time_bucket.json` | 16 | 12 | 4 | 0 |
| `top_per_group.json` | 6 | 5 | 1 | 0 |
| `transform.json` | 6 | 6 | 0 | 0 |
| `unnest_object.json` | 6 | 6 | 0 | 0 |
| `unpivot.json` | 5 | 5 | 0 | 0 |
| `update.json` | 23 | 0 | 0 | 23 |
| `upsert.json` | 12 | 0 | 0 | 12 |
| `walk.json` | 21 | 0 | 0 | 21 |
| `warnings.json` | 8 | 0 | 0 | 8 |
| `where.json` | 54 | 35 | 19 | 0 |
| `window.json` | 14 | 12 | 2 | 0 |
| `with.json` | 9 | 0 | 0 | 9 |
| **All** | **1045** | **462** | **109** | **474** |

A file has `"format": 1`, the `step`, its `tables` and its `cases`. A table has `columns` with `name` and `type`, and `rows` as lists in that order. A case has:

| Field | Meaning |
|---|---|
| `name` | Unique in its file |
| `kind` | `ordinary`, `empty` (empty values), `no_rows`, `wrong` (wrong use), `order` (steps in another order), `text` |
| `text`, `document` | The query in both forms. Reading the text gives the document, and writing the document gives a text that reads the same. One is missing when that form can't say it, which only happens with a wrong use |
| `pipe` | For the classic form: the pipe it becomes. `text` is the text of that |
| `stops_at` | `"reading"`: the error has to come before anything runs |
| `expect` | `rows`, or the kind of `error`. For DTL's part in an error, `dtl` |
| `ordered` | `false`: the order of the rows doesn't count |
| `lotaki` | What Lotaki gives when it isn't the same as the crate |
| `go` | `same`: Go gives this both ways. `differs`: not at least one of them. `skip`: Go can't run it |
| `go_in_memory`, `go_through_sql` | What Go gives, when it differs |
| `go_changes` | `true`: Go gives something else from run to run, and this is one of them |
| `go_says` | Go's message for an error, to help you find the place |
| `why` | Why it differs |
| `only` | `"lotaki"`: needs a schema |
| `raw` | A document as it arrives, before it's read. For those that can't be |
| `host` | `true`: needs the host below |

**Comparing.** A column that's missing is the same as one that's `null`. `{"$float": "NaN"}` stands for a NaN, and one matches another here. Numbers are compared by value, and floats may differ by one part in 10 to the 9th. The order of columns is only checked where a case has `columns_in_order`. `warnings` lists the kinds that have to come, in any order, and no others may.

**The host for `host` cases** has the functions `demo::double` (twice `x`, or empty), `demo::echo` (its arguments), `demo::split` (`{a: 1, b: 2}`) and `demo::rows` (its `rows`). It has an app that answers with one row `{app, method}`, where `method` is `transform` if none was given. The app `none` gives no rows back, and the app `bad` fails. Its algorithm `first` gives the first row.

**`text.json`** has texts written to try every step that Go has as text, right and wrong, each with the `document` it gives and the `standard` text of that, or the `error` and the offset `at` where it's found. **`round_trip.json`** has documents made at random with their standard text, for every step.

**The new steps** (`walk`, `match`, `near`, `with`, `asof`, `insert`, `update`, `upsert`, `delete`, `saved`) share one schema, its data and its links. `expect` can also have `changed`, `after` (every row of the table when it's done), `new_versions` (the rows that got a new version), `names_no_column` (the error may not say which column), and `incomplete`. `setup` says what else has to be so: `hidden` lists the columns that are hidden, and in which rows, `may_set` the hidden columns that an `allow update of` names, the days on which rows were written, that a delete is free, that the query is live, or what a saved query may do. `versions` gives the rows at several moments, and a row that's gone from the next one was deleted. `access` is `"full"` or the access lines of the table for a member. `hidden` names, for a table and column, the rows whose value is hidden, or `"all"`, and `{"$hidden": true}` is the mark in an answer. `no_index`, `computed`, `spaces_after`, `spaces_to`, `form` and `cancel_after` say what their names say. Scores aren't in them.

**How they were made.** Rows with `go: same` came from running Go, in memory and through SQL, and both agreed. For `differs`, the rows are one of Go's two answers where `why` says so, and the others were written by hand from this document. So were all with `skip`. Errors have the kinds of this document, matched by hand to Go's messages.
