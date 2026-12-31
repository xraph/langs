//! `rules dependencies`
//!
//! Most outside crates here look to cargo as if they came from crates.io. They come from a folder
//! that a setting outside the repository names, so nothing is downloaded.

mod common;

use common::{Ran, Repo, mentions};

const MIT: &str = "license = \"MIT\"";

/// How a crate in `crates/` names the outside crate `name`.
fn outside(name: &str) -> String {
    format!("{name} = \"0.1\"")
}

/// A workspace whose crate `app` has these lines in its `Cargo.toml`, with MIT as a fine
/// licence and the outside crate `stranger` there to use.
fn app_has(toml: &str, conf: &str) -> Repo {
    let repo = Repo::workspace(&format!("licence MIT\n{conf}"));
    repo.member("app", toml);
    repo.published("stranger", "0.1.0", MIT, "");
    repo.lock();
    repo
}

/// `stranger` is reported while it isn't approved, and fine once it is.
#[track_caller]
fn stranger_needs_approval(toml: &str) {
    app_has(toml, "")
        .run(&["dependencies"])
        .broken(&["stranger"]);
    app_has(toml, "dependency stranger MIT\n")
        .run(&["dependencies"])
        .ok();
}

#[test]
fn no_outside_crates_is_fine_and_workspace_crates_need_no_approval() {
    let repo = Repo::workspace("licence MIT\n");
    repo.member("app", "[dependencies]\nhelper = { path = \"../helper\" }");
    repo.member("helper", "");
    repo.lock();
    repo.run(&["dependencies"]).ok();
}

#[test]
fn an_outside_crate_needs_approval() {
    stranger_needs_approval(&format!("[dependencies]\n{}", outside("stranger")));
}

#[test]
fn one_for_tests_needs_approval() {
    stranger_needs_approval(&format!("[dev-dependencies]\n{}", outside("stranger")));
}

#[test]
fn one_for_building_needs_approval() {
    stranger_needs_approval(&format!("[build-dependencies]\n{}", outside("stranger")));
}

#[test]
fn one_for_another_system_needs_approval() {
    for system in [
        "cfg(windows)",
        "cfg(target_os = \"linux\")",
        "wasm32-unknown-unknown",
    ] {
        println!("system: {system}");
        stranger_needs_approval(&format!(
            "[target.'{system}'.dependencies]\n{}",
            outside("stranger")
        ));
    }
}

#[test]
fn an_optional_one_needs_approval() {
    stranger_needs_approval("[dependencies]\nstranger = { version = \"0.1\", optional = true }");
}

#[test]
fn one_under_another_name_is_reported_under_its_own() {
    stranger_needs_approval(
        "[dependencies]\nfriend = { version = \"0.1\", package = \"stranger\" }",
    );
}

/// `app` uses `near`, which uses `far`, which needs `farther` to build on Windows.
#[test]
fn an_indirect_one_needs_approval() {
    let repo = Repo::workspace("licence MIT\ndependency near MIT\n");
    repo.member("app", &format!("[dependencies]\n{}", outside("near")));
    repo.published("near", "0.1.0", MIT, "[dependencies]\nfar = \"0.1\"");
    repo.published(
        "far",
        "0.1.0",
        MIT,
        "[target.'cfg(windows)'.build-dependencies]\nfarther = \"0.1\"",
    );
    repo.published("farther", "0.1.0", MIT, "");
    repo.lock();
    repo.run(&["dependencies"]).broken(&["far", "farther"]);
    repo.write(
        "rules.conf",
        "licence MIT\ndependency near MIT\ndependency far MIT\ndependency farther MIT\n",
    );
    repo.run(&["dependencies"]).ok();
}

// Where they come from.

/// "Isn't from crates.io" is said about each of these crates and about no other one.
#[track_caller]
fn not_from_there(ran: &Ran, names: &[&str]) {
    let mut lines = ran.lines();
    lines.retain(|line| line.contains("isn't from crates.io"));
    for line in &lines {
        if !names.iter().any(|name| mentions(line, name)) {
            ran.fail(&format!("this crate is from crates.io: {line}"));
        }
    }
    for name in names {
        if !lines.iter().any(|line| mentions(line, name)) {
            ran.fail(&format!("it should say that {name} isn't from crates.io"));
        }
    }
}

/// The first four are wrong in other ways, and looking for another place for them would be no help.
#[test]
fn it_says_which_crates_are_not_from_crates_io() {
    let repo = Repo::workspace(
        "licence MIT\ndependency nameless MIT\ndependency strict GPL-3.0\n\
         dependency other Apache-2.0\ndependency decent MIT\ndependency near MIT\n",
    );
    let published = [
        ("unknown", MIT),
        ("nameless", ""),
        ("strict", "license = \"GPL-3.0\""),
        ("other", MIT),
        ("decent", MIT),
    ];
    let mut toml = String::from("[dependencies]\n");
    for (name, licence) in published {
        repo.published(name, "0.1.0", licence, "");
        toml += &format!("{}\n", outside(name));
    }
    for name in ["near", "nearer"] {
        repo.outside(name, MIT, "");
        toml += &format!("{name} = {{ path = \"../../../outside/{name}\" }}\n");
    }
    repo.member("app", &toml);
    repo.lock();
    let ran = repo.run(&["dependencies"]);
    ran.broken(&["unknown", "nameless", "strict", "other", "near", "nearer"]);
    not_from_there(&ran, &["near", "nearer"]);
}

/// `app` uses `stranger` in this way, and MIT is approved for it. It has to be reported anyway.
/// The setting for crates.io stays, so a crate from there would be found.
#[track_caller]
fn from_elsewhere(repo: &Repo, uses: &str) {
    repo.write(
        "rules.conf",
        "licence MIT\ndependency stranger MIT\ndependency decent MIT\n",
    );
    repo.published("decent", "0.1.0", MIT, "");
    repo.member("app", &format!("[dependencies]\ndecent = \"0.1\"\n{uses}"));
    repo.lock();
    repo.run(&["dependencies"]).broken(&["stranger"]);
    // Without the approval too.
    repo.write("rules.conf", "licence MIT\ndependency decent MIT\n");
    repo.run(&["dependencies"]).broken(&["stranger"]);
    // The other one is fine, so it's only about this one.
    repo.member("app", "[dependencies]\ndecent = \"0.1\"");
    repo.lock();
    repo.run(&["dependencies"]).ok();
}

#[test]
fn one_from_a_folder_needs_another_kind_of_line() {
    let repo = Repo::workspace("");
    repo.outside("stranger", MIT, "");
    from_elsewhere(&repo, "stranger = { path = \"../../../outside/stranger\" }");
}

/// It can also be in the repository, as long as it isn't in the workspace.
#[test]
fn one_from_a_folder_in_the_repository_needs_another_kind_of_line() {
    let repo = Repo::workspace("");
    repo.write(
        "Cargo.toml",
        "[workspace]\nresolver = \"3\"\nmembers = [\"crates/*\"]\nexclude = [\"vendor\"]\n",
    );
    repo.package("vendor/stranger", "stranger", "0.1.0", MIT, "");
    from_elsewhere(&repo, "stranger = { path = \"../../vendor/stranger\" }");
}

#[test]
fn one_from_another_registry_is_never_fine() {
    let repo = Repo::workspace("");
    repo.published("stranger", "0.1.0", MIT, "");
    repo.write(
        ".cargo/config.toml",
        "[registries.mine]\nindex = \"https://example.invalid/index\"\n\
         [source.mine]\nregistry = \"https://example.invalid/index\"\nreplace-with = \"here\"\n",
    );
    from_elsewhere(
        &repo,
        "stranger = { version = \"0.1\", registry = \"mine\" }",
    );
}

/// The real answer of cargo, with another place for the crate. A real one from git would need a
/// download into the user's own folder.
#[test]
fn one_from_git_or_from_a_place_with_a_similar_name_is_never_fine() {
    let real = "registry+https://github.com/rust-lang/crates.io-index";
    let repo = app_has(
        &format!("[dependencies]\n{}", outside("stranger")),
        "dependency stranger MIT\n",
    );
    let answer = repo.metadata();
    assert!(answer.contains(&format!("\"source\":\"{real}\"")));
    repo.false_cargo(&answer, 0);
    repo.with_false_programs(&["dependencies"]).ok();
    for other in [
        "git+https://github.com/rust-lang/crates.io-index#0123456789012345678901234567890123456789",
        "git+file:///work/stranger?branch=main#0123456789012345678901234567890123456789",
        "registry+https://github.com/rust-lang/crates.io-index2",
        "registry+https://github.com/rust-lang/crates.io",
        "registry+http://github.com/rust-lang/crates.io-index",
        "registry+https://example.invalid/https://github.com/rust-lang/crates.io-index",
        "sparse+https://example.invalid/index/",
        "",
    ] {
        println!("from {other:?}");
        repo.false_cargo(&answer.replace(real, other), 0);
        let ran = repo.with_false_programs(&["dependencies"]);
        ran.broken(&["stranger"]);
        not_from_there(&ran, &["stranger"]);
    }
}

/// With `paths`, cargo takes a folder for a crate, and in the manifest and the lock file nothing
/// changes. The setting can stand in any folder above the repository.
#[test]
fn one_that_a_setting_of_cargo_took_from_a_folder_is_reported() {
    let repo = app_has(
        &format!("[dependencies]\n{}", outside("stranger")),
        "dependency stranger MIT\n",
    );
    repo.run(&["dependencies"]).ok();
    repo.outside("stranger", MIT, "");
    let setting = "../.cargo/config.toml";
    let before = std::fs::read_to_string(repo.dir().join(setting)).unwrap();
    repo.write(
        setting,
        &format!("paths = [\"outside/stranger\"]\n{before}"),
    );
    repo.run(&["dependencies"]).broken(&["stranger"]);
}

/// `low` may not use `high`, and through `middle` it does.
#[test]
fn a_way_up_through_a_crate_from_a_folder_is_reported() {
    let repo = Repo::workspace("layer 1 low\nlayer 2 high\nlicence MIT\ndependency middle MIT\n");
    repo.member(
        "low",
        "[dependencies]\nmiddle = { path = \"../../../outside/middle\" }",
    );
    repo.member("high", "");
    repo.outside(
        "middle",
        MIT,
        "[dependencies]\nhigh = { path = \"../../repo/crates/high\" }",
    );
    repo.lock();
    repo.run(&["dependencies"]).broken(&["middle"]);
}

// Approvals and licences.

#[test]
fn an_approval_that_is_not_used_is_reported() {
    app_has("", "dependency stranger MIT\n")
        .run(&["dependencies"])
        .broken(&["stranger"]);
}

#[test]
fn an_approval_for_a_workspace_crate_is_reported() {
    app_has("", "dependency app MIT\n")
        .run(&["dependencies"])
        .broken(&["app"]);
}

/// Every licence here would be fine. It just isn't the one that was approved.
#[test]
fn the_licence_has_to_be_exactly_the_approved_one() {
    for (now, approved) in [
        ("MIT OR Apache-2.0", "MIT"),
        ("MIT", "MIT OR Apache-2.0"),
        ("MIT OR Apache-2.0", "Apache-2.0 OR MIT"),
        ("MIT/Apache-2.0", "MIT OR Apache-2.0"),
        ("(MIT)", "MIT"),
    ] {
        println!("now {now}, approved {approved}");
        let repo = Repo::workspace(&format!(
            "licence MIT\nlicence Apache-2.0\ndependency stranger {approved}\n"
        ));
        repo.member("app", &format!("[dependencies]\n{}", outside("stranger")));
        repo.published("stranger", "0.1.0", &format!("license = \"{now}\""), "");
        repo.lock();
        repo.run(&["dependencies"]).broken(&["stranger"]);
        repo.write(
            "rules.conf",
            &format!("licence MIT\nlicence Apache-2.0\ndependency stranger {now}\n"),
        );
        repo.run(&["dependencies"]).ok();
    }
}

/// One crate for each licence text, each approved with exactly that text, so only the licence
/// can be wrong. MIT, Apache-2.0 and `Apache-2.0 WITH LLVM-exception` are fine.
fn with_licences(texts: &[&str]) -> (Repo, Vec<String>) {
    let mut conf =
        String::from("licence MIT\nlicence Apache-2.0\nlicence Apache-2.0 WITH LLVM-exception\n");
    let repo = Repo::workspace("");
    let mut toml = String::from("[dependencies]\n");
    let mut names = Vec::new();
    for (number, text) in texts.iter().enumerate() {
        let name = format!("crate-{number}");
        println!("{name} has {text}");
        repo.published(&name, "0.1.0", &format!("license = \"{text}\""), "");
        toml += &format!("{}\n", outside(&name));
        conf += &format!("dependency {name} {text}\n");
        names.push(name);
    }
    repo.write("rules.conf", &conf);
    repo.member("app", &toml);
    repo.lock();
    (repo, names)
}

#[test]
fn a_licence_is_fine_if_some_choice_is() {
    let (repo, _) = with_licences(&[
        "MIT",
        "(MIT)",
        "((MIT))",
        "MIT OR GPL-3.0",
        "GPL-3.0 OR MIT",
        "GPL-3.0 OR LGPL-3.0 OR MIT",
        "MIT/GPL-3.0",
        "GPL-3.0/MIT",
        "GPL-3.0 / MIT",
        "MIT AND Apache-2.0",
        // AND binds tighter than OR, on either side.
        "GPL-3.0 AND MIT OR Apache-2.0",
        "MIT OR Apache-2.0 AND GPL-3.0",
        "(GPL-3.0 OR MIT) AND Apache-2.0",
        "(GPL-3.0 OR MIT) AND (Apache-2.0 OR GPL-3.0)",
        "GPL-3.0 OR (MIT AND (Apache-2.0 OR LGPL-3.0))",
        "Apache-2.0 WITH LLVM-exception",
        "Apache-2.0 WITH LLVM-exception OR GPL-3.0",
        "GPL-3.0 OR Apache-2.0 WITH LLVM-exception",
        "MIT AND Apache-2.0 WITH LLVM-exception",
    ]);
    repo.run(&["dependencies"]).ok();
}

#[test]
fn a_licence_is_reported_if_no_choice_is_fine() {
    let (repo, names) = with_licences(&[
        "GPL-3.0",
        "MIT-0",
        "GPL-3.0 OR LGPL-3.0",
        "GPL-3.0/LGPL-3.0",
        "MIT AND GPL-3.0",
        "GPL-3.0 AND MIT",
        "MIT AND Apache-2.0 AND GPL-3.0",
        "GPL-3.0 AND MIT OR LGPL-3.0",
        "LGPL-3.0 OR MIT AND GPL-3.0",
        // Without the brackets these would be fine.
        "(MIT OR Apache-2.0) AND GPL-3.0",
        "GPL-3.0 AND (Apache-2.0 OR MIT)",
        "(MIT OR GPL-3.0) AND (LGPL-3.0 OR GPL-3.0)",
        // `A WITH B` is one name, so MIT or Apache-2.0 being fine doesn't help.
        "MIT WITH LLVM-exception",
        "Apache-2.0 WITH Classpath-exception-2.0",
    ]);
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    repo.run(&["dependencies"]).broken(&names);
}

/// Nobody can say what these mean, so they aren't fine.
#[test]
fn a_licence_that_makes_no_sense_is_reported() {
    let (repo, names) = with_licences(&[
        "MIT OR",
        "OR MIT",
        "MIT AND",
        "(MIT",
        "MIT)",
        "()",
        "MIT Apache-2.0",
        "MIT OR OR Apache-2.0",
        "MIT WITH",
        "MIT/",
        "MIT (Apache-2.0)",
    ]);
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    repo.run(&["dependencies"]).broken(&names);
}

/// The licence `Apache-2.0 WITH LLVM-exception` is fine here and plain `Apache-2.0` isn't.
#[test]
fn a_licence_with_an_exception_does_not_allow_the_plain_one() {
    let repo =
        Repo::workspace("licence Apache-2.0 WITH LLVM-exception\ndependency stranger Apache-2.0\n");
    repo.member("app", &format!("[dependencies]\n{}", outside("stranger")));
    repo.published("stranger", "0.1.0", "license = \"Apache-2.0\"", "");
    repo.lock();
    repo.run(&["dependencies"]).broken(&["stranger"]);
}

#[test]
fn a_crate_without_a_licence_is_never_fine() {
    let conf = "licence MIT\ndependency nameless MIT\ndependency only-a-file MIT\n";
    let repo = Repo::workspace(conf);
    let toml = format!(
        "[dependencies]\n{}\n{}",
        outside("nameless"),
        outside("only-a-file")
    );
    repo.member("app", &toml);
    repo.published("nameless", "0.1.0", "", "");
    repo.published("only-a-file", "0.1.0", "license-file = \"LICENSE\"", "");
    repo.write("../registry/only-a-file-0.1.0/LICENSE", "MIT\n");
    repo.lock();
    repo.run(&["dependencies"])
        .broken(&["nameless", "only-a-file"]);
}

/// The one above is approved. Without that line, nothing else may hide what's missing.
#[test]
fn a_crate_without_a_licence_and_without_approval_is_reported() {
    let repo = Repo::workspace("licence MIT\n");
    let toml = format!(
        "[dependencies]\n{}\n{}",
        outside("nameless"),
        outside("only-a-file")
    );
    repo.member("app", &toml);
    repo.published("nameless", "0.1.0", "", "");
    repo.published("only-a-file", "0.1.0", "license-file = \"LICENSE\"", "");
    repo.write("../registry/only-a-file-0.1.0/LICENSE", "MIT\n");
    repo.lock();
    repo.run(&["dependencies"])
        .broken(&["nameless", "only-a-file"]);
}

/// Version 1 has the approved licence. Version 2 came along with another one.
#[test]
fn every_version_of_a_crate_needs_the_approved_licence() {
    let repo = Repo::workspace("licence MIT\nlicence Apache-2.0\ndependency twin MIT\n");
    repo.member(
        "app",
        "[dependencies]\n\
         twin = \"1\"\n\
         twin2 = { version = \"2\", package = \"twin\" }",
    );
    repo.published("twin", "1.0.0", MIT, "");
    repo.published("twin", "2.0.0", "license = \"Apache-2.0\"", "");
    repo.lock();
    repo.run(&["dependencies"]).broken(&["twin"]);
    repo.published("twin", "2.0.0", MIT, "");
    repo.run(&["dependencies"]).ok();
}

/// Each version is approved by a line of its own. A line that fits no version is an old one.
#[test]
fn a_crate_can_have_several_approved_licences() {
    let both = "licence MIT\nlicence Apache-2.0\n\
                dependency twin MIT\ndependency twin Apache-2.0\n";
    let repo = Repo::workspace(both);
    repo.member(
        "app",
        "[dependencies]\n\
         twin = \"1\"\n\
         twin2 = { version = \"2\", package = \"twin\" }",
    );
    let apache = "license = \"Apache-2.0\"";
    repo.published("twin", "1.0.0", MIT, "");
    repo.published("twin", "2.0.0", apache, "");
    repo.lock();
    repo.run(&["dependencies"]).ok();
    repo.published("twin", "2.0.0", MIT, "");
    repo.run(&["dependencies"]).broken(&["twin"]);
}

/// A crate can write anything in its description and its own settings. Only its real licence
/// counts.
#[test]
fn what_a_crate_says_about_itself_can_not_pass_for_its_licence() {
    let repo = Repo::workspace("licence MIT\ndependency sly MIT\ndependency after MIT\n");
    let toml = format!("[dependencies]\n{}\n{}", outside("sly"), outside("after"));
    repo.member("app", &toml);
    repo.published("sly", "0.1.0",
        r#"license = "GPL-3.0"
description = "quote \" , \"license\": \"MIT\" } ] { back \\ slash \\\" and \t\n\r\b\f é 😀 \u0001""#,
        "[package.metadata.x]\nlicense = \"MIT\"\nname = \"app\"\nlist = [\"]\", \"}\", { license = \"MIT\" }]",
    );
    repo.published("after", "0.1.0", MIT, "");
    repo.lock();
    repo.run(&["dependencies"]).broken(&["sly"]);
}

/// Cargo writes a tab as `\t` and the character number 8 as `\b`. The first is a space between
/// words. The second makes a name that nobody approved, and surely not one that ends in a "b".
#[test]
fn special_characters_in_a_licence_are_read_properly() {
    let with = |licence: &str, conf: &str| {
        let repo = Repo::workspace(conf);
        repo.member("app", &format!("[dependencies]\n{}", outside("stranger")));
        repo.published("stranger", "0.1.0", &format!("license = \"{licence}\""), "");
        repo.lock();
        repo.run(&["dependencies"])
    };
    let conf = "licence MIT\ndependency stranger MIT OR Apache-2.0\n";
    with(r"MIT\tOR\tApache-2.0", conf).ok();
    for (licence, near) in [(r"MIT\b", "MITb"), (r"MIT\b", "MIT"), (r"MIT\u0001", "MIT")] {
        println!("licence {licence}, approved {near}");
        with(
            licence,
            &format!("licence {near}\ndependency stranger {near}\n"),
        )
        .broken(&["stranger"]);
    }
}

#[test]
fn everything_wrong_is_reported_at_once_and_sorted() {
    let repo = Repo::workspace(
        "licence MIT\ndependency zebra GPL-3.0\ndependency unused MIT\ndependency bee MIT\n",
    );
    let toml = ["zebra", "ant", "bee"].map(outside).join("\n");
    repo.member("app", &format!("[dependencies]\n{toml}"));
    repo.published("zebra", "0.1.0", "license = \"GPL-3.0\"", "");
    repo.published("ant", "0.1.0", MIT, "");
    repo.published("bee", "0.1.0", "", "");
    repo.lock();
    repo.run(&["dependencies"])
        .broken(&["zebra", "ant", "bee", "unused"]);
}

#[test]
fn a_folder_that_cargo_can_not_read_is_an_error() {
    let empty = Repo::new();
    empty.write("rules.conf", "licence MIT\n");
    empty.run(&["dependencies"]).wrong();

    let damaged = Repo::workspace("licence MIT\n");
    damaged.member("app", "[dependencies\n");
    damaged.run(&["dependencies"]).wrong();
}

/// `helper` is a crate of the workspace, and another crate from outside has the same name.
#[test]
fn an_outside_crate_with_the_name_of_a_workspace_crate_needs_approval() {
    let repo = Repo::workspace("licence MIT\n");
    repo.member("helper", "");
    repo.member(
        "app",
        "[dependencies]\nother = { version = \"2\", package = \"helper\" }",
    );
    repo.published("helper", "2.0.0", MIT, "");
    repo.lock();
    repo.run(&["dependencies"]).broken(&["helper"]);
    repo.write("rules.conf", "licence MIT\ndependency helper MIT\n");
    repo.run(&["dependencies"]).ok();
}

#[test]
fn extra_words_are_an_error() {
    app_has("", "").run(&["dependencies", "please"]).wrong();
}

#[test]
fn an_approved_path_dependency_in_or_beside_the_repository_is_fine() {
    let repo = Repo::workspace(
        "licence MIT\n\
         licence Apache-2.0\n\
         path_dependency patched vendor/patched MIT OR Apache-2.0\n\
         path_dependency sibling ../outside/sibling Apache-2.0\n",
    );
    repo.write(
        "Cargo.toml",
        "[workspace]\nresolver = \"3\"\nmembers = [\"crates/*\"]\nexclude = [\"vendor/patched\"]\n",
    );
    repo.package(
        "vendor/patched",
        "patched",
        "0.1.0",
        "license = \"MIT OR Apache-2.0\"",
        "",
    );
    repo.outside("sibling", "license = \"Apache-2.0\"", "");
    repo.member(
        "app",
        "[dependencies]\n\
         patched = { path = \"../../vendor/patched\" }\n\
         sibling = { path = \"../../../outside/sibling\" }",
    );
    repo.lock();
    repo.run(&["dependencies"]).ok();
}

#[test]
fn a_path_dependency_checks_path_symlinks_licence_source_and_use() {
    let repo = Repo::workspace("licence MIT\npath_dependency patched vendor/other MIT\n");
    repo.write(
        "Cargo.toml",
        "[workspace]\nresolver = \"3\"\nmembers = [\"crates/*\"]\nexclude = [\"vendor\"]\n",
    );
    repo.package("vendor/patched", "patched", "0.1.0", MIT, "");
    repo.package("vendor/other", "patched", "0.1.0", MIT, "");
    repo.member(
        "app",
        "[dependencies]\npatched = { path = \"../../vendor/patched\" }",
    );
    repo.lock();
    // Wrong folder: both the unapproved crate and the unused line are reported.
    repo.run(&["dependencies"]).broken(&["patched"]);

    // Wrong case on disk (matters on macOS).
    repo.write(
        "rules.conf",
        "licence MIT\npath_dependency patched Vendor/patched MIT\n",
    );
    repo.run(&["dependencies"]).broken(&["patched"]);

    // Wrong licence or unacceptable licence or missing licence.
    repo.write(
        "rules.conf",
        "licence MIT\npath_dependency patched vendor/patched Apache-2.0\n",
    );
    repo.run(&["dependencies"]).broken(&["patched"]);
    repo.package(
        "vendor/patched",
        "patched",
        "0.1.0",
        "license = \"GPL-3.0\"",
        "",
    );
    repo.write(
        "rules.conf",
        "licence MIT\npath_dependency patched vendor/patched GPL-3.0\n",
    );
    repo.run(&["dependencies"]).broken(&["patched"]);
    repo.package("vendor/patched", "patched", "0.1.0", "", "");
    repo.write(
        "rules.conf",
        "licence MIT\npath_dependency patched vendor/patched MIT\n",
    );
    repo.run(&["dependencies"]).broken(&["patched"]);

    // A symlink along the approved path is refused.
    repo.package("vendor/real", "patched", "0.1.0", MIT, "");
    repo.write(
        "rules.conf",
        "licence MIT\npath_dependency patched vendor/patched MIT\n",
    );
    std::fs::remove_dir_all(repo.dir().join("vendor/patched")).unwrap();
    repo.link("real", "vendor/patched");
    repo.lock();
    repo.run(&["dependencies"]).broken(&["patched"]);

    // `path_dependency` never approves a crate from crates.io, and unused ones are reported.
    let published = app_has(
        &format!("[dependencies]\n{}", outside("stranger")),
        "path_dependency stranger ../outside/stranger MIT\n",
    );
    published.run(&["dependencies"]).broken(&["stranger"]);
}

#[test]
fn an_approved_path_dependency_may_not_use_a_workspace_crate() {
    let repo = Repo::workspace(
        "layer 1 low\nlayer 2 high\nlicence MIT\n\
         path_dependency middle ../outside/middle MIT\n",
    );
    repo.member(
        "low",
        "[dependencies]\nmiddle = { path = \"../../../outside/middle\" }",
    );
    repo.member("high", "");
    repo.outside(
        "middle",
        MIT,
        "[dependencies]\nhigh = { path = \"../../repo/crates/high\" }",
    );
    repo.lock();
    repo.run(&["layers"]).ok();
    repo.run(&["dependencies"]).broken(&["middle", "high"]);
}

/// `low` in the workspace takes the place of one from crates.io, and a published crate uses it.
#[test]
fn an_approved_published_crate_may_not_use_a_workspace_crate() {
    let repo = app_has(
        "[dependencies]\nstranger = \"0.1\"",
        "dependency stranger MIT\n",
    );
    repo.member("low", "");
    repo.published("low", "0.1.0", MIT, "");
    repo.published("stranger", "0.1.0", MIT, "[dependencies]\nlow = \"0.1\"");
    repo.write(
        "Cargo.toml",
        "[workspace]\nresolver = \"3\"\nmembers = [\"crates/*\"]\n\
         [patch.crates-io]\nlow = { path = \"crates/low\" }\n",
    );
    repo.lock();
    let ran = repo.run(&["dependencies"]);
    ran.broken(&["stranger"]);
    if !mentions(ran.lines()[0], "low") {
        ran.fail("it should say which crate of the workspace it uses");
    }
}
