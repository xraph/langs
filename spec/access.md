# The words for permissions

Status: draft 7, 30 December 2026. Part of piece 0.7. Nothing here is built. Reviewed four times, with 18, 17, 10 and 9 findings. Three problems came back every time, so their rules are now closed lists of what's allowed. Those, the fourth round's other answers, and the rules for time windows, distinct quotas and reserved `lotaki.*` admin rights are in here, and nobody independent has checked them. They get reviewed again with the code that carries them out: writing with DQL, JSON in access rules, and what a change opens. [permissions.md](../permissions.md) explains the ideas. This page fixes the words, the grammar and the order in which a decision is made, so that two people building from it get the same answers.

## Grammar

The access lines sit inside a `table` block. In a schema file that's the block with the columns. In a Rust project the columns are in your structs, and the blocks are in a file of their own, such as `access.lotaki`, with only the access lines in them. It's the same with tables written in TypeScript or Python, where `lotaki dev` reads every `.lotaki` file in the folder it watches. `role`, `levels`, `labels`, `never together`, `never lent`, `fact`, `rules may use` and `total` stand by themselves. An `expression` is DTL, as in [dtl.md](dtl.md), with three answers. The words around it (`is empty`, `within`, `has … where`, a `window` and lengths of time) belong to this page and not to DTL. Lotaki's own reader handles them and hands the rest to `dtl-lang`.

```ebnf
table_rule  = belongs | share | also | handing | allow | require | limit | level | label | show | opens | never ;

belongs     = "belongs" "to" link [ "as" name ] { "," link [ "as" name ] } ;
share       = "share" rank { ">" rank } "with" holder { "," holder } ;
holder      = "person" | "team" | "service" | "link" ;
also        = rank "also" "from" link [ "as" rank ] ;           (* the same rank there, unless you name one *)

handing     = rank "can" "hand" "on" ;                          (* whoever has it may give it to somebody else *)

allow       = "allow" action { "," action } "when" condition
            | "allow" "update" "of" columns "when" condition ;
require     = "require" what [ except ] ;
what        = condition
            | "set" column [ value ] "when" condition
            | "set" column [ value ] approved [ "when" condition ] ;
approved    = "approved" "by" integer "with" permission [ "within" duration ] ;
except      = "except" kind { "," kind } ;
kind        = "members" | "guests" | "support" | "services" | "agents" | "nobody" ;

limit       = "limit" integer "different" table [ "via" link ] "per" ( "person" | "login" ) "per" period [ except ]
            | "limit" "one" "side" "of" link [ "for" duration ] [ except ] ;
level       = "level" name | "level" "from" column | column "level" name ;
label       = "label" name { "," name } | "label" "from" column | column "label" name { "," name } ;
show        = "show" column "as" part ( "unless" | "when" ) condition ;
part        = "first" "(" integer ")" | "last" "(" integer ")" | "hidden" | "domain" | "year" ;
opens       = column "opens" ( "with" permission | "freely" ) ;
never       = "never" "limit" ;                 (* no temporary limit may touch this table *)

role_block  = "role" name [ "includes" name { "," name } ] "{" [ role_line ] { end [ role_line ] } "}" ;
role_line   = ( permission | taking ) { "," ( permission | taking ) }
            | "may" "give" given { "," given } [ "and" "pass" "on" ]
            | cleared
            | "emergency" "for" duration [ "past" past { "," past } ] ;
end         = ";" | line_end ;                  (* not after a comma: there the line goes on *)
cleared     = "cleared" ( "to" name | "for" name { "," name } ) ;
taking      = "take" name ;                     (* the right to take an emergency role *)
past        = "levels" | "labels" | "limits" | "walls" | "approvals" ;
given       = "membership" "of" name | "fact" name | "cleared" ( "to" name | "for" name ) | taking | name | permission ;
permission  = table "." ( action | name | "*" ) | string ;
action      = "read" | "insert" | "update" | "delete" ;

giving      = "never" "together" ( name | permission ) "," ( name | permission ) ;
lent        = "never" "lent" permission { "," permission } ;
levels      = "levels" name { "<" name } ;
labels      = "labels" name { "," name } ;
fact        = "fact" name type ;                (* supplied by the login, and never a column of yours *)
functions   = "rules" "may" "use" name { "," name } ;
total       = "total" name "from" table "by" columns "counting" column [ "at" "least" integer ]
              "{" { name "=" ( "count" "(" ")" | "sum" "(" column ")" | "avg" "(" column ")" ) } "}" ;

condition   = both { "or" both } ;
both        = maybe { "and" maybe } ;
maybe       = [ "not" ] test ;
test        = "(" condition ")"
            | "has" expression [ "where" test ]
            | window compare side
            | expression [ "is" [ "not" ] "empty" | "within" duration | compare side ] ;
compare     = "==" | "!=" | "<=" | ">=" | "<" | ">" | "in" ;
side        = window | expression ;
window      = ( "sum" | "count" ) "(" [ column "," ] { "same" column "," } "by" column "," duration [ "where" test ] ")" ;

period      = "hour" | "day" | "month" ;
duration    = integer ( "minutes" | "hours" | "days" ) ;
```

An `allow update` without `of` covers every column. `of` goes with `update` and nothing else: a row is read, added or deleted whole. To hide one column from some people, use `show ... as hidden`.

**Where an expression ends.** Inside a rule an `expression` stops before `and`, `or`, `not`, a comparison, `is`, `within`, `where`, `except` and the other words of this grammar, unless they stand in brackets that belong to it. So the words between two parts of a rule are always this page's and never DTL's. `??` would read differently in the two when it stands in one stretch with `not`, `and`, `or` or a comparison, meaning at the same depth of brackets and in the same condition. It's refused there without brackets of its own: `not (data.blocked ?? true)`.

**Words that are taken.** `and`, `or`, `not`, `in`, `is`, `empty`, `within`, `has`, `where`, `when`, `unless`, `except`, `approved`, `row`, `it`, `old`, `user`, `login`, `purpose`, `can`, `now`, `if`, `then`, `else`, `match`, `try`, `true`, `false`, `null`, and the six kinds `member`, `guest`, `support`, `service`, `agent`, `nobody`. These end an expression or mean what this page says. Every other word of the grammar is an ordinary name inside a condition, so a column can be called `person`, `level` or `count`. `sum` and `count` are only a window with a bracket and a length of time in it. A column whose name is taken is written `row.support` or `it.support`. A bare name that's both a column and a rank of the table is refused. If a taken word used bare is also a column of the table, you get a warning.

**Where a rule in a table ends.** At the end of the line, unless a bracket is still open, the line ends with a comma, or the next line begins with `and`, `or`, `when`, `unless`, `except`, `approved` or `within`. Those carry on the rule above, however they're indented. There's one exception, for a column with such a name: if the whole line is `<word> level` or `<word> label` with a name behind it, or `<word> opens freely` or `<word> opens with` and a permission, it begins a rule. `and level < 5` isn't, so it carries on.

**`where` takes one test.** For more than one, use brackets: `has block where (person == user.id and until > now())`. An `and` or `or` behind a `where` without brackets is refused, because it could belong to either side.

**Where a line in a role ends.** At the end of the line, at `;` or at `}`. A comma only joins things of one kind, so everything after `may give` is given and nothing after it is held. If a line ends with a comma, the next one belongs to it.

`allow` without `when` isn't in the grammar on purpose: a table that's open to every member says `allow read when member`.

**The role `administrator` and reserved `lotaki.*` rights.** A schema with access rules has to have `administrator`. A tenant's first person gets it, for the whole tenant and without an end. It holds what its own lines say, like any other role, so an administrator doesn't read a table unless it's listed. Only the rescue actions in [permissions.md](../permissions.md#theres-always-an-administrator) come with the name. What it `may give` is also the limit for the roles customers make, because nobody can put a permission in a role that they may not give. The name `lotaki` is reserved: no table or role may be called `lotaki`, and `lotaki.<right>` is closed to five built-in admin rights (`lotaki.keys`, `lotaki.access_log`, `lotaki.settings`, `lotaki.tenants` for tenant administrators, and `lotaki.server` for installation operators in `home`).

**A line that asks for another permission than it opens** is legal, and the schema tool warns about it: `allow insert when can(read)` lets every reader add rows.

## Words you can use in a condition

| Word | Is |
|---|---|
| `can(read)`, `can("asset.price")` | Whether a role gives you this permission for this row |
| `viewer`, `editor`, or any rank you named | Whether you have that rank on this row, or a higher one |
| `user.<fact>` | A fact about the person: a column of the table of people, or one declared with `fact`. Unknown if they don't have it. One from a login can always be missing, a column only if it can be empty |
| `login.second_factor within 15 minutes` | How long ago the login was made surer |
| `purpose` | What the task said it's for. Unknown if it said nothing |
| `member`, `guest`, `support`, `service`, `agent`, `nobody` | Which kind is asking. Always yes or no |
| `row.<column>` or just the column | This row. In a `require` for a changed row, `old.<column>` is the row as it was, see [below](#rules-with-old) |
| `has <link> where <condition>` | Whether at least one linked row fits. Inside `where` a bare name is a column of the linked row, `it.<column>` says the same more clearly, and `row.<column>` is the row the rule is about. A bare name that's a column in both tables is refused. In a `has` inside another one, `it` is the row of the inner one and `row` is still the rule's, so the one in the middle can't be named. A rule looks at linked rows with full access, whoever is asking: otherwise somebody who can't see a block would get past it. What it looked at counts for the conflict check, and nobody is shown it |
| `now()` | The moment of the transaction |

Not allowed in a condition: random functions, calls to outside services, `query(...)`, and functions of a plugin the schema hasn't accepted for rules.

## How one decision is made

For one identity, one row and one action, in this order:

1. **Shut out.** If the identity is ended, or the tenant is closed to it, the answer is no.
2. **Roles and ranks.** Collect the permissions its entries give for this row now: by role, by scope, by team, by rank, by `also from`. Entries that haven't begun, have ended, or name another life don't count. If two roles that are `never together` both reach this identity, neither gives anything.
3. **`allow`.** Join all lines for this action with `or`. For `update`, each changed column needs a yes from a line that covers it: one without `of`, or one that names it. A column that's hidden from you in that row always needs one that names it, since setting it blind is a way to guess it.
4. **`require`.** Join all lines with `and`, leaving out a line only if the identity has at least one kind and the line excepts all of them. Levels, labels, walls, quotas, temporary limits and the lines customers added are in this group.
5. **Result.** `allow` and `require`. Only yes opens. No and unknown both close, and the difference shows only in `why`.
6. **Cutting down.** If a task or key names permissions, the action has to be among them, and the row inside its limits.

Then every other identity in the chain goes through the same steps, and all of them have to come out as yes. An agent without a name, such as the tools of the local preview, can't hold a role. For it, what `allow` says about the person it acts for counts, every `require` is asked for the agent as well, and the limits of its login apply in step 6. Quotas and walls are written down last, when everything else said yes, and before the rows leave.

A `require set` with a `when` is a rule about the row as it will be. It runs if the change touches its column or any column in the condition, and if the row afterwards has the value the line names. A payment that's already paid therefore can't get another amount without the approval.

For an update, steps 2 to 6 run on the row as it was and on the row as it will be, and reading the old row is needed too. If one role holds two permissions that are `never together`, or two roles do between them, that identity has neither. An insert is checked on the new row, a delete on the old one.

**Unknown takes the stricter side, everywhere.** In an `allow` and a `require` that means closed. In a condition behind `when` that turns a limit on, it means that the limit is on: `show salary as hidden when ...` hides, and `require set status "paid" approved by 2 when ...` asks for the approval. Behind `unless` it's the same: the column stays hidden. If several `show` lines fit one column, the strictest counts: hidden before a part, and two different parts together are hidden.

**A value from a JSON column has to have the type its place needs.** The table for that is the one the schema check uses for ordinary columns, in [dtl.md](dtl.md#types-inside-lotaki). It covers every operator, index, function argument and condition. A value of another type is an error there, so it's unknown. It's never turned into something else, never counts as 0 or as an empty list, and never counts as true or false because of what it holds. Some examples:

| Written | With this in the column | Is |
|---|---|---|
| `data.open` as a condition | The text `"false"`, a number, nothing | Unknown |
| `data.open != false`, `not data.open == false` | The text `"false"` | Unknown |
| `"blocked" in data.flags` | The text `"blocked"` | Unknown. `in` needs a list or an object on the right |
| `data.used - data.limit <= 0` | The texts `"9"` and `"5"` | Unknown |
| `as_int(data.risk) < 5` | A list. A text is fine, since that's what the function is for | Unknown |
| `data.blocked != true` | Nothing, or JSON's `null` | Yes, as with an empty column |

The full rule, with the functions that take a value out of JSON, is in [dtl.md](dtl.md#values-out-of-json-in-an-access-rule). An empty value only goes where an empty column may go: beside `==`, `!=`, `??`, `is empty`, and in the functions made for it. Everywhere else it's unknown. If a missing key should close, write `data.blocked == false`.

**Clearance.** A role says `cleared to secret` or `cleared for medical`, and like any role it's given with a scope and an end. Without one you have the lowest level and no label. A row with `level secret` takes clearance to `secret` or higher, a row with two labels takes both. `level from <column>` and `label from <column>` read it from the row. `label from` can also read a list of texts. An empty column, or a name that isn't declared, is unknown and closes the row. An empty list means no label, so that there's a way to say it. On a column, `<column> level secret` hides that column from everybody without the clearance, and they can't set it either, in a new row or an old one, whatever an `allow update of` says. Changing the level or the labels of a row takes clearance for the old and the new ones. Lowering a level, or taking a label off, also takes the right to give the clearance that's no longer asked for: `may give cleared to secret`, `may give cleared for medical`. The right to give a level covers the ones below it. Changing `medical` into `legal` takes one off. An `opens` line for that column doesn't replace this.

**Emergency.** A role with an `emergency` line isn't given to anybody. Whoever is allowed to take it gets it for at most that long, with a reason. The permission for that is written `take on_call`. Giving somebody that permission counts as giving everything the role holds, so it takes the right to give all of it. No other role may include an emergency role, and nobody may give one, or it would be there all the time. `past` names the limits it gets past. A plain `require` and `never together` aren't among them.

**Never lent.** A permission in a `never lent` line stays behind when somebody stands in for its holder, and an agent acting for them doesn't get it either.

### Rules with `old`

`old.` compares the two rows, so such a rule can't run on one of them. It's only for `require`, and for any change to an existing row. If the whole condition is a chain of parts joined by `and`, with no `or` outside brackets, each part counts as a line of its own. That changes nothing about the answer. If there's an `or`, the condition stays in one piece. What stands behind `when` is never split. A part without `old.` runs on both rows, like every rule. A part with it runs once, with `old.` for the row as it was and bare names for the row as it will be. `can(...)`, a rank and `has` in such a part are asked for both rows: yes if both say yes, no if both say no, and otherwise unknown.

A bare column in such a part has to be there with `old.` too, or it's refused: `require old.status == "draft" or site == user.site` never looks at the site the row had. Deletes and inserts have only one row, and there a part with `old.` isn't asked.

**Kinds.** Everyone is at least one of the six. Nobody is whoever has no login and no share link, and is never one of the others as well. A person with a role or a team in the tenant is a member. A person with only shares, or somebody holding a share link, signed in or not, is a guest. Your operators and whoever signed in as a customer are support. Programs with a login of their own are services. Anything that runs for an agent is an agent, and the person it acts for is a separate identity with a kind of their own. A model provider is no identity and has no roles. It has a list of the columns it may see, and whatever isn't on it is hidden for the whole chain. If somebody is two kinds, a `require` leaves them out only if it excepts both.

## What a change opens

A change that opens something takes the right to give it. The core works that out from the schema, for every change by anybody:

1. Does the changed, added or deleted row belong to a table that a rule, a share or a role looks at? If not, there's nothing to do.
2. If it only decides who may see this row itself, and the row is new, there's nothing to do either.
3. If a condition in a rule of this table asks about the column, such as `status == "published"`, the change may open what that rule decides. It takes the right to give the table's permission for each action those rules are about, for this row. It doesn't matter which way the value goes, because nobody can say who gains.

   | The column is asked about in | Takes the right to give |
   |---|---|
   | `allow read` and so on | That action: `may give asset.read` |
   | `require` | `read`, `update` and `delete`, as far as the table has an `allow` for them. Not `insert`, since the row is there already |
   | The condition of a `show` | `read` |
   | `limit one side of`, the link itself | `read` |
   | `require set ... when`, or a part with `old.` | `update`. The column that the line limits doesn't count. A column the part compares with its own `old.` doesn't count either, if it's the only such column in that part. With two of them both count, or one person could change them one after the other |
   | A condition behind `has`, in another table | The same, for that other table |
   | A line that a customer added | Nothing, as [permissions.md](../permissions.md) says. Whoever may change the column can lift it |

   For many columns that's too strict: a clerk who corrects an amount would need the right to give. For those you write `amount opens freely`, or name a permission. It's the strict way round on purpose, and the schema tool lists every column it applies to.
4. If it carries permissions along a link or a team, each of those has to be covered by the right to give of whoever makes the change. For a team, `may give membership of` that team is enough. For a fact, it takes `may give fact`.
5. If the column has an `opens with`, whoever has that permission may make the change, and steps 3 and 4 aren't asked. With `freely`, nothing is asked.
6. If the human who makes the change would get something they didn't have, by any account, service or key of theirs, it's refused. That's checked for them alone, by asking the rules for this row before and after. A column with an `opens` line keeps its old value for that question, so taking a free task or reopening a finished document works if the schema says so. What comes from roles, teams, shares, facts and other tables always counts.
7. A change to a level or a label also follows the paragraph on clearance above.

**Setting something you can't see.** A column that you don't see whole in this row, because of a `show`, a level or a label, is hidden from you. `last(4)` counts as hidden. Only what's displayed differs. You can only set it with an `allow update of` that names it, and then nothing about the answer may depend on what it held:

- It counts as changed, also if you gave the value it had.
- In a part with `old.`, its old value is unknown, so that part closes unless something else decides it.
- In step 6, what the old value already gave you isn't taken off.
- For levels and labels it counts as having had the highest level and every label.

What's left is a rule without `old.` that asks about a hidden column. It runs on the row as it was, and its answer tells you something. The schema tool lists those.

Deleting counts too: removing somebody from a list of blocked people opens what the block had closed.

## Yes, no and unknown

| `a` | `b` | `a and b` | `a or b` | `not a` |
|---|---|---|---|---|
| yes | yes | yes | yes | no |
| yes | no | no | yes | no |
| yes | unknown | unknown | yes | no |
| no | yes | no | yes | yes |
| no | no | no | no | yes |
| no | unknown | no | unknown | yes |
| unknown | yes | unknown | yes | unknown |
| unknown | no | no | unknown | unknown |
| unknown | unknown | unknown | unknown | unknown |

- A comparison with something unknown is unknown, `==` and `!=` too. An **empty** column isn't unknown: `site != "A"` is yes for a row without a site, as everywhere in DTL.
- `is empty` and `is not empty` answer yes or no for a column, and unknown for an erased one.
- `a ?? b` gives `b` if `a` is empty. If `a` is unknown it stays unknown. Otherwise `user.site ?? "HQ"` would put somebody with a missing fact at headquarters.
- `if` and `match` on an unknown value are unknown, whatever the branches say.
- `x in list` is unknown if `x` or the whole list is, even for an empty list. Otherwise it's yes if one entry is equal, unknown if none is and one entry is unknown, and no if not.
- The full tables, also for `if`, `match`, `try` and lists, are in [dtl.md](dtl.md#5-access-rules). If the two pages ever differ, that one counts.
- An error makes the smallest part around it unknown, and the rest goes on. **A limit on steps or memory makes the whole rule unknown.** Once the steps are used up there are none left for the rest, and what still opened would depend on which side ran first.
- `has … where …` is yes if one row certainly fits, no if none can, and unknown if the only ones that might fit can't be decided. `where` takes one test, or everything in its brackets.
- A `window` counts or sums the table's rows as they'll be when the change commits, the changed one included, with full access as `has` does (what it reads counts for the conflict check, and nobody is shown it). `by <column>` names a date (`00:00:00Z` UTC) or UTC timestamp column of the table, and every row from `now() - duration` on counts, future dates and times included, so dating a row ahead never slips past it. `where` filters which rows enter the window, such as `where status == "paid"`; bare column names inside `where` refer to the scanned row (`it.<column>` says the same, and `row.<column>` refers to the row being written). `sum` needs a number or decimal column in front. If the changed row or any matching row has an empty (`null`) or unknown value in its `by` column or summed column, or an unknown `same` column or `where` test, the window is unknown (closing `require`, so leaving `paid_at` empty on a `"paid"` row never slips past the cap).
- In `limit N different <table>`, if `<table>` is this table itself, `via` isn't allowed and distinct row keys of this table are counted. If `<table>` is another table, `via <link>` names which link to `<table>` identifies the counted row; `via` may be left out only when this table has a single link to `<table>`. All `limit` lines counting the same target `<table>`, scope (`person` or `login`) and period (`hour`, `day` or `month`) share one distinct-row bucket (capped at the lowest applicable `N`), and a row whose optional `via` link is empty adds no fingerprint to that `<table>` bucket.

What's unknown: a fact the person doesn't have, an erased value, a chain of links longer than 32, a missing plugin, a purpose nobody stated, and anything that needs the clock while it's in doubt.

## What gets refused when you save the schema

| Written | Why it's refused |
|---|---|
| `allow read of name`, also with `insert` or `delete`, or several actions with `of` | Columns only count for `update`. It would look like one column and open the row |
| `not data.blocked ?? true`, `site != user.site ?? "HQ"` | Two readings. Put brackets around the `??` |
| A bare name inside `has ... where` that fits both rows, or is a word of this page | Two readings. Write `it.site == row.site` |
| A rank, role, level or label with a name that's taken, such as `share owner > guest`, and a name declared with `fact`. A column of the table of people may have one, since you always write `user.` in front of it | `allow read when guest` would mean every guest and not that rank |
| `cleared to` or `level` with a name that isn't in `levels`, `cleared for` or `label` with one that isn't in `labels` | Unknown name |
| `has x where a and b` | Two readings. Put the `where` part in brackets, or the whole `has` |
| `old.` in an `allow`, or a bare column beside it that isn't there with `old.` | It would skip a check of the row as it was |
| `includes` or `may give` with an emergency role | It isn't given to anybody |
| `may give cleared for medical, legal`, `membership of night, day`, `fact site, shift` | `legal` would be the role of that name. Repeat the words: `cleared for medical, cleared for legal`. The same after `cleared to` and `take`. Bare names have to stand before all of those in the list, or on a line of their own |
| `allow` on a column that doesn't exist, a rank nobody declared | Unknown name, with the nearest one |
| A `share` with two ranks of the same name, or `also from` with a rank the other table doesn't have | Doesn't lead anywhere |
| `role manager includes engineer` and the other way round | A circle |
| A `never together` with the administrator role or something only it has | Nobody could give either |
| `show` on a column whose type can't hold "hidden" | You'd find out when a query fails |
| `require set price approved by 2` where nobody but the one asking could agree | Listed as a warning, since people come and go |
| `sum` without a column in front, a `window` whose `by` column isn't a date or timestamp, `different <table>` without `via` when there's no link or more than one link to `<table>`, or a table/role named `lotaki` or an unknown `lotaki.<right>` | Doesn't say what to count or when, or uses a reserved `lotaki.*` admin name |
| A total without `counting`, or with `min` or `max` | It could show one person |
| A customer's line with `allow`, or without `require` | Customers can only narrow |
| A condition that's always yes in `require`, or always no in `allow` | A warning. It's usually a mistake |

These are only listed, and you mark them as meant: a table with no `allow`, a column a rule depends on without `opens`, an action or check that can give a hidden value away, and two totals that differ by one group.

## An example with everything in it

```
levels public < internal < secret
labels medical, legal
never together "payment.enter", "payment.approve"

table folder {
  belongs to folder as parent
  share owner > editor > viewer with person, team, link
  viewer also from parent
  editor also from parent
  owner  also from parent

  allow read    when can(read) or viewer
  allow insert  when can(insert) or editor
  allow update  when can(update) or editor
  allow delete  when owner
}

table patient_note {
  belongs to patient
  level secret
  label medical

  allow read   when can(read)
  allow insert when can(insert)

  require purpose == "treatment" or (has patient.consent where it.kind == purpose)
  require login.second_factor within 15 minutes   except services
  limit 200 different patient per person per day  except services
}

table payment {
  allow read, insert when can(insert)
  allow update of status when can("payment.approve") or can(insert)

  require set status "paid" approved by 2 with "payment.approve" within 7 days
          when amount > 10000 or sum(amount, same supplier, by paid_at, 7 days where status == "paid") > 10000
}

table customer {
  allow read when can(read)
  show card_number as last(4) unless can("customer.card")
  limit one side of competitor_group for 365 days
  region opens with "customer.move"
}

role clerk   { payment.insert, customer.read }
role lead    includes clerk {
  "payment.approve"
  may give clerk, membership of night_shift
}
role doctor  { patient_note.read; cleared to secret; cleared for medical }
role on_call includes doctor { emergency for 60 minutes past limits }
never lent "payment.approve"
fact shift string

total salary_by_department from employee by department counting person at least 10 {
  people  = count()
  average = avg(salary)
}
```

`allow read, insert` with several actions is short for one line each.

## Schema files and plugin blocks

Every `.lotaki` file uses `//` for comments to the end of the line. Core schema items always use `{ ... }` blocks (`table`, `shared table`, `choice`, `role` and `total`). Plugin blocks registered through piece 3.2 (such as `agent`, `models` and `tool` from `lotaki-agents`) accept either `{ ... }` braces or `:` followed by an indented block (spaces only, deeper than the header line, ending at the first non-empty line at or left of the header's column), so both brace-style files and Studio's `agent triage:` preview parse into the same block tree.

A project declares its tables in one place: Rust structs, TypeScript `table(...)`, Python `Table` classes, or `.lotaki` files (piece 5.33), never two at once. When tables live in `.lotaki`, `choice` blocks and `table` column and option lines stand alongside the access rules above:

```
choice status { open, done }

table asset {
  people                                            // optional: marks the people table
  merge                                             // optional: default merge on non-numeric columns
  history = 90 days                                 // optional: or ttl = 24 hours

  id:     id key
  site:   link(site)
  title:  string
  status: status default = "open"
  email:  string? unique personal                   // `?` is optional; `personal(by = owner)` names another link
  salary: decimal(2) can_hide
  margin: decimal(2) sealed
  views:  i64 default = 0 merge(count) check(views >= 0)
  total:  decimal(2) = `price * count`              // computed DTL expression

  unique(site, title)
  index(site, status)
  search(title)
  meaning(from(title), size = 768)

  belongs to site
  allow read when can(read)
}
```

Built-in column types in `.lotaki` are `id`, `link(<table>)` (with optional `delete_with`), `string`, `bytes`, `bool`, `i64`, `f64`, `decimal(<places>)`, `uuid`, `date`, `time`, `json`, any declared `<choice>`, `array(<type>)`, `set(<type>)`, `list(<type>)`, `rich_text`, `vector(<size>)`, `file`, and column kinds registered by plugins. Multi-column keys use `key(source, at)` in place of `key` on one column, `shared table <name> { ... }` declares an installation-wide shared table, and `never_log` keeps a secret column's values out of `edits` in the access log. When tables are declared in Rust, TypeScript or Python, `.lotaki` `table` blocks hold only access lines, and any column or index line there is refused so the two can't drift.

## Kinds of error

`unexpected`, `missing`, `unknown_name` (a rank, role, level, label or fact), `unknown_column`, `unknown_table`, `ambiguous_column`, `brackets_needed` (two readings), `not_a_condition`, `circle`, `never_possible` (roles that nobody could give), `not_allowed_here` (`old.` in an `allow`, an emergency role in a list, a function the schema hasn't accepted). They share their numbers with the errors in [dql.md](dql.md#7-errors) where the name is the same.

## The case files

`cases/access/` has 175 cases, written by hand from this page.

- `decisions.json`: lines in a table, who asks and what for, and the answer for each row. `yes` opens. `no` and `unknown` both close.
- `shown.json`: what somebody sees of one row that's open. `{"$hidden": true}` is a hidden value and `{"$part": "al"}` a part of one.
- `saving.json`: lines that are refused when you save the schema, with the kind of error, and what a line in a role gives.

All three share a small schema with its rows and people at the top of the file. `check_access_grammar.py` reads every line in them. Not covered yet, and left to the pieces that build them: `sum` and `count` over a window, `limit`, walls, temporary limits, chains of several identities, totals, and what a change opens.

## Left open

- `keep_level`, which carries a level on through a task, is a setting of a login or an agent and not a word in the schema. Its place is settled with the agents in phase 11.
- Whether customers may write `limit` lines of their own. We'd say yes, since they only narrow. It has to wait for 3.22, which shows what a quota costs.
- Noise in totals, and levels with compartments. Neither is in 1.0.
