//! `rules cases`

mod common;

use common::{Ran, Repo};
use std::os::unix::{ffi::OsStrExt, fs::PermissionsExt};

const PIECES: &str = "\
# The plan

| Level | Which pieces | What you do |
|---|---|---|
| 7.7 Not a piece, its table has other columns in another order | x | y |

### Phase 1: storage core

| Piece | Needs | Level |
|---|---|---|
| 1.1 Project setup, the same CI rules | 0.8, 0.11 | A |
| 1.10 Rows | 1.1 | A |
| 1.16 Transactions, so 9.9 can't be mistaken for a piece | 1.1, 1.10 | A |

### Phase 2: languages

| Piece | Needs | Level |
|---|---|---|
| 2.4 `dtl-lang`: reading the language, all of [spec/dtl.md](spec/dtl.md) | 1.1 | B |
| 11.2 Approvals | | C |
";

/// A folder with the pieces above, this table as `docs/cases.md`, these finished pieces, and
/// this as `suite/deep/a.rs`. There is no `rules.conf`, because `rules cases` needs none.
fn with(table: &str, finished: &str, suite: &str) -> Repo {
    let repo = Repo::new();
    repo.write("docs/building.md", PIECES);
    repo.write("docs/cases.md", table);
    repo.write("finished.txt", finished);
    repo.write("suite/deep/a.rs", suite);
    repo
}

fn run(repo: &Repo) -> Ran {
    repo.run(&[
        "cases",
        "--pieces",
        "docs/building.md",
        "--table",
        "docs/cases.md",
        "--finished",
        "finished.txt",
        "--covers",
        "suite",
    ])
}

/// A table with these rows and the usual heading.
fn table(rows: &str) -> String {
    format!(
        "# Cases\n\nText.\n\n| Case | What happens | Piece |\n|---|---|---|\n{rows}\n\nMore text.\n"
    )
}

/// A test that covers these cases.
fn test(cases: &[&str]) -> String {
    let lines: String = cases
        .iter()
        .map(|case| format!("// covers: {case}\n"))
        .collect();
    format!("{lines}#[test]\nfn it_works() {{}}\n")
}

// Rows and pieces.

#[test]
fn rows_with_pieces_that_exist_are_fine() {
    let rows = "| Two people edit one row | The second runs again | 1.16 |\n\
                | Approvals, and runs that wait | Same | 11.2, 1.10 |";
    run(&with(&table(rows), "", "")).ok();
}

#[test]
fn a_row_without_a_piece_is_reported() {
    let rows = "| Fine | x | 1.1 |\n\
                | Empty one | x | |\n\
                | Dropped one | Not planned | Dropped |\n\
                | Whole phase | x | Phase 7 |\n\
                | Someday | x | later |\n\
                | Half dropped | x | 1.1, Not planned |";
    run(&with(&table(rows), "", "")).broken(&[
        "Empty one",
        "Dropped one",
        "Whole phase",
        "Someday",
        "Half dropped",
    ]);
}

/// 1.1 and 1.10 are two pieces, and neither stands in for the other or for 1.100.
#[test]
fn a_piece_that_does_not_exist_is_reported() {
    let rows = "| First | x | 1.1 |\n\
                | Second | x | 1.10 |\n\
                | Third | x | 1.100 |\n\
                | Fourth | x | 1.16, 3.5 |\n\
                | Fifth | x | 9.9 |\n\
                | Sixth | x | 0.8 |\n\
                | Seventh | x | 7.7 |\n\
                | Eighth | x | 1 |\n\
                | Ninth | x | 1.01 |\n\
                | Tenth | x | 1.1.1 |\n\
                | Eleventh | x | 1. later |\n\
                | Twelfth | x | x.2 later |";
    run(&with(&table(rows), "", "")).broken(&[
        "Third", "Fourth", "Fifth", "Sixth", "Seventh", "Eighth", "Ninth", "Tenth", "Eleventh",
        "Twelfth",
    ]);
}

#[test]
fn a_piece_number_that_is_only_the_start_of_another_does_not_exist() {
    let repo = with(&table("| Alone | x | 1.1 |"), "", "");
    repo.write(
        "docs/building.md",
        "| Piece | Needs | Level |\n|---|---|---|\n| 1.10 Rows | | A |\n| 1.16 More | | A |\n",
    );
    run(&repo).broken(&["Alone"]);
}

/// 1.2 is a version here and no piece. 1.1 is both, and it's finished.
#[test]
fn a_row_for_later_is_left_out() {
    let rows = "| Keeping data in one country | x | 2.0 later |\n\
                | Another | x | 1.2 later |\n\
                | And another | x | 1.1 later |\n\
                | One more | x | 1.2 later, 2.0 later |";
    run(&with(&table(rows), "1.1\n", "")).ok();
}

#[test]
fn a_row_that_is_not_planned_is_left_out() {
    let rows = "| Pools | Not needed | Not planned |\n\
                | Cypher itself | x | Not planned. It could be a plugin |\n\
                | Linked in | x | Not planned, maybe 9.9 |";
    run(&with(&table(rows), "1.1\n", "")).ok();
    run(&with(&table(rows), "1.1\n", &test(&["Pools"]))).broken(&["suite/deep/a.rs"]);
}

/// Only the piece cell decides, and an empty one is still an error.
#[test]
fn not_planned_in_another_cell_does_not_leave_a_row_out() {
    let rows = "| Not planned one | Not planned | |\n\
                | Not planned two | Not planned | 1.1 |";
    run(&with(&table(rows), "1.1\n", "")).broken(&["Not planned one", "Not planned two"]);
}

/// "Later" somewhere else in the row says nothing about the piece.
#[test]
fn later_in_another_cell_does_not_leave_a_row_out() {
    let rows = "| Saved 1.1 later | Refused, or 2.0 later | 1.1 |";
    run(&with(&table(rows), "1.1\n", "")).broken(&["Saved 1.1 later"]);
}

/// The part that isn't for later still has to make sense.
#[test]
fn a_row_that_is_only_partly_for_later_is_checked() {
    run(&with(&table("| Half of it | x | 3.5, 1.2 later |"), "", "")).broken(&["Half of it"]);
    let rows = table("| Half of it | x | 1.1, 1.2 later |");
    run(&with(&rows, "", "")).ok();
    run(&with(&rows, "1.1\n", "")).broken(&["Half of it"]);
    run(&with(&rows, "1.1\n", &test(&["Half of it"]))).ok();
}

// Tables.

#[test]
fn only_tables_whose_last_heading_is_piece_are_read() {
    let text = "\
| Use case | What it leans on | Ready after |
|---|---|---|
| Desktop app | Embedded | Phase 2 |

| Piece | Needs |
|---|---|
| Nothing here | either |

| Case | | What happens | Piece |
| :--- | :-: | --- | ---: |
| This one | a | b | nothing |

| Case | Piece | Note |
|---|---|---|
| Not here | 9.9 | text |
";
    run(&with(text, "", "")).broken(&["This one"]);
}

#[test]
fn a_cell_can_hold_a_line_that_is_not_a_border() {
    let rows = r"| Either `a \| b` or both | One \| two | 1.1 |
| Second \| 9.9 | x \| 3.5 | 1.10 |";
    run(&with(&table(rows), "", "")).ok();
    let covered = test(&["Either a | b or both", "Second | 9.9"]);
    run(&with(&table(rows), "1.1\n1.10\n", &covered)).ok();
    run(&with(&table(rows), "1.1\n1.10\n", "")).broken(&["Either a | b or both", "Second | 9.9"]);
}

#[test]
fn a_file_without_a_table_of_cases_is_an_error() {
    for text in [
        "",
        "# Cases\n\nNone yet.\n",
        "| Case | Ready after |\n|---|---|\n| One | Phase 2 |\n",
    ] {
        println!("{text}");
        run(&with(text, "", "")).wrong();
    }
    // One good file doesn't make up for another.
    let repo = with(&table("| One | x | 1.1 |"), "", "");
    repo.write("docs/none.md", "Nothing here.\n");
    repo.run(&[
        "cases",
        "--pieces",
        "docs/building.md",
        "--table",
        "docs/cases.md",
        "docs/none.md",
        "--finished",
        "finished.txt",
        "--covers",
        "suite",
    ])
    .wrong();
}

/// Somebody meant this heading, so nobody should find out much later that its rows were lost.
#[test]
fn a_heading_that_is_almost_piece_is_an_error() {
    for heading in [
        "piece",
        "PIECE",
        "Pieces",
        "pieces",
        "**Piece**",
        "*Piece*",
        "_Pieces_",
        "`Piece`",
        "**`piece`**",
        "~~Piece~~",
    ] {
        println!("{heading}");
        let other = format!("| Case | {heading} |\n|---|---|\n| One | 1.1 |\n");
        run(&with(&other, "", "")).wrong();
        // A proper one next to it doesn't make up for it.
        let both = format!("{}\n{other}", table("| Two | x | 1.1 |"));
        run(&with(&both, "", "")).wrong();
    }
    // In another column it's a word like any other.
    let first = format!(
        "| pieces | Note |\n|---|---|\n| One | 9.9 |\n\n{}",
        table("| Two | x | 1.1 |")
    );
    run(&with(&first, "", "")).ok();
}

#[test]
fn a_table_in_a_quote_is_an_error() {
    let real = table("| One | x | 1.1 |");
    for start in [">", "> ", "  > ", "> > "] {
        println!("{start:?}");
        let rows = ["| Case | Piece |", "|---|---|", "| Lost | 9.9 |"];
        let quote: String = rows.iter().map(|row| format!("{start}{row}\n")).collect();
        run(&with(&format!("{real}\n{quote}"), "", "")).wrong();
        run(&with(&format!("{quote}\n{real}"), "", "")).wrong();
        let repo = with(&real, "", "");
        repo.write("docs/building.md", &format!("{PIECES}\n{quote}"));
        run(&repo).wrong();
    }
    run(&with(&format!("> Only a quote.\n\n{real}"), "", "")).ok();
}

/// The borders at the ends of a row can be missing, and a single row can be left of a table.
#[test]
fn a_quote_with_a_table_or_a_row_is_an_error_without_its_borders_too() {
    let real = table("| One | x | 1.1 |");
    for quote in [
        "> Piece | What\n> --- | ---\n",
        "> Piece | What\n> --- | ---\n> 1.2 | b\n",
        "> | 1.2 | b |\n",
    ] {
        println!("{quote}");
        let repo = with(&real, "", "");
        repo.write("docs/building.md", &format!("{PIECES}\n{quote}"));
        run(&repo).wrong();
        run(&with(&format!("{real}\n{quote}"), "", "")).wrong();
    }
}

/// Whoever reads the page sees a row like the others.
#[test]
fn a_row_without_its_first_border_right_after_a_table_is_an_error() {
    for lost in [
        "Lost | x | 9.9 |",
        "Lost | x | 9.9",
        "  Lost | x | 9.9 |",
        "Lost `|` | x | 9.9",
        "a word\nLost | x | 9.9 |",
    ] {
        println!("{lost}");
        run(&with(&table(&format!("| One | x | 1.1 |\n{lost}")), "", "")).wrong();
        let more = format!("| One | x | 1.1 |\n{lost}\n| Two | x | 1.1 |");
        run(&with(&table(&more), "", "")).wrong();
    }
    let repo = with(&table("| One | x | 1.1 |"), "", "");
    repo.write("docs/building.md", &format!("{PIECES}1.17 Lost | | A |\n"));
    run(&repo).wrong();
}

/// With `-` missing it's a row, and one without a piece.
#[test]
fn a_row_of_empty_cells_is_no_border() {
    let ran = run(&with(&table("| One | x | 1.1 |\n| | | |"), "", ""));
    if ran.code != 1 {
        ran.fail("the empty row names no piece, so this should give 1");
    }
    // Here the second line is no border, so there's no table in this file.
    run(&with("| Case | Piece |\n| | |\n| One | 1.1 |\n", "", "")).wrong();
}

/// With a cell too few or too many, the last one may not be the piece.
#[test]
fn a_row_with_the_wrong_number_of_cells_is_reported() {
    let rows = "| Fine | x | 1.1 |\n| Too few | 1.1 |\n| Too many | x | y | 1.1 |\n| Not escaped a|b | x | 1.1 |";
    let ran = run(&with(&table(rows), "", ""));
    ran.broken(&["Too few", "Too many", "Not escaped a"]);
    let ran = run(&with(&table("| Fine | x | 1.1 |\n|"), "", ""));
    if ran.code != 1 {
        ran.fail("a row without any cell should be reported, with code 1");
    }
}

#[test]
fn a_row_of_the_plan_without_a_number_is_no_piece() {
    let repo = with(&table("| One | x | 1.10 |"), "", "");
    let more = "| More to come | | C |\n|\n| 1.x Later | | C |\n| 1.10 Rows | 1.1 | A |\n";
    let text = format!("| Piece | Needs | Level |\n|---|---|---|\n{more}");
    repo.write("docs/building.md", &text);
    run(&repo).ok();
    repo.write("docs/cases.md", &table("| One | x | 1.x |"));
    run(&repo).broken(&["One"]);
}

/// Leaving it out for later doesn't help if the columns are wrong.
#[test]
fn a_row_for_later_with_the_wrong_number_of_cells_is_reported() {
    let rows = "| Later one | 1.2 later |\n| Not that | Not planned |";
    run(&with(&table(rows), "", "")).broken(&["Later one", "Not that"]);
}

#[test]
fn a_row_without_its_last_border_works() {
    let text = "| Case | What happens | Piece\n|---|---|---\n| One | x | 1.1\n| Two | x | 9.9\n";
    run(&with(text, "", "")).broken(&["Two"]);
    run(&with(text, "1.1\n", &test(&["One"]))).broken(&["Two"]);
    run(&with(
        &text.replace("9.9", "1.10"),
        "1.1\n",
        &test(&["One"]),
    ))
    .ok();
}

/// An empty line ends a table, and the rows after it would be lost without a sound.
#[test]
fn a_row_outside_any_table_is_an_error() {
    let lost = "| Lost | x | 9.9 |";
    run(&with(
        &table(&format!("| One | x | 1.1 |\n\n{lost}")),
        "",
        "",
    ))
    .wrong();
    run(&with(
        &format!("{lost}\n\n{}", table("| One | x | 1.1 |")),
        "",
        "",
    ))
    .wrong();
    // The same goes for the pieces, where a lost one would only look like a wrong number.
    let repo = with(&table("| One | x | 1.1 |"), "", "");
    repo.write(
        "docs/building.md",
        &format!("{PIECES}\n| 1.17 Lost | | A |\n"),
    );
    run(&repo).wrong();
}

#[test]
fn a_border_in_a_sentence_is_only_text() {
    let text = format!(
        "Write a | b, or `x || y`.\n\n{}",
        table("| One | x | 1.1 |")
    );
    run(&with(&text, "", "")).ok();
}

#[test]
fn a_table_in_a_block_of_code_is_an_example() {
    let example = "```\n| Case | What happens | Piece |\n|---|---|---|\n| Example | x | 9.9 |\n\n| Lost | x |\n```\n";
    let real = table("| One | x | 1.1 |");
    run(&with(&format!("{example}\n{real}"), "", "")).ok();
    run(&with(
        &format!("{real}\n{}", example.replacen("```", "```text", 1)),
        "",
        "",
    ))
    .ok();
    // Rows after the block count again.
    run(&with(
        &format!("{example}\n{}", table("| One | x | 9.9 |")),
        "",
        "",
    ))
    .broken(&["One"]);
    // On its own it's no table at all.
    run(&with(example, "", "")).wrong();

    let repo = with(&table("| One | x | 1.17 |"), "", "");
    repo.write(
        "docs/building.md",
        &format!(
            "{PIECES}\n```\n| Piece | Needs | Level |\n|---|---|---|\n| 1.17 Example | | A |\n```\n"
        ),
    );
    run(&repo).broken(&["One"]);
}

/// A block ends with at least as many of the same marks as it began with, and nothing after them.
#[test]
fn a_block_of_code_ends_only_with_its_own_marks() {
    let hidden = "| Case | Piece |\n|---|---|\n| Example | 9.9 |\n";
    let real = table("| One | x | 1.1 |");
    for (begin, not_yet, end) in [
        ("```", "~~~", "```"),
        ("~~~", "```", "~~~"),
        ("````", "```", "````"),
        ("```", "``", "`````"),
        ("~~~~~", "~~~~", "~~~~~~"),
        ("```", "```text", "```"),
        ("~~~ text", "~~~ text", "~~~"),
        ("```text", "| x |", "   ```  "),
        ("   ~~~", "", "~~~"),
    ] {
        println!("{begin} and {not_yet} and {end}");
        let block = format!("{begin}\n{not_yet}\n{hidden}{end}\n");
        run(&with(&format!("{block}\n{real}"), "", "")).ok();
        run(&with(&format!("{real}\n{block}"), "", "")).ok();
        // What comes after the block counts again.
        let wrong = table("| One | x | 9.9 |");
        run(&with(&format!("{block}\n{wrong}\n{block}"), "", "")).broken(&["One"]);
        // Without its end it never ends.
        let open = format!("{real}\n{begin}\n{not_yet}\n{hidden}");
        run(&with(&open, "", "")).wrong();
    }
}

/// Code in a sentence can stand at the start of a line, and with any number of marks.
#[test]
fn code_in_a_sentence_begins_no_block() {
    let wrong = table("| One | x | 9.9 |");
    for text in [
        "```x``` is code",
        "``` a | b ``` too",
        "``x``",
        "~~x~~ is gone",
    ] {
        println!("{text}");
        run(&with(&format!("{text}\n\n{wrong}\n{text}\n"), "", "")).broken(&["One"]);
    }
}

/// With four spaces the marks are only text in markdown, so they begin no block and end none.
#[test]
fn marks_with_four_spaces_before_them_are_no_block() {
    let right = table("| One | x | 1.1 |");
    let wrong = table("| One | x | 9.9 |");
    let hidden = "| Case | Piece |\n|---|---|\n| Example | 9.9 |\n";
    for marks in ["```", "~~~", "````text"] {
        println!("{marks}");
        // Everything after the marks counts, and so does a table between two of them.
        run(&with(&format!("Text.\n\n    {marks}\n\n{wrong}"), "", "")).broken(&["One"]);
        run(&with(&format!("Text.\n\n    {marks}\n\n{right}"), "", "")).ok();
        let between = format!("    {marks}\n\n{wrong}\n    {marks}\n");
        run(&with(&between, "", "")).broken(&["One"]);
        // Three spaces are still fine.
        let block = format!(
            "   {marks}\n{hidden}   {}\n",
            marks.trim_end_matches("text")
        );
        run(&with(&format!("{block}\n{right}"), "", "")).ok();
    }
    for marks in ["```", "~~~"] {
        println!("{marks} that ends nothing");
        let block = format!("{marks}\n    {marks}\n{hidden}{marks}\n");
        run(&with(&format!("{block}\n{right}"), "", "")).ok();
        run(&with(&format!("{right}\n{marks}\n    {marks}\n"), "", "")).wrong();
    }
}

#[test]
fn a_block_of_code_that_never_ends_is_an_error() {
    let open = format!(
        "{}\n```\n| Case | Piece |\n|---|---|\n| Hidden | 9.9 |\n",
        table("| One | x | 1.1 |")
    );
    run(&with(&open, "", "")).wrong();
    let repo = with(&table("| One | x | 1.1 |"), "", "");
    repo.write("docs/building.md", &format!("{PIECES}\n```\nsome code\n"));
    run(&repo).wrong();
}

#[test]
fn several_tables_can_be_given_in_both_ways() {
    let repo = with(&table("| First | x | 1.1 |"), "", "");
    repo.write(
        "docs/match.md",
        "| fabriq | Lotaki | | Piece |\n|---|---|---|---|\n| Second | x | Better | 9.9 |\n",
    );
    let (start, end) = (
        ["cases", "--pieces", "docs/building.md"],
        ["--finished", "finished.txt", "--covers", "suite"],
    );
    for tables in [
        &["--table", "docs/cases.md", "docs/match.md"][..],
        &["--table", "docs/cases.md", "--table", "docs/match.md"][..],
        &["--table", "docs/match.md", "--table", "docs/cases.md"][..],
    ] {
        repo.run(&[&start[..], tables, &end[..]].concat())
            .broken(&["Second"]);
    }
}

#[test]
fn two_rows_with_the_same_case_are_reported() {
    let twice = table("| Same | x | 1.1 |\n| Other | x | 1.1 |\n| Same | y | 1.10 |");
    run(&with(&twice, "", "")).broken(&["Same"]);
}

/// Whichever comes first, the one that's finished needs its test. The other one doesn't change
/// that.
#[test]
fn two_rows_with_the_same_case_need_a_test_if_one_is_finished() {
    for rows in [
        "| Same | x | 1.1 |\n| Same | y | 1.10 |",
        "| Same | y | 1.10 |\n| Same | x | 1.1 |",
        "| Same | y | 1.10 |\n| Same | x | 1.1 |\n| Same | y | 1.16 |",
    ] {
        println!("{rows}");
        let ran = run(&with(&table(rows), "1.1\n", ""));
        ran.broken(&["Same"]);
        let covered = run(&with(&table(rows), "1.1\n", &test(&["Same"])));
        covered.broken(&["Same"]);
        if ran.lines().len() != covered.lines().len() + 1 {
            ran.fail("the rows and the missing test are two things, and it should say both");
        }
    }
}

#[test]
fn the_same_case_in_two_tables_or_two_files_is_reported() {
    let text = format!(
        "{}{}",
        table("| Same | x | 1.1 |"),
        table("| Same | x | 1.1 |")
    );
    run(&with(&text, "", "")).broken(&["Same"]);

    let repo = with(&table("| Same | x | 1.1 |"), "", "");
    // It reads the same once the markdown is gone, and a test couldn't tell which one it covers.
    repo.write("docs/more.md", &table("| `Same` | y | 1.10 |"));
    repo.run(&[
        "cases",
        "--pieces",
        "docs/building.md",
        "--table",
        "docs/cases.md",
        "--table",
        "docs/more.md",
        "--finished",
        "finished.txt",
        "--covers",
        "suite",
    ])
    .broken(&["Same"]);
}

#[test]
fn rows_that_are_left_out_are_not_the_same_case() {
    let text = format!(
        "{}\n| Case | Ready after |\n|---|---|\n| Same | Phase 2 |\n",
        table("| Same | x | 1.1 |\n| Same | in full | 1.2 later |\n| Same | y | Not planned |")
    );
    run(&with(&text, "", "")).ok();
}

// Tests that cover a case.

#[test]
fn a_finished_case_needs_a_test() {
    let rows = table("| Two people edit one row | x | 1.16 |\n| Another one | x | 1.10 |");
    run(&with(&rows, "1.16\n", "")).broken(&["Two people edit one row"]);
    run(&with(&rows, "1.16\n", &test(&["Two people edit one row"]))).ok();
    run(&with(&rows, "1.1\n", "")).ok();
}

#[test]
fn a_case_with_several_pieces_needs_a_test_once_all_are_finished() {
    let rows = table("| Needs both | x | 1.10, 11.2 |");
    run(&with(&rows, "1.10\n", "")).ok();
    run(&with(&rows, "11.2\n", "")).ok();
    run(&with(&rows, "11.2\n1.10\n", "")).broken(&["Needs both"]);
    run(&with(&rows, "11.2\n1.10\n", &test(&["Needs both"]))).ok();
}

#[test]
fn a_case_can_be_covered_before_its_piece_is_finished() {
    let rows = table("| Early | x | 1.16 |");
    run(&with(&rows, "", &test(&["Early"]))).ok();
}

/// A wrong number in the list would switch the check off for a piece without a sound.
#[test]
fn a_finished_piece_that_does_not_exist_is_reported() {
    let rows = table("| One | x | 1.1 |");
    run(&with(&rows, "2.4\n3.5\n", "")).broken(&["3.5"]);
}

#[test]
fn several_covers_lines_belong_to_the_test_below_them() {
    let rows = table("| One | x | 1.1 |\n| Two | x | 1.1 |\n| Three | x | 1.1 |");
    run(&with(&rows, "1.1\n", &test(&["One", "Two", "Three"]))).ok();
    run(&with(&rows, "1.1\n", &test(&["One", "Three"]))).broken(&["Two"]);
}

#[test]
fn every_kind_of_test_can_cover_a_case() {
    let rows = table("| One | x | 1.1 |");
    for suite in [
        "// covers: One\n#[test]\nfn a() {}\n",
        "// covers: One\n#[allow(unused)]\n#[test]\n#[should_panic]\nfn a() { panic!() }\n",
        "// covers: One\n#[tokio::test(flavor = \"multi_thread\")]\nasync fn a() {}\n",
        "mod tests {\n    mod deep {\n        // covers: One\n        #[test]\n        fn a() {}\n    }\n}\n",
        "proptest! {\n    // covers: One\n    #[test]\n    fn a(x in 0..9u8) {}\n}\n",
        "proptest! {\n    // covers: One\n    fn a(x in 0..9u8) {}\n}\n",
        "// covers: One\n/// Says why.\n/// And how.\n#[test]\nfn a() {}\n",
        "// covers: One\n#[r#test]\nfn a() {}\n",
        "#!/bin/sh /*\n// covers: One\n#[test]\nfn a() {}\n",
        "/// Says why.\n// covers: One\n#[test]\nfn a() {}\n",
        "// covers: One\n/** Says why. */\n#[test]\nfn a() {}\n",
        "// covers: One\n/** Says why,\n * and how. */\n/// And more.\n#[test]\nfn a() {}\n",
    ] {
        println!("{suite}");
        run(&with(&rows, "1.1\n", suite)).ok();
    }
}

#[test]
fn the_case_is_written_without_its_markdown() {
    let rows = table(
        "| `price > 10` when a price may be empty | x | 1.1 |\n\
         | **Bold** and *slanted* words | x | 1.1 |\n\
         | See [the design](design.md#part) first | x | 1.1 |\n\
         | `a * b * c` and `snake_case_name` stay | x | 1.1 |",
    );
    let plain = [
        "price > 10 when a price may be empty",
        "Bold and slanted words",
        "See the design first",
        "a * b * c and snake_case_name stay",
    ];
    run(&with(&rows, "1.1\n", &test(&plain))).ok();
    run(&with(&rows, "1.1\n", "")).broken(&plain);
}

/// These characters are marks only in the right place. Here they're a part of the case.
#[test]
fn what_only_looks_like_markdown_stays() {
    let rows = table(
        "| 2 * 3 * 4 is 24 | x | 1.1 |\n\
         | A * alone | x | 1.1 |\n\
         | An ` alone | x | 1.1 |\n\
         | `a[0]` and b[1] | x | 1.1 |\n\
         | [ ] not done yet | x | 1.1 |\n\
         | [a] and [b](c.md) | x | 1.1 |\n\
         | [open](c.md | x | 1.1 |\n\
         | C:\\dir | x | 1.1 |",
    );
    let plain = [
        "2 * 3 * 4 is 24",
        "A * alone",
        "An ` alone",
        "a[0] and b[1]",
        "[ ] not done yet",
        "[a] and b",
        "[open](c.md",
        "C:\\dir",
    ];
    run(&with(&rows, "1.1\n", &test(&plain))).ok();
}

#[test]
fn marks_inside_marks_go_too() {
    let rows = table(
        "| **Bold with *slanted* and `code`** | x | 1.1 |\n\
         | [a `linked` word](x.md) here | x | 1.1 |\n\
         | **`*` in bold** | x | 1.1 |\n\
         | ``a`b`` | x | 1.1 |",
    );
    let plain = [
        "Bold with slanted and code",
        "a linked word here",
        "* in bold",
        "a`b",
    ];
    run(&with(&rows, "1.1\n", &test(&plain))).ok();
}

/// Code ends with as many marks as it began with, and slanted words too. Two marks in the middle
/// end neither.
#[test]
fn marks_of_another_length_inside_marks_stay() {
    let rows = table("| `a``b` | x | 1.1 |\n| *a**b* | x | 1.1 |");
    let plain = ["a``b", "a**b"];
    run(&with(&rows, "1.1\n", &test(&plain))).ok();
    run(&with(&rows, "1.1\n", "")).broken(&plain);
}

#[test]
fn a_covers_line_has_to_be_exactly_the_case() {
    let rows = table("| Two `people` edit | x | 1.1 |");
    for wrong in [
        "Two `people` edit",
        "two people edit",
        "Two people",
        "Two people edit.",
    ] {
        println!("covers: {wrong}");
        let ran = run(&with(&rows, "1.1\n", &test(&[wrong])));
        // The line names no case, and the case has no test.
        if ran.code != 1 || ran.lines().len() != 2 {
            ran.fail("both the covers line and the case should be reported");
        }
        if !ran.text.contains("suite/deep/a.rs") {
            ran.fail("it should say which file the covers line is in");
        }
    }
}

#[test]
fn a_covers_line_that_names_no_case_is_reported() {
    let rows = table("| One | x | 1.1 |\n| Far away | x | 1.2 later |");
    for name in ["Long gone", "Far away", "Case", ""] {
        println!("covers: {name}");
        run(&with(&rows, "", &test(&[name]))).broken(&["suite/deep/a.rs"]);
    }
}

#[test]
fn a_covers_line_without_a_test_right_under_it_is_reported() {
    let rows = table("| One | x | 1.1 |");
    for suite in [
        "// covers: One\n",
        "// covers: One\nfn no_test() {}\n",
        "// covers: One\n#[allow(unused)]\nfn no_test() {}\n",
        "// covers: One\n\n#[test]\nfn a() {}\n",
        "// covers: One\nfn no_test() {}\n\n#[test]\nfn a() {}\n",
        "// covers: One\n// #[test]\n// fn a() {}\n",
        "// covers: One\n// Says why.\n#[test]\nfn a() {}\n",
        "// covers: One\n//// Says why.\n#[test]\nfn a() {}\n",
        "// covers: One\n/* Says why. */\n#[test]\nfn a() {}\n",
        "// covers: One\n\n/// Says why.\n#[test]\nfn a() {}\n",
        "// covers: One\n/// Says why.\n\n#[test]\nfn a() {}\n",
        "#[test]\n// covers: One\nfn a() {}\n",
        "#[test]\nfn a() {\n    // covers: One\n}\n",
        // Nobody knows whether these tests exist.
        "macro_rules! m {\n    ($n:ident) => {\n        // covers: One\n        #[test]\n        fn $n() {}\n    };\n}\n",
        "macro_rules! m {\n    ($n:ident) => {\n        // covers: One\n        #[test]\n        fn [<$n _works>]() {}\n    };\n}\nm!(a);\n",
        "macro_rules! m {\n    () => {\n        // covers: One\n        #[test]\n        fn a() {}\n    };\n}\nm!();\n",
    ] {
        println!("{suite}");
        // Not finished, so the line itself is the only thing that's wrong.
        run(&with(&rows, "", suite)).broken(&["suite/deep/a.rs"]);
        let ran = run(&with(&rows, "1.1\n", suite));
        if ran.code != 1 {
            ran.fail("nothing covers the case, so this should give 1");
        }
    }
}

#[test]
fn a_covers_line_can_stand_right_after_the_attributes_of_the_file() {
    let rows = table("| One | x | 1.1 |");
    let suite = "#![allow(dead_code)]\n// covers: One\n#[test]\nfn a() {}\n";
    run(&with(&rows, "1.1\n", suite)).ok();
}

/// A test that never runs proves nothing.
#[test]
fn an_ignored_test_covers_nothing() {
    let rows = table("| One | x | 1.1 |");
    for suite in [
        "// covers: One\n#[test]\n#[ignore]\nfn a() {}\n",
        "// covers: One\n#[ignore = \"slow\"]\n#[test]\nfn a() {}\n",
        "// covers: One\n#[test]\n#[r#ignore]\nfn a() {}\n",
    ] {
        println!("{suite}");
        let ran = run(&with(&rows, "1.1\n", suite));
        if ran.code != 1 || !ran.text.contains("One") {
            ran.fail("the case should be reported, with code 1");
        }
    }
}

#[test]
fn text_that_only_looks_like_a_covers_line_covers_nothing() {
    let rows = table("| One | x | 1.1 |");
    for suite in [
        "const TEXT: &str = \"\n// covers: One\n#[test]\nfn a() {}\n\";\n",
        "const TEXT: &str = r#\"\n// covers: One\n#[test]\nfn a() {}\n\"#;\n",
        "/*\n// covers: One\n#[test]\nfn a() {}\n*/\n",
        "#[test]\nfn a() {} // covers: One\n#[test]\nfn b() {}\n",
    ] {
        println!("{suite}");
        let ran = run(&with(&rows, "1.1\n", suite));
        if ran.code != 1 || !ran.text.contains("One") {
            ran.fail("the case should be reported, with code 1");
        }
    }
}

#[test]
fn only_rust_files_in_the_given_folders_count() {
    let rows = table("| One | x | 1.1 |");
    let repo = with(&rows, "1.1\n", "");
    repo.write("suite/notes.md", &test(&["One"]));
    repo.write("elsewhere/a.rs", &test(&["One", "Long gone"]));
    run(&repo).broken(&["One"]);
    let start = [
        "cases",
        "--pieces",
        "docs/building.md",
        "--table",
        "docs/cases.md",
        "--finished",
        "finished.txt",
    ];
    repo.write("elsewhere/a.rs", &test(&["One"]));
    for covers in [
        &["--covers", "suite", "elsewhere"][..],
        &["--covers", "suite", "--covers", "elsewhere"][..],
        &["--covers", "elsewhere", "--covers", "suite"][..],
    ] {
        repo.run(&[&start[..], covers].concat()).ok();
    }
}

#[test]
fn everything_wrong_is_reported_at_once_and_sorted() {
    let rows = "| Zebra has no test | x | 1.1 |\n\
                | Ant has no test | x | 1.1 |\n\
                | Mouse has no piece | x | |\n\
                | Bee has a wrong piece | x | 3.5 |\n\
                | Twice | x | 1.10 |\n\
                | Twice | x | 1.10 |";
    run(&with(&table(rows), "1.1\n", &test(&["Long gone"]))).broken(&[
        "Zebra has no test",
        "Ant has no test",
        "Mouse has no piece",
        "Bee has a wrong piece",
        "Twice",
        "Long gone",
    ]);
}

/// Rows as they are in the real documents.
#[test]
fn real_rows_are_understood() {
    let text = "\
Every row here becomes at least one test. \"Piece\" is the part of [building.md](building.md) that builds it.

| Use case | What it leans on | Ready after |
|---|---|---|
| Knowledge graph | Relationships, rules, plugins | Phase 12 trial |
| Apps that keep a part of the database on the device | Sync of a chosen part | 2.0 later |

## Writing

| Case | What Lotaki does | Piece |
|---|---|---|
| Two people edit one row | The second block runs again on the new data | 1.16 |
| `not (site == \"A\")` in DQL, for rows without a site | Keeps them | 2.4 |
| A bare word in `set` that could be text or a column | An error that names both | 2.4 |
| Keeping data in one country | Tenants pinned to a place | 2.0 later |

| fabriq | Lotaki | | Piece |
|---|---|---|---|
| Create, update, upsert, delete, patch | Same, and any mix in one block of code | Better | 1.10 |
| Cypher itself | Not planned. It could be a plugin | Dropped | Not planned |
";
    let suite = test(&[
        "not (site == \"A\") in DQL, for rows without a site",
        "A bare word in set that could be text or a column",
    ]);
    let repo = with(text, "1.1\n2.4\n", &suite);
    run(&repo).ok();
    // Most repositories have settings. They change nothing here.
    repo.write("rules.conf", "licence MIT\n");
    run(&repo).ok();
    run(&with(text, "1.1\n1.10\n2.4\n", &suite)).broken(&["Create, update, upsert, delete, patch"]);
}

// How it's called.

#[test]
fn a_missing_file_or_folder_is_an_error() {
    for path in ["docs/building.md", "docs/cases.md", "finished.txt"] {
        println!("missing: {path}");
        let repo = with(&table("| One | x | 1.1 |"), "", "");
        repo.remove(path);
        run(&repo).wrong();
    }
    let repo = with(&table("| One | x | 1.1 |"), "", "");
    repo.rename("suite", "other");
    run(&repo).wrong();
}

/// Whether it covers a case or stands next to one that does.
#[test]
fn a_test_without_an_end_is_an_error() {
    let rows = table("| One | x | 1.1 |");
    let covered = test(&["One"]);
    run(&with(&rows, "1.1\n", &covered)).ok();
    let open = covered.replace(" {}", "");
    run(&with(&rows, "1.1\n", &open)).wrong();
    for end in [
        "#[test]\nfn adds()\n",
        "#[test] fn adds()",
        "#[test] fn adds",
    ] {
        println!("{end}");
        let next = format!("{covered}\n{end}");
        run(&with(&rows, "1.1\n", &next)).wrong();
    }
}

#[test]
fn a_link_to_a_folder_of_tests_is_an_error() {
    let repo = with(&table("| One | x | 1.1 |"), "1.1\n", &test(&["One"]));
    repo.write("elsewhere/b.rs", "// covers: Long gone\n");
    repo.link("../elsewhere", "suite/linked");
    run(&repo).wrong();
}

/// The same for the folder itself, and for one above it.
#[test]
fn a_folder_of_tests_that_is_a_link_is_an_error() {
    let repo = with(&table("| One | x | 1.1 |"), "", &test(&["One"]));
    repo.link("suite", "linked");
    for covers in ["linked", "linked/deep"] {
        println!("{covers}");
        repo.run(&[
            "cases",
            "--pieces",
            "docs/building.md",
            "--table",
            "docs/cases.md",
            "--finished",
            "finished.txt",
            "--covers",
            covers,
        ])
        .wrong();
    }
}

#[test]
fn a_link_to_a_file_of_tests_is_an_error() {
    let repo = with(&table("| One | x | 1.1 |"), "", "");
    repo.write("elsewhere/b.rs", &test(&["One"]));
    for target in ["../elsewhere/b.rs", "deep/a.rs", "../nowhere.rs"] {
        println!("target: {target}");
        repo.link(target, "suite/linked.rs");
        run(&repo).wrong();
    }
    // Without its target nobody knows what this one was, so it could be a folder of tests.
    repo.remove("suite/linked.rs");
    run(&repo).ok();
    repo.link("../nowhere", "suite/linked");
    run(&repo).wrong();
}

#[test]
fn a_link_to_another_kind_of_file_is_passed_over() {
    let repo = with(&table("| One | x | 1.1 |"), "", "");
    repo.write("elsewhere/notes.md", "// covers: Long gone\n");
    repo.link("../elsewhere/notes.md", "suite/notes.md");
    run(&repo).ok();
}

#[test]
fn something_unreadable_among_the_tests_is_an_error() {
    let repo = with(&table("| One | x | 1.1 |"), "1.1\n", &test(&["One"]));
    repo.write("suite/closed/b.rs", "// covers: Long gone\n");
    for path in [
        "suite/closed/b.rs",
        "suite/closed",
        "docs/cases.md",
        "docs/building.md",
        "finished.txt",
    ] {
        println!("unreadable: {path}");
        repo.while_unreadable(path, || run(&repo)).wrong();
    }
}

/// The folder itself can be read, but not the ones above it, so nobody can say how its name is
/// spelled or whether one of them is a link.
#[test]
fn an_unreadable_folder_on_the_way_to_the_tests_is_an_error() {
    let repo = with(&table("| One | x | 1.1 |"), "1.1\n", "");
    repo.write("suite/deep/er/b.rs", &test(&["One"]));
    let run = || {
        repo.run(&[
            "cases",
            "--pieces",
            "docs/building.md",
            "--table",
            "docs/cases.md",
            "--finished",
            "finished.txt",
            "--covers",
            "suite/deep/er",
        ])
    };
    run().ok();
    for path in ["suite", "suite/deep", "suite/deep/er"] {
        // With 0o311 you can go through it, but you can't see what's in it.
        for mode in [0o000, 0o311] {
            println!("{path} with {mode:o}");
            repo.while_mode(path, mode, run).wrong();
        }
    }
}

/// You can see the names in such a folder, but you can't open anything in it.
#[test]
fn a_folder_that_only_shows_its_names_is_an_error() {
    let repo = with(&table("| One | x | 1.1 |"), "1.1\n", &test(&["One"]));
    run(&repo).ok();
    let folder = repo.dir().join("suite/deep");
    let set = |mode| std::fs::set_permissions(&folder, PermissionsExt::from_mode(mode)).unwrap();
    set(0o444);
    let refused = std::fs::File::open(folder.join("a.rs")).is_err();
    let ran = run(&repo);
    set(0o755);
    assert!(
        refused,
        "this user can read everything, so the test shows nothing"
    );
    ran.wrong();
}

#[test]
fn a_file_among_the_tests_that_makes_no_sense_is_an_error() {
    let repo = with(
        &table("| One | x | 1.1 |"),
        "",
        "fn open() {\n// covers: One\n",
    );
    run(&repo).wrong();
    repo.write_bytes("suite/deep/a.rs", b"// \xff\n");
    run(&repo).wrong();
    repo.link("nowhere.rs", "suite/deep/a.rs");
    run(&repo).wrong();
}

/// The disk of a Mac refuses such a name, and then there's nothing to find.
#[test]
fn a_name_among_the_tests_that_is_not_text_is_an_error() {
    let repo = with(&table("| One | x | 1.1 |"), "", "");
    let name = std::ffi::OsStr::from_bytes(b"\xff.rs");
    match std::fs::write(
        repo.dir().join("suite").join(name),
        "// covers: Long gone\n",
    ) {
        Ok(()) => run(&repo).wrong(),
        Err(why) => assert_eq!(why.raw_os_error(), Some(92), "a Mac says EILSEQ: {why}"),
    }
}

#[test]
fn a_folder_of_tests_can_end_with_a_slash_and_can_not_be_a_file() {
    let repo = with(&table("| One | x | 1.1 |"), "1.1\n", &test(&["One"]));
    let start = [
        "cases",
        "--pieces",
        "docs/building.md",
        "--table",
        "docs/cases.md",
        "--finished",
        "finished.txt",
        "--covers",
    ];
    repo.run(&[&start[..], &["suite/"]].concat()).ok();
    repo.run(&[&start[..], &["suite/deep/a.rs"]].concat())
        .wrong();
}

#[test]
fn empty_lines_in_the_list_of_finished_pieces_are_fine() {
    let repo = with(&table("| One | x | 1.1 |"), "\n  1.1\n\n", "");
    run(&repo).broken(&["One"]);
}

/// It can do without `rules.conf`. One that's there has to be readable and right.
#[test]
fn settings_that_are_wrong_are_an_error() {
    let repo = with(&table("| One | x | 1.1 |"), "1.1\n", &test(&["One"]));
    run(&repo).ok();
    let puts: [fn(&Repo); 8] = [
        |repo| repo.write("rules.conf", "colour blue\n"),
        |repo| repo.write("rules.conf", "outside studio/\n"),
        |repo| repo.write("rules.conf", "licence\n"),
        |repo| repo.write("rules.conf", "path_dependency a vendor/a\n"),
        |repo| repo.write_bytes("rules.conf", b"# \xff\xfe\n"),
        // These are all there, and nobody can read them.
        |repo| repo.link("gone", "rules.conf"),
        |repo| repo.link("rules.conf", "rules.conf"),
        |repo| std::fs::create_dir(repo.dir().join("rules.conf")).unwrap(),
    ];
    for (number, put) in puts.iter().enumerate() {
        println!("put {number}");
        put(&repo);
        run(&repo).wrong();
        if number + 1 < puts.len() {
            repo.remove("rules.conf");
        }
    }
    std::fs::remove_dir(repo.dir().join("rules.conf")).unwrap();
    repo.write("rules.conf", "licence MIT\n");
    run(&repo).ok();
    repo.while_unreadable("rules.conf", || run(&repo).wrong());
}

#[test]
fn a_wrong_command_line_is_an_error() {
    let repo = with(&table("| One | x | 1.1 |"), "", "");
    let pieces = ["--pieces", "docs/building.md"];
    let tables = ["--table", "docs/cases.md"];
    let finished = ["--finished", "finished.txt"];
    let covers = ["--covers", "suite"];
    repo.run(&[&["cases"][..], &covers, &finished, &tables, &pieces].concat())
        .ok();
    let calls: [&[&[&str]]; 12] = [
        &[],
        &[&tables, &finished, &covers],
        &[&pieces, &finished, &covers],
        &[&pieces, &tables, &covers],
        &[&pieces, &tables, &finished],
        &[&pieces, &["--table"], &finished, &covers],
        &[&pieces, &tables, &finished, &["--covers"]],
        &[&["--pieces"], &tables, &finished, &covers],
        &[&["extra"], &pieces, &tables, &finished, &covers],
        &[&pieces, &tables, &finished, &covers, &["--fast"]],
        &[&pieces, &pieces, &tables, &finished, &covers],
        &[&pieces, &tables, &finished, &finished, &covers],
    ];
    for call in calls {
        repo.run(&[&["cases"][..], &call.concat()].concat()).wrong();
    }
}
