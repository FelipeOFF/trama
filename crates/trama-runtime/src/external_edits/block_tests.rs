// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;

fn globs() -> Vec<String> {
    ["*.lock", "go.sum", "gen/*.rs", "a?c"]
        .map(str::to_owned)
        .to_vec()
}

#[test]
fn a_glob_without_slash_matches_the_file_name_and_one_with_slash_the_whole_path() {
    assert!(generated("Cargo.lock", &globs()));
    assert!(generated("web/yarn.lock", &globs()));
    assert!(generated("api/go.sum", &globs()));
    assert!(generated("gen/out.rs", &globs()));
    assert!(generated("abc", &globs()));
    assert!(!generated("src/gen/out.rs", &globs()));
    assert!(!generated("gen/deep/out.rs", &globs()));
    assert!(!generated("Cargo.locked", &globs()));
    assert!(!generated("go.sums", &globs()));
    assert!(!generated("ac", &globs()));
    assert!(!generated("a/c", &["a?c".to_owned()]));
}

#[test]
fn the_diff_counts_the_changed_lines_and_the_hunks() {
    let old = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n";
    let new = "1\nzwei\n3\n4\n5\n6\n7\n8\n9\n10\n11\nzwölf\ntreze\n";

    let compared = diff(old.as_bytes(), new.as_bytes()).unwrap();

    assert_eq!(compared.hunks, 2);
    assert_eq!(compared.lines, 5);
    assert!(
        compared
            .text
            .starts_with("@@ -1,5 +1,5 @@\n 1\n-2\n+zwei\n"),
        "{}",
        compared.text
    );
    assert_eq!(diff(&[0xff], b"x"), None);
}

#[test]
fn past_the_ceiling_a_diff_goes_by_name_and_names_that_do_not_fit_are_counted() {
    let edited = |path: &str| Edited {
        path: path.to_owned(),
        by: None,
        diff: Some("@@ -1 +1 @@\n-a\n+b\n".to_owned()),
        hunks: Some(1),
    };
    let report = Report {
        named: Some(Named::Member("api".to_owned())),
        edited: vec![edited("api/a.rs"), edited("api/b.rs")],
        created: vec![("api/c.rs".to_owned(), None)],
        ..Report::default()
    };

    let roomy = render(&report, 10_000);
    let tight = render(&report, 120);

    assert_eq!(
        roomy,
        "<external-edits member=\"api\">\n\
         <edited file=\"api/a.rs\">\n@@ -1 +1 @@\n-a\n+b\n</edited>\n\
         <edited file=\"api/b.rs\">\n@@ -1 +1 @@\n-a\n+b\n</edited>\n\
         <created>\napi/c.rs\n</created>\n\
         </external-edits>"
    );
    assert_eq!(
        tight,
        "<external-edits member=\"api\">\n\
         <edited file=\"api/a.rs\">\n@@ -1 +1 @@\n-a\n+b\n</edited>\n\
         <edited file=\"api/b.rs\" hunks=\"1\"/>\n\
         <omitted files=\"1\"/>\n\
         </external-edits>"
    );
}

#[test]
fn paths_with_special_characters_do_not_break_the_block() {
    let report = Report {
        created: vec![("dir/<novo>&\".rs".to_owned(), None)],
        deleted: vec!["velho&<.txt".to_owned()],
        renamed: vec![("a\"b.rs".to_owned(), "c&d.rs".to_owned())],
        ..Report::default()
    };

    assert_eq!(
        render(&report, 10_000),
        "<external-edits>\n\
         <created>\ndir/&lt;novo&gt;&amp;&quot;.rs\n</created>\n\
         <deleted>\nvelho&amp;&lt;.txt\n</deleted>\n\
         <renamed>\na&quot;b.rs -> c&amp;d.rs\n</renamed>\n\
         </external-edits>"
    );
}

#[test]
fn the_head_line_says_where_it_went_with_the_counts() {
    let report = Report {
        head: Some(HeadMoved {
            from: GitHead {
                branch: Some("main".to_owned()),
                commit: Some("0123456789abcdef".to_owned()),
            },
            to: GitHead {
                branch: None,
                commit: Some("fedcba9876543210".to_owned()),
            },
            edited: 2,
            created: 1,
            deleted: 0,
            renamed: 3,
        }),
        renamed: vec![("a.rs".to_owned(), "b.rs".to_owned())],
        created: vec![("n.rs".to_owned(), Some("Faz \"x\"".to_owned()))],
        ..Report::default()
    };

    assert_eq!(
        render(&report, 10_000),
        "<external-edits>\n\
         <created>\nn.rs (by thread \"Faz \\\"x\\\"\")\n</created>\n\
         <renamed>\na.rs -> b.rs\n</renamed>\n\
         <git-head-moved from-branch=\"main\" from-commit=\"0123456789ab\" \
         to-commit=\"fedcba987654\" edited=\"2\" created=\"1\" deleted=\"0\" renamed=\"3\"/>\n\
         </external-edits>"
    );
}
