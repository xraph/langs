//! `path_dependency <name> <folder> <licence>` in `rules.conf`: an outside crate that comes from a
//! folder in the repository or next to it.

mod common;

use common::{Ran, Repo, TESTS, mentions};

const MIT: &str = "license = \"MIT\"";

/// How a crate in `crates/` names the crate in `vendor/patched`.
const PATCHED: &str = "patched = { path = \"../../vendor/patched\" }";
const APPROVED: &str = "path_dependency patched vendor/patched MIT\n";

/// A workspace whose crate `app` has these lines. Nothing in `vendor` belongs to the workspace,
/// and `vendor/patched` is there to use.
fn app_has(toml: &str) -> Repo {
    let repo = Repo::workspace("");
    repo.write(
        "Cargo.toml",
        "[workspace]\nresolver = \"3\"\nmembers = [\"crates/*\"]\nexclude = [\"vendor\"]\n",
    );
    repo.member("app", toml);
    repo.package("vendor/patched", "patched", "0.1.0", MIT, "");
    repo
}

/// `rules dependencies` with these lines, and with MIT as the only fine licence.
fn with(repo: &Repo, lines: &str) -> Ran {
    println!("{lines}");
    repo.write("rules.conf", &format!("licence MIT\n{lines}"));
    repo.lock();
    repo.run(&["dependencies"])
}

/// Every line is needed. Without one of them, exactly this crate is reported.
#[track_caller]
fn needs(repo: &Repo, lines: &[(&str, &str)]) {
    let all = |without: usize| -> String {
        let others = lines.iter().enumerate().filter(|(at, _)| *at != without);
        others.map(|(_, (_, line))| format!("{line}\n")).collect()
    };
    with(repo, &all(lines.len())).ok();
    for (at, (name, _)) in lines.iter().enumerate() {
        with(repo, &all(at)).broken(&[name]);
    }
}

// Which crates need a line.

#[test]
fn it_needs_a_line_however_it_is_used() {
    for toml in [
        format!("[dependencies]\n{PATCHED}"),
        format!("[dev-dependencies]\n{PATCHED}"),
        format!("[build-dependencies]\n{PATCHED}"),
        format!("[target.'cfg(windows)'.dependencies]\n{PATCHED}"),
        format!("[target.wasm32-unknown-unknown.build-dependencies]\n{PATCHED}"),
        "[dependencies]\npatched = { path = \"../../vendor/patched\", optional = true }".into(),
        // It's approved under its own name.
        "[dependencies]\nfriend = { path = \"../../vendor/patched\", package = \"patched\" }"
            .into(),
        // The folder is the same, whatever way leads to it.
        "[dependencies]\npatched = { path = \"../../../repo/vendor/../vendor/patched\" }".into(),
    ] {
        println!("{toml}");
        needs(&app_has(&toml), &[("patched", APPROVED.trim())]);
    }
}

/// `near` uses one crate from a folder and one from crates.io. Nobody in the workspace does.
#[test]
fn what_it_uses_itself_needs_lines_too() {
    let repo = app_has("[dependencies]\nnear = { path = \"../../../outside/near\" }");
    repo.outside(
        "near",
        MIT,
        "[dependencies]\nfar = { path = \"../deep/far\" }\n\
         [target.'cfg(windows)'.build-dependencies]\nstranger = \"0.1\"",
    );
    repo.package("../outside/deep/far", "far", "0.1.0", MIT, "");
    repo.published("stranger", "0.1.0", MIT, "");
    needs(
        &repo,
        &[
            ("near", "path_dependency near ../outside/near MIT"),
            ("far", "path_dependency far ../outside/deep/far MIT"),
            ("stranger", "dependency stranger MIT"),
        ],
    );
}

/// This is what a crate from the repository next door looks like: it takes its version and its
/// licence from its own workspace, and it uses another crate from there.
#[test]
fn a_crate_from_the_workspace_next_door_is_fine() {
    let repo = app_has("[dependencies]\nquery = { path = \"../../../lang/crates/query\" }");
    repo.write(
        "../lang/Cargo.toml",
        "[workspace]\nresolver = \"3\"\nmembers = [\"crates/*\"]\n\
         [workspace.package]\nversion = \"0.3.0\"\nedition = \"2024\"\nlicense = \"MIT\"\n\
         [workspace.dependencies]\nterms = { path = \"crates/terms\" }\n",
    );
    let shared = "version.workspace = true\nedition.workspace = true\nlicense.workspace = true\n";
    for (name, uses) in [
        ("query", "[dependencies]\nterms.workspace = true\n"),
        ("terms", ""),
    ] {
        let folder = format!("../lang/crates/{name}");
        let toml = format!("[package]\nname = \"{name}\"\n{shared}{uses}");
        repo.write(&format!("{folder}/Cargo.toml"), &toml);
        repo.write(&format!("{folder}/src/lib.rs"), "");
    }
    needs(
        &repo,
        &[
            ("query", "path_dependency query ../lang/crates/query MIT"),
            ("terms", "path_dependency terms ../lang/crates/terms MIT"),
        ],
    );
}

/// Cargo takes a crate from a folder under the workspace into it, unless it's told not to. Then
/// it's one of ours, and the line would leave its tests out.
#[test]
fn one_that_is_in_the_workspace_needs_no_line_and_may_have_none() {
    let repo = app_has(&format!("[dependencies]\n{PATCHED}"));
    repo.write(
        "Cargo.toml",
        "[workspace]\nresolver = \"3\"\nmembers = [\"crates/*\"]\n",
    );
    with(&repo, "").ok();
    in_the_workspace(&with(&repo, APPROVED), "vendor/patched");
    in_the_workspace(
        &with(&repo, "path_dependency app crates/app MIT\n"),
        "crates/app",
    );
    // Once it's told, all is well.
    repo.write(
        "Cargo.toml",
        "[workspace]\nresolver = \"3\"\nmembers = [\"crates/*\"]\nexclude = [\"vendor/patched\"]\n",
    );
    with(&repo, APPROVED).ok();
}

/// One line names the folder and says where it belongs. Nothing says that the crate isn't used,
/// because that would send you the wrong way.
#[track_caller]
fn in_the_workspace(ran: &Ran, folder: &str) {
    let lines = ran.lines();
    let helps = |line: &&str| mentions(line, folder) && line.contains("exclude");
    if ran.code != 1 || !lines.iter().any(helps) {
        ran.fail(&format!(
            "it should say that `{folder}` belongs under `exclude`, with code 1"
        ));
    }
    if ran.text.contains("used") {
        ran.fail("the crate is used, so nothing should say that it isn't");
    }
}

/// The crate is somewhere below the folder of the line, and used or not.
#[test]
fn a_folder_with_a_crate_of_the_workspace_in_it_is_reported() {
    let repo = app_has(&format!("[dependencies]\n{PATCHED}"));
    let members = |members: &str| {
        let text = format!("[workspace]\nresolver = \"3\"\nmembers = [{members}]\n");
        repo.write("Cargo.toml", &text);
    };
    members("\"crates/*\"");
    for folder in ["vendor", "crates"] {
        let line = format!("path_dependency patched {folder} MIT\n");
        in_the_workspace(&with(&repo, &line), folder);
    }
    repo.package("vendor/deep/er/other", "other", "0.1.0", MIT, "");
    members("\"crates/*\", \"vendor/deep/er/other\"");
    for folder in ["vendor/deep", "vendor/deep/er/other"] {
        let line = format!("path_dependency other {folder} MIT\n");
        in_the_workspace(&with(&repo, &line), folder);
    }
    // The names only begin the same, so this one is no more than a line that nobody needs.
    let ran = with(&repo, "path_dependency other vendor/dee MIT\n");
    ran.broken(&["other"]);
    if ran.text.contains("exclude") {
        ran.fail("no crate is in `vendor/dee`");
    }
}

/// Cargo builds it as one of ours. It's in the wrong place, and it is used.
#[test]
fn one_of_ours_next_to_the_repository_is_not_called_unused() {
    let repo = app_has("[dependencies]\nnear = { path = \"../../../near\" }");
    repo.write(
        "Cargo.toml",
        "[workspace]\nresolver = \"3\"\nmembers = [\"crates/*\", \"../near\"]\n",
    );
    let more = format!("workspace = \"../repo\"\n{MIT}");
    repo.package("../near", "near", "0.1.0", &more, "");
    let ran = with(&repo, "path_dependency near ../near MIT\n");
    if ran.code == 2 || ran.text.contains("used") {
        ran.fail("the crate is used, so nothing should say that it isn't");
    }
    // One that nobody uses is still reported.
    with(&repo, "path_dependency other ../other MIT\n").broken(&["other"]);
}

// Which line is about which crate.

/// Two crates called `twin`, and each kind of line approves only its own.
#[test]
fn one_from_a_folder_and_one_from_crates_io_can_have_the_same_name() {
    let repo = app_has(
        "[dependencies]\ntwin = \"0.1\"\n\
         other = { path = \"../../vendor/twin\", package = \"twin\" }",
    );
    repo.published("twin", "0.1.0", MIT, "");
    repo.package("vendor/twin", "twin", "0.1.0", MIT, "");
    needs(
        &repo,
        &[
            ("twin", "dependency twin MIT"),
            ("twin", "path_dependency twin vendor/twin MIT"),
        ],
    );
}

#[test]
fn two_folders_with_the_same_crate_need_two_lines() {
    let repo = app_has(
        "[dependencies]\ntwin = { path = \"../../vendor/twin\" }\n\
         other = { path = \"../../../outside/twin\", package = \"twin\" }",
    );
    repo.package("vendor/twin", "twin", "0.2.0", MIT, "");
    repo.outside("twin", MIT, "");
    needs(
        &repo,
        &[
            ("twin", "path_dependency twin vendor/twin MIT"),
            ("twin", "path_dependency twin ../outside/twin MIT"),
        ],
    );
}

/// One kind of line doesn't stand in for the other, whichever way round.
#[test]
fn a_line_is_only_for_crates_from_its_own_place() {
    let folder = app_has(&format!("[dependencies]\n{PATCHED}"));
    with(&folder, "dependency patched MIT\n").broken(&["patched"]);
    // The folder in the line is there, and the crate in it is the same. It's just not used.
    let published = app_has("[dependencies]\npatched = \"0.1\"");
    published.published("patched", "0.1.0", MIT, "");
    with(&published, APPROVED).broken(&["patched"]);
    with(&published, "dependency patched MIT\n").ok();
}

/// The real answer of cargo, with another place for the crate. Its folder is still the approved one.
#[test]
fn one_from_git_or_from_another_registry_is_never_fine() {
    let repo = app_has(&format!("[dependencies]\n{PATCHED}"));
    with(&repo, APPROVED).ok();
    let answer = repo.metadata();
    // `app` has a part with its name too.
    let package = "{\"name\":\"patched\",\"version\"";
    let (before, after) = answer.split_once(package).unwrap();
    assert!(after.contains("\"source\":null"), "{after}");
    repo.false_cargo(&answer, 0);
    repo.with_false_programs(&["dependencies"]).ok();
    for source in [
        "git+file:///work/patched?branch=main#0123456789012345678901234567890123456789",
        "registry+https://example.invalid/index",
        "registry+https://github.com/rust-lang/crates.io-index",
    ] {
        println!("from {source:?}");
        let after = after.replacen("\"source\":null", &format!("\"source\":\"{source}\""), 1);
        repo.false_cargo(&format!("{before}{package}{after}"), 0);
        repo.with_false_programs(&["dependencies"])
            .broken(&["patched"]);
    }
}

#[test]
fn the_line_has_the_name_and_the_folder_of_the_crate() {
    let repo = app_has(&format!("[dependencies]\n{PATCHED}"));
    for folder in [
        "vendor/patched2",
        "vendor/deep/patched",
        "../vendor/patched",
    ] {
        repo.package(folder, "patched", "0.1.0", MIT, "");
    }
    for folder in [
        "vendor",
        "patched",
        "vendor/patched2",
        "vendor/deep/patched",
        "../vendor/patched",
        "vendor/patched/src",
        "vendor/gone",
        // It's the same folder only as long as the repository is called `repo`.
        "../repo/vendor/patched",
    ] {
        let line = format!("path_dependency patched {folder} MIT\n");
        with(&repo, &line).broken(&["patched"]);
        // Beside the right one it's a line that nobody needs.
        with(&repo, &format!("{APPROVED}{line}")).broken(&["patched"]);
    }
    with(&repo, "path_dependency friend vendor/patched MIT\n").broken(&["patched", "friend"]);
}

#[test]
fn a_line_that_is_not_used_any_more_is_reported() {
    let repo = app_has("");
    with(&repo, "").ok();
    with(&repo, APPROVED).broken(&["patched"]);
    std::fs::remove_dir_all(repo.dir().join("vendor")).unwrap();
    with(&repo, APPROVED).broken(&["patched"]);
}

// Real folders.

/// Cargo gives the way it was told, with the link in it. Neither that way nor the real one is an
/// exact folder without links.
#[test]
fn a_link_on_the_way_is_refused_wherever_it_is() {
    // What the crate uses, the link and what it leads to, and the real folder.
    for (folder, link, target, real) in [
        ("vendor/patched", "vendor/patched", "real", "vendor/real"),
        ("vendor/a/patched", "vendor/a", "b", "vendor/b/patched"),
        (
            "vendor/a/patched",
            "vendor/a",
            "../../next",
            "../next/patched",
        ),
        ("../next/patched", "../next", "far", "../far/patched"),
        ("../next/patched", "../next/patched", "../far", "../far"),
        (
            "../next/patched",
            "../next",
            "repo/vendor",
            "vendor/patched",
        ),
    ] {
        println!("{folder} with a link {link} to {target}");
        let repo = app_has(&format!(
            "[dependencies]\npatched = {{ path = \"../../{folder}\" }}"
        ));
        std::fs::remove_dir_all(repo.dir().join("vendor")).unwrap();
        repo.write("vendor/a.txt", "");
        repo.package(real, "patched", "0.1.0", MIT, "");
        repo.link(target, link);
        for named in [folder, real] {
            with(&repo, &format!("path_dependency patched {named} MIT\n")).broken(&["patched"]);
        }
        // The same crate without the link is fine.
        let toml = format!("[dependencies]\npatched = {{ path = \"../../{real}\" }}");
        repo.member("app", &toml);
        with(&repo, &format!("path_dependency patched {real} MIT\n")).ok();
    }
}

/// Whoever changes the file behind the link would change the crate, in a folder without a line.
#[test]
fn a_link_in_the_place_of_its_cargo_toml_is_refused() {
    let repo = app_has(&format!(
        "[dependencies]\n{PATCHED}\nsibling = {{ path = \"../../../outside/sibling\" }}"
    ));
    repo.outside("sibling", MIT, "");
    let lines = format!("{APPROVED}path_dependency sibling ../outside/sibling MIT\n");
    with(&repo, &lines).ok();
    for (name, folder) in [
        ("patched", "vendor/patched"),
        ("sibling", "../outside/sibling"),
    ] {
        let (file, moved) = (
            format!("{folder}/Cargo.toml"),
            format!("{folder}/real.toml"),
        );
        repo.rename(&file, &moved);
        repo.link("real.toml", &file);
        with(&repo, &lines).broken(&[name]);
        repo.remove(&file);
        repo.rename(&moved, &file);
        with(&repo, &lines).ok();
    }
}

// Licences.

#[test]
fn one_without_a_licence_is_never_fine() {
    let repo = app_has(&format!(
        "[dependencies]\n{PATCHED}\nsibling = {{ path = \"../../../outside/sibling\" }}"
    ));
    let lines = format!("{APPROVED}path_dependency sibling ../outside/sibling MIT\n");
    repo.outside("sibling", MIT, "");
    with(&repo, &lines).ok();
    for licence in ["", "license-file = \"LICENSE\"", "license = \"\""] {
        println!("{licence}");
        repo.outside("sibling", licence, "");
        repo.write("../outside/sibling/LICENSE", "MIT\n");
        with(&repo, &lines).broken(&["sibling"]);
        repo.package("vendor/patched", "patched", "0.1.0", licence, "");
        repo.write("vendor/patched/LICENSE", "MIT\n");
        with(&repo, &lines).broken(&["sibling", "patched"]);
        repo.package("vendor/patched", "patched", "0.1.0", MIT, "");
    }
}

#[test]
fn the_licence_is_the_approved_one_and_some_choice_of_it_is_fine() {
    let repo = app_has(&format!("[dependencies]\n{PATCHED}"));
    let has = |licence: &str| {
        let licence = format!("license = \"{licence}\"");
        repo.package("vendor/patched", "patched", "0.1.0", &licence, "");
    };
    let line = |licence: &str| format!("path_dependency patched vendor/patched {licence}\n");
    for (licence, fine) in [
        ("MIT", true),
        ("MIT OR GPL-3.0", true),
        ("GPL-3.0/MIT", true),
        ("(MIT AND MIT) OR GPL-3.0", true),
        ("GPL-3.0", false),
        ("MIT AND GPL-3.0", false),
        ("MIT WITH LLVM-exception", false),
    ] {
        has(licence);
        let ran = with(&repo, &line(licence));
        if fine {
            ran.ok();
        } else {
            ran.broken(&["patched"]);
        }
    }
    // It changed since somebody approved it, and all of these would be fine.
    for (now, approved) in [
        ("MIT OR GPL-3.0", "MIT"),
        ("MIT", "MIT OR GPL-3.0"),
        ("MIT OR GPL-3.0", "GPL-3.0 OR MIT"),
        ("(MIT)", "MIT"),
    ] {
        has(now);
        with(&repo, &line(approved)).broken(&["patched"]);
        with(&repo, &line(now)).ok();
    }
}

// No way back.

/// `low` may not use `high`, and through a crate from a folder it would.
#[test]
fn none_may_use_a_crate_of_the_workspace() {
    let high = "high = { path = \"../../repo/crates/high\" }";
    let windows = "[target.'cfg(windows)'.dependencies]";
    for part in ["[dependencies]", "[build-dependencies]", windows] {
        println!("{part}");
        let uses_high = format!("{part}\n{high}");
        let repo = app_has("");
        repo.member(
            "low",
            "[dependencies]\nnear = { path = \"../../../outside/near\" }",
        );
        repo.member("high", "");
        let refused = |lines: &str, named: &str| {
            let ran = with(&repo, lines);
            if ran.code != 1 || !ran.lines().iter().any(|line| mentions(line, named)) {
                ran.fail(&format!("`{named}` uses `high`, which is in the workspace"));
            }
        };
        let line = "path_dependency near ../outside/near MIT\n";
        repo.outside("near", MIT, &uses_high);
        refused(line, "near");
        repo.outside("near", MIT, "");
        with(&repo, line).ok();
        // Nobody in the workspace names `far`.
        let lines = format!("{line}path_dependency far ../outside/far MIT\n");
        repo.outside(
            "near",
            MIT,
            &format!("{part}\nfar = {{ path = \"../far\" }}"),
        );
        repo.outside("far", MIT, &uses_high);
        refused(&lines, "far");
        repo.outside("far", MIT, "");
        with(&repo, &lines).ok();
    }
}

/// Cargo builds `high` for neither of these, so nothing of it gets into `low`.
#[test]
fn one_may_name_a_crate_of_the_workspace_that_is_not_built_for_it() {
    let repo = app_has("");
    let low = |more: &str| {
        let near = "path = \"../../../outside/near\"";
        let toml = format!("[dependencies]\nnear = {{ {near}{more} }}");
        repo.member("low", &toml);
    };
    low("");
    repo.member("high", "");
    let line = "path_dependency near ../outside/near MIT\n";
    let high = "path = \"../../repo/crates/high\"";
    for toml in [
        format!("[dev-dependencies]\nhigh = {{ {high} }}"),
        format!("[target.'cfg(unix)'.dev-dependencies]\nhigh = {{ {high} }}"),
        format!("[dependencies]\nhigh = {{ {high}, optional = true }}"),
    ] {
        println!("{toml}");
        repo.outside("near", MIT, &toml);
        with(&repo, line).ok();
    }
    // Now `low` switches on the optional one.
    low(", features = [\"high\"]");
    let ran = with(&repo, line);
    if ran.code != 1 || !ran.lines().iter().any(|line| mentions(line, "near")) {
        ran.fail("`near` uses `high`, which is in the workspace");
    }
}

#[test]
fn everything_wrong_is_reported_at_once_and_sorted() {
    let names = ["zebra", "ant", "bee", "cat"];
    let uses: Vec<String> = names
        .iter()
        .map(|name| format!("{name} = {{ path = \"../../vendor/{name}\" }}\n"))
        .collect();
    let repo = app_has(&format!("[dependencies]\n{}", uses.concat()));
    for name in names {
        repo.package(&format!("vendor/{name}"), name, "0.1.0", MIT, "");
    }
    repo.package("vendor/bee", "bee", "0.1.0", "", "");
    with(
        &repo,
        "path_dependency zebra vendor/zebr MIT\npath_dependency bee vendor/bee MIT\n\
         path_dependency cat vendor/cat MIT\npath_dependency unused vendor/unused MIT\n",
    )
    .broken(&["zebra", "ant", "bee", "unused"]);
}

// A folder in the repository: what the other commands say about it.

/// A crate from somebody else, as it comes: with its own tests, and with things that ours may not
/// have.
const THEIRS: [(&str, &str); 7] = [
    (
        "Cargo.toml",
        "[package]\nname = \"patched\"\nversion = \"0.1.0\"\nedition = \"2021\"\nlicense = \"MIT\"\n",
    ),
    (
        "src/lib.rs",
        "#[cfg(feature = \"a\")]\nmod b;\n#[cfg(test)]\nmod test {\n    #[test]\n    fn adds() {}\n}\ninclude!(\"c.in\");\n",
    ),
    (
        "src/b.rs",
        "const A: &str = include_str!(concat!(\"a\"));\n",
    ),
    ("src/deep/some_tests.rs", "#[test]\nfn lost() {}\n"),
    ("tests/all.rs", "#[test]\n#[ignore]\nfn slow() {}\n"),
    ("tests/text.txt", "one\n"),
    ("README.md", "one\n"),
];

/// A repository with a crate of ours whose test ran, and theirs in this folder.
fn brought_in(folder: &str) -> Repo {
    let repo = Repo::ran(
        &[("tests/x.rs", "#[test]\nfn adds() {}\n")],
        &[("tests/x.rs", &["adds"])],
    );
    for (path, text) in THEIRS {
        repo.write(&format!("{folder}/{path}"), text);
    }
    repo
}

/// `rules tests` with this line.
fn tests_with(repo: &Repo, line: &str) -> Ran {
    println!("{line}");
    repo.write("rules.conf", &format!("{TESTS}{line}\n"));
    repo.tests(&[])
}

/// They don't run with ours, and its code isn't held to our rules.
#[test]
fn its_tests_and_its_code_are_left_out() {
    let repo = brought_in("vendor/patched");
    let theirs = [
        "vendor/patched/src/lib.rs",
        "vendor/patched/src/b.rs",
        "vendor/patched/src/deep/some_tests.rs",
        "vendor/patched/tests/all.rs::slow",
    ];
    tests_with(&repo, "").broken(&theirs);
    tests_with(&repo, APPROVED).ok();
    tests_with(&repo, "path_dependency patched vendor MIT").ok();
    // These lines are for another folder, and the last one is next to the repository.
    for folder in [
        "vendor/patch",
        "vendor/patched2",
        "patched",
        "crates/vendor/patched",
        "../vendor/patched",
    ] {
        let line = format!("path_dependency patched {folder} MIT");
        tests_with(&repo, &line).broken(&theirs);
    }
    // One at the top, and two of them.
    let repo = brought_in("patched");
    tests_with(&repo, "path_dependency patched patched MIT").ok();
    for (path, text) in THEIRS {
        repo.write(&format!("other/{path}"), text);
    }
    let both = "path_dependency patched patched MIT\npath_dependency other other MIT";
    tests_with(&repo, both).ok();
}

#[test]
fn a_test_of_ours_beside_it_still_has_to_run() {
    let repo = brought_in("vendor/patched");
    for path in [
        "vendor/patched2/tests/a.rs",
        "vendor/other/tests/a.rs",
        "vendor/tests/a.rs",
        "patched/tests/a.rs",
    ] {
        println!("{path}");
        repo.write(path, "#[test]\nfn lost() {}\n");
        tests_with(&repo, APPROVED).broken(&[&format!("{path}::lost")]);
        repo.remove(path);
    }
    tests_with(&repo, APPROVED).ok();
}

/// Such a thing could lead to our own files, or be one of them.
#[test]
fn a_link_or_a_file_with_the_name_of_its_folder_is_an_error() {
    let puts: [fn(&Repo); 4] = [
        |repo| repo.write("vendor/patched", "one\n"),
        |repo| repo.link("../docs", "vendor/patched"),
        |repo| repo.link("../../elsewhere", "vendor/patched"),
        |repo| repo.link("gone", "vendor/patched"),
    ];
    for (number, put) in puts.iter().enumerate() {
        for ignored in [false, true] {
            println!("put {number}, ignored: {ignored}");
            let repo = brought_in("vendor/patched");
            std::fs::remove_dir_all(repo.dir().join("vendor/patched")).unwrap();
            repo.write("docs/a.txt", "one\n");
            repo.write("../elsewhere/a.txt", "one\n");
            if ignored {
                repo.write(".gitignore", "/vendor/\n");
            }
            // Without anything there it's fine. `rules dependencies` reports the line.
            tests_with(&repo, APPROVED).ok();
            put(&repo);
            tests_with(&repo, APPROVED).wrong();
        }
    }
}

/// The repository with the line, and its first commit.
fn approved() -> (Repo, String) {
    let repo = brought_in("vendor/patched");
    repo.write("vendor/patched2/a.txt", "one\n");
    repo.write("docs/a.txt", "one\n");
    repo.write("rules.conf", &format!("{TESTS}{APPROVED}"));
    let base = repo.commit();
    (repo, base)
}

/// Level A is fine and a lower one isn't, because of these files. Without a level it says which one.
#[track_caller]
fn is_critical(repo: &Repo, base: &str, paths: &[&str]) {
    repo.change(base).ok();
    for level in ["B", "C"] {
        repo.run(&["change", "--base", base, "--level", level])
            .broken(paths);
    }
    let ran = repo.run(&["change", "--base", base]);
    if ran.code != 0 || !ran.text.contains("level A") {
        ran.fail("nothing is broken, and the level has to be A");
    }
}

#[track_caller]
fn is_not_critical(repo: &Repo, base: &str) {
    repo.run(&["change", "--base", base, "--level", "C"]).ok();
    let ran = repo.run(&["change", "--base", base]);
    if ran.code != 0 || ran.text.contains("level A") {
        ran.fail("nothing is broken, and any level is fine");
    }
}

/// What can happen to a file, and which file it's about.
type Change = (fn(&Repo), &'static str);

/// It's a part of what we build, and our tests don't look at it.
#[test]
fn a_change_to_any_file_in_it_is_critical() {
    let changes: [Change; 5] = [
        (
            |repo| repo.write("vendor/patched/src/b.rs", "changed\n"),
            "vendor/patched/src/b.rs",
        ),
        (
            |repo| repo.write("vendor/patched/README.md", "changed\n"),
            "vendor/patched/README.md",
        ),
        (
            |repo| repo.write("vendor/patched/src/new/er/a.rs", "new\n"),
            "vendor/patched/src/new/er/a.rs",
        ),
        (
            |repo| repo.remove("vendor/patched/src/b.rs"),
            "vendor/patched/src/b.rs",
        ),
        (
            |repo| repo.rename("vendor/patched/README.md", "docs/README.md"),
            "vendor/patched/README.md",
        ),
    ];
    for (number, (change, path)) in changes.iter().enumerate() {
        println!("change {number}: {path}");
        let (repo, base) = approved();
        change(&repo);
        is_critical(&repo, &base, &[path]);
        repo.commit();
        is_critical(&repo, &base, &[path]);
    }
    // These aren't in it.
    let (repo, base) = approved();
    repo.write("vendor/patched2/a.txt", "changed\n");
    repo.write("vendor/a.txt", "new\n");
    repo.write("docs/a.txt", "changed\n");
    is_not_critical(&repo, &base);
    repo.commit();
    is_not_critical(&repo, &base);
}

/// The commit that takes the line out, or one before the line, could change the crate as well.
#[test]
fn it_is_critical_whenever_the_line_was_there() {
    // Whether the line is in the base, in two commits and in the folder. The crate changes after
    // these two.
    for at in 0..4 {
        println!("the line is in version {at}");
        let (repo, _) = approved();
        let settings = |now: usize| {
            let line = if now == at { APPROVED } else { "" };
            repo.write("rules.conf", &format!("{TESTS}{line}"));
        };
        settings(0);
        let base = repo.commit();
        for now in [1, 2] {
            settings(now);
            repo.commit();
        }
        repo.write("vendor/patched/src/b.rs", "changed\n");
        repo.commit();
        settings(3);
        is_critical(&repo, &base, &["vendor/patched/src/b.rs"]);
        repo.commit();
        is_critical(&repo, &base, &["vendor/patched/src/b.rs"]);
    }
    // Before the base it was another time.
    let (repo, _) = approved();
    repo.write("rules.conf", TESTS);
    let base = repo.commit();
    repo.write("vendor/patched/src/b.rs", "changed\n");
    repo.commit();
    is_not_critical(&repo, &base);
}

/// The crate comes in with its line, so the commit that brings it is critical.
#[test]
fn bringing_one_in_is_critical() {
    let repo = Repo::git_with(&[("rules.conf", TESTS)]);
    let base = repo.commit();
    repo.write("vendor/patched/src/lib.rs", "");
    repo.write("rules.conf", &format!("{TESTS}{APPROVED}"));
    is_critical(&repo, &base, &["vendor/patched/src/lib.rs"]);
    repo.commit();
    is_critical(&repo, &base, &["vendor/patched/src/lib.rs"]);
}

/// One next to the repository has nothing to do with a folder of ours that's called the same.
#[test]
fn a_line_for_a_folder_next_to_the_repository_makes_nothing_critical() {
    let (repo, _) = approved();
    let line = "path_dependency patched ../vendor/patched MIT\n";
    repo.write("rules.conf", &format!("{TESTS}{line}"));
    let base = repo.commit();
    repo.write("vendor/patched/src/b.rs", "changed\n");
    is_not_critical(&repo, &base);
}

/// The other lines are for it as for any folder.
#[test]
fn its_tests_and_its_protected_files_need_an_approval() {
    let (repo, _) = approved();
    let conf = format!("{TESTS}{APPROVED}protected **/Cargo.toml\n");
    repo.write("rules.conf", &conf);
    let base = repo.commit();
    let files = ["vendor/patched/Cargo.toml", "vendor/patched/tests/all.rs"];
    for path in files {
        repo.write(path, "changed\n");
    }
    repo.commit();
    repo.change(&base).broken(&files);
    repo.git(&["reset", "-q", "--soft", "HEAD~1"]);
    let approve = files.map(|path| format!("Approve: {path}\n")).concat();
    repo.commit_as(&format!("a commit\n\n{approve}"));
    // It's a commit for tests only with the word for it.
    let ran = repo.change(&base);
    if ran.code != 1 || !ran.lines().iter().any(|line| mentions(line, files[1])) {
        ran.fail("the subject doesn't begin with `tests:`");
    }
    repo.git(&["reset", "-q", "--soft", "HEAD~1"]);
    repo.commit_as(&format!("tests: the new version\n\n{approve}"));
    is_critical(&repo, &base, &files);
}
