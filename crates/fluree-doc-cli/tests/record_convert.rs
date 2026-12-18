//! `fdoc convert` on records: a media asset reads by itself, an XML or JSON
//! record with a reading plan, and only with one.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn scratch(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fdoc-record-{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn fdoc(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fdoc"))
        .arg("convert")
        .args(args)
        .current_dir(dir)
        .env("HOME", dir.join("home"))
        .env("XDG_CONFIG_HOME", dir.join("home"))
        .output()
        .unwrap()
}

fn utf16(text: &str) -> Vec<u8> {
    [0xFF, 0xFE]
        .into_iter()
        .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
        .collect()
}

const ASSET: &str = r#"<?xml version='1.0' encoding='utf-16'?>
<AXFRoot>
  <MAObject type="default" mdclass="PROGRAM">
    <GUID>a-0001</GUID>
    <Meta name="MAINTITLE" format="string">The late edition</Meta>
    <Meta name="REGISTRATION_DATETIME" format="string">20230917082215</Meta>
    <StratumEx name="SUBTITLES">
      <Group><Segment contentid="c-1" begin="3120" end="7450" /></Group>
    </StratumEx>
  </MAObject>
  <MAObject type="default" mdclass="SUBTITLE_CUE">
    <GUID>c-1</GUID>
    <Meta name="SUBTITLES" format="string">Good evening and welcome.</Meta>
  </MAObject>
</AXFRoot>"#;

const ARTICLE: &str = "<record><id>7</id><title>The résumé approved</title>\
    <body>The café session ran three hours.</body><published>20250412</published></record>";

const PLAN: &str = r#"{ "title": "title", "created": "published",
    "content": [{ "field": "title", "kind": "title" }, { "field": "body" }] }"#;

#[test]
fn a_media_asset_reads_as_its_title_and_its_captions_with_no_plan() {
    let dir = scratch("asset");
    std::fs::write(dir.join("episode.axf"), utf16(ASSET)).unwrap();
    let out = fdoc(&dir, &["episode.axf", "-f", "doco"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let doco: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let graph = doco["@graph"].as_array().unwrap();
    assert_eq!(graph[0]["dcterms:created"]["@value"], "2023-09-17T08:22:15");
    let said = graph
        .iter()
        .find(|n| n["doc:startMs"] == 3120)
        .expect("the caption's turn");
    assert_eq!(said["doc:sourcePath"], "Stratum:SUBTITLES");
    // The track's first segment, and its first turn.
    assert_eq!(said["doc:firstSegment"], 1);
    assert_eq!(said["doc:lastSegment"], 1);
    assert_eq!(said["doc:trackOrdinal"], 1);
    // The document node states the record's notation and its class.
    assert_eq!(graph[0]["doc:recordSyntax"], "axf");
    assert_eq!(graph[0]["doc:recordRoot"], "PROGRAM");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_xml_record_reads_by_its_plan() {
    let dir = scratch("xml");
    std::fs::write(dir.join("article.xml"), ARTICLE).unwrap();
    std::fs::write(dir.join("plan.json"), PLAN).unwrap();
    let out = fdoc(
        &dir,
        &["article.xml", "-f", "text", "--reading-plan", "plan.json"],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        text,
        "The résumé approved\n\nThe café session ran three hours.\n"
    );

    // Without a plan, nothing says which fields are text.
    let out = fdoc(&dir, &["article.xml", "-f", "text"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--reading-plan"));

    // A plan with a misspelt key is refused before anything is read.
    std::fs::write(dir.join("bad.json"), r#"{ "contents": [] }"#).unwrap();
    let out = fdoc(&dir, &["article.xml", "--reading-plan", "bad.json"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("contents"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_directory_s_records_are_converted_when_a_plan_is_given() {
    let dir = scratch("batch");
    let inputs = dir.join("in");
    std::fs::create_dir_all(&inputs).unwrap();
    std::fs::write(inputs.join("a.xml"), ARTICLE).unwrap();
    std::fs::write(inputs.join("b.axf"), utf16(ASSET)).unwrap();
    std::fs::write(dir.join("plan.json"), PLAN).unwrap();
    // Without a plan the asset is read and the XML file is not a document.
    let out = fdoc(&dir, &["in", "--out-dir", "out1", "-f", "text"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(dir.join("out1/b.txt").exists());
    assert!(!dir.join("out1/a.txt").exists());
    let out = fdoc(
        &dir,
        &[
            "in",
            "--out-dir",
            "out2",
            "-f",
            "text",
            "--reading-plan",
            "plan.json",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let a = std::fs::read_to_string(dir.join("out2/a.txt")).unwrap();
    assert!(a.starts_with("The résumé approved"), "{a}");
    // The plan sitting among the records is the plan, not a record.
    std::fs::write(inputs.join("plan.json"), PLAN).unwrap();
    let out = fdoc(
        &dir,
        &[
            "in",
            "--out-dir",
            "out3",
            "-f",
            "text",
            "--reading-plan",
            "in/plan.json",
        ],
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(dir.join("out3/a.txt").exists() && dir.join("out3/b.txt").exists());
    assert!(!dir.join("out3/plan.txt").exists(), "{err}");
    assert!(!err.contains("plan:"), "{err}");
    // Nor under another name for the same file: a hard link to it.
    #[cfg(unix)]
    {
        std::fs::hard_link(inputs.join("plan.json"), inputs.join("hard.json")).unwrap();
        let out = fdoc(
            &dir,
            &[
                "in",
                "--out-dir",
                "out4",
                "-f",
                "text",
                "--reading-plan",
                "in/plan.json",
            ],
        );
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{err}");
        assert!(dir.join("out4/a.txt").exists() && dir.join("out4/b.txt").exists());
        assert!(!dir.join("out4/hard.txt").exists(), "{err}");
        assert!(!err.contains("hard:"), "{err}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// `fdoc convert -` with `input` on standard input.
fn fdoc_stdin(dir: &Path, args: &[&str], input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_fdoc"))
        .arg("convert")
        .arg("-")
        .args(args)
        .current_dir(dir)
        .env("HOME", dir.join("home"))
        .env("XDG_CONFIG_HOME", dir.join("home"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn a_record_on_standard_input_without_a_plan_is_told_how_to_give_one() {
    let dir = scratch("stdin");
    for input in [ARTICLE.as_bytes(), br#"{"title": "T"}"#.as_slice()] {
        let out = fdoc_stdin(&dir, &["-f", "text"], input);
        assert!(!out.status.success());
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("--reading-plan"), "{err}");
        assert!(!err.contains("parse:"), "{err}");
    }
    // With one, it reads.
    std::fs::write(dir.join("plan.json"), PLAN).unwrap();
    let out = fdoc_stdin(
        &dir,
        &["-f", "text", "--reading-plan", "plan.json"],
        ARTICLE.as_bytes(),
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("The résumé approved"));
    // An asset needs none.
    let out = fdoc_stdin(&dir, &["-f", "text"], &utf16(ASSET));
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = std::fs::remove_dir_all(dir);
}

// A fragment of a web page on standard input opens like an XML record,
// but a plan would read it as one: it is told to read it as a page, which
// it does from a file named `.html`.
#[test]
fn an_html_fragment_on_standard_input_is_told_to_read_it_as_a_page() {
    let dir = scratch("fragment-hint");
    let fragment = "<div><p>Hello</p></div>";
    let out = fdoc_stdin(&dir, &["-f", "text"], fragment.as_bytes());
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("HTML page"), "{err}");
    assert!(!err.contains("--reading-plan"), "{err}");
    std::fs::write(dir.join("fragment.html"), fragment).unwrap();
    let out = fdoc(&dir, &["fragment.html", "-f", "text"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "Hello");
    let _ = std::fs::remove_dir_all(dir);
}

// A file named `.axf` holding no export is said to be no media asset, not
// given the hint of an XML record; with a plan, a record named so reads.
#[test]
fn a_file_named_as_an_asset_holding_none_is_said_to_be_none() {
    let dir = scratch("not-an-asset");
    std::fs::write(dir.join("article.axf"), ARTICLE).unwrap();
    let out = fdoc(&dir, &["article.axf", "-f", "text"]);
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("not one: an AXF export"), "{err}");
    assert!(!err.contains("--reading-plan"), "{err}");
    std::fs::write(dir.join("plan.json"), PLAN).unwrap();
    let out = fdoc(
        &dir,
        &["article.axf", "-f", "text", "--reading-plan", "plan.json"],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("The résumé approved"));
    let _ = std::fs::remove_dir_all(dir);
}

const PAGE: &str = "<?xml version='1.0'?><html xmlns='http://www.w3.org/1999/xhtml'>\
    <head><title>A page</title></head><body><p>Secret para</p></body></html>";

const DRAWING: &str = "<svg xmlns='http://www.w3.org/2000/svg'><title>A</title></svg>";

// XML in a document vocabulary is a document wherever a record would be
// looked for: an XHTML page is read as the page it is, on standard input
// or named `.xml`, plan or none; another vocabulary is refused, saying
// what it is, with the exit code of a failed input.
#[test]
fn a_document_in_xml_is_read_as_one_and_never_as_a_record() {
    let dir = scratch("document");
    std::fs::write(
        dir.join("plan.json"),
        r#"{ "content": [{ "field": "body" }] }"#,
    )
    .unwrap();
    // A prolog past any head a reader might cut.
    let notice = "x".repeat(100_000);
    let long = PAGE.replacen("?>", &format!("?><!-- {notice} -->"), 1);
    for page in [PAGE, long.as_str()] {
        for plan in [&[][..], &["--reading-plan", "plan.json"][..]] {
            let args = [&["-f", "text"][..], plan].concat();
            let out = fdoc_stdin(&dir, &args, page.as_bytes());
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "{err}");
            assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "Secret para");
            std::fs::write(dir.join("page.xml"), page).unwrap();
            let out = fdoc(&dir, &[&["page.xml"][..], &args].concat());
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "Secret para");
        }
    }
    let out = fdoc_stdin(&dir, &["-f", "text"], DRAWING.as_bytes());
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("an SVG drawing"), "{err}");
    std::fs::write(dir.join("drawing.xml"), DRAWING).unwrap();
    let out = fdoc(&dir, &["drawing.xml", "--reading-plan", "plan.json"]);
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("drawing.xml: an SVG drawing"), "{err}");
    let _ = std::fs::remove_dir_all(dir);
}

// Standard input that reads as a web page is read as one, plan or none: an
// HTML fragment opening on an element no document vocabulary names
// (`<table>`, `<body>`, a comment then `<div>`) is not taken for an XML
// record.
#[test]
fn an_html_fragment_on_standard_input_is_read_as_html() {
    let dir = scratch("fragment");
    std::fs::write(dir.join("plan.json"), PLAN).unwrap();
    for (fragment, said) in [
        (
            "<table><tr><td>alpha</td><td>beta</td></tr></table>",
            &["alpha", "beta"][..],
        ),
        (
            "<body><p>Hello there</p><table><tr><td>cell</td></tr></table></body>",
            &["Hello there", "cell"][..],
        ),
        (
            "<!-- export --><div><table><tr><td>Q3 figures</td></tr></table></div>",
            &["Q3 figures"][..],
        ),
    ] {
        for plan in [&[][..], &["--reading-plan", "plan.json"][..]] {
            let args = [&["-f", "text"][..], plan].concat();
            let out = fdoc_stdin(&dir, &args, fragment.as_bytes());
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "{fragment}: {err}");
            assert!(!err.contains("record"), "{fragment}: {err}");
            let text = String::from_utf8_lossy(&out.stdout);
            for s in said {
                assert!(text.contains(s), "{fragment}: {text}");
            }
        }
    }
    // A record on standard input is still one.
    let out = fdoc_stdin(
        &dir,
        &["-f", "text", "--reading-plan", "plan.json"],
        ARTICLE.as_bytes(),
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("The résumé approved"));
    let _ = std::fs::remove_dir_all(dir);
}

// A record is read within the document's memory limit, which `--max-memory`
// (or `FDOC_MAX_MEMORY`) sets: one read under the default is refused under
// a smaller one, naming the flag.
#[test]
fn a_record_is_read_within_the_memory_limit_the_flag_sets() {
    let dir = scratch("max-memory");
    std::fs::write(dir.join("plan.json"), PLAN).unwrap();
    let body = "The session ran long. ".repeat(100_000);
    std::fs::write(
        dir.join("big.xml"),
        format!("<record><title>A long one</title><body>{body}</body></record>"),
    )
    .unwrap();
    let args = ["big.xml", "-f", "text", "--reading-plan", "plan.json"];
    let out = fdoc(&dir, &args);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("A long one"));
    for (flag, env) in [(&["--max-memory", "1"][..], None), (&[][..], Some("1"))] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_fdoc"));
        command
            .arg("convert")
            .args(args)
            .args(flag)
            .current_dir(&dir)
            .env("HOME", dir.join("home"))
            .env("XDG_CONFIG_HOME", dir.join("home"));
        if let Some(env) = env {
            command.env("FDOC_MAX_MEMORY", env);
        }
        let out = command.output().unwrap();
        assert_eq!(out.status.code(), Some(1));
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("record too large"), "{err}");
        assert!(
            err.contains(
                "past the 1 MiB of memory a document may take (raise it with --max-memory)"
            ),
            "{err}"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

// A JSON array on standard input is JSON, and is refused by the record
// reader as a list of records, not by a reader of PDF bytes.
#[test]
fn a_json_array_on_standard_input_is_refused_as_no_record() {
    let dir = scratch("array");
    std::fs::write(dir.join("plan.json"), PLAN).unwrap();
    for input in [
        &br#"[{"a": 1}]"#[..],
        b"[]",
        b" [\n  \"a\"]",
        b"[1, 2]",
        b"\n[ null ]",
    ] {
        for plan in [&[][..], &["--reading-plan", "plan.json"][..]] {
            let out = fdoc_stdin(&dir, &[&["-f", "text"][..], plan].concat(), input);
            assert_eq!(out.status.code(), Some(1));
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(err.contains("a JSON array"), "{err}");
            assert!(!err.contains("parse:"), "{err}");
        }
    }
    // A file named a record is told the same.
    std::fs::write(dir.join("numbers.json"), "[1, 2]").unwrap();
    let out = fdoc(&dir, &["numbers.json", "--reading-plan", "plan.json"]);
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("a JSON array"), "{err}");
    let _ = std::fs::remove_dir_all(dir);
}

// An RTF file opens with `{` and is no JSON record: it is not refused as
// malformed JSON.
#[test]
fn rtf_on_standard_input_is_not_read_as_json() {
    let dir = scratch("rtf");
    let out = fdoc_stdin(&dir, &["-f", "text"], br"{\rtf1\ansi Hello.}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!err.contains("well-formed"), "{err}");
    assert!(!err.contains("record"), "{err}");
    let _ = std::fs::remove_dir_all(dir);
}

// A directory holding only records says how to read them.
#[test]
fn a_directory_of_records_with_no_plan_points_to_one() {
    let dir = scratch("unplanned");
    let inputs = dir.join("in");
    std::fs::create_dir_all(&inputs).unwrap();
    std::fs::write(inputs.join("a.xml"), ARTICLE).unwrap();
    let out = fdoc(&dir, &["in", "--out-dir", "out"]);
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("--reading-plan"), "{err}");
    let _ = std::fs::remove_dir_all(dir);
}

// With no plan, standard input that `main` read as HTML is read as HTML
// still, as `main` read it, whatever hides its `<table` or `<html` from the
// tag names a record is told by (an Outlook conditional comment, a
// comment, CDATA, a custom element's name, the first kilobyte's edge) and
// whatever its root. Each text is `main`'s.
#[test]
fn an_html_fragment_main_read_is_read_as_main_read_it_without_a_plan() {
    let dir = scratch("main-fragment");
    let edge = format!(
        "<div><p>{x}</p><table><tr><td>Edge cell.</td></tr></table></div>",
        x = "x".repeat(1006)
    );
    let edge_text = format!("{}\n\nEdge cell.", "x".repeat(1006));
    for (fragment, text) in [
        (
            "<div><!--[if mso]><table><tr><td><![endif]--><p>Hello from Outlook.</p>\
             <!--[if mso]></td></tr></table><![endif]--></div>",
            "Hello from Outlook.",
        ),
        (
            "<!--[if mso]><html><![endif]--><div><p>Hello.</p></div>",
            "Hello.",
        ),
        (
            "<div><!-- <table> old layout --><p>Hello world.</p></div>",
            "Hello world.",
        ),
        (
            "<!-- saved from <html> page --><div><p>Hello world.</p></div>",
            "Hello world.",
        ),
        (
            "<div><table-wrapper><p>Hello world.</p></table-wrapper></div>",
            "Hello world.",
        ),
        (
            "<html-include src=x></html-include><p>Hello world.</p>",
            "Hello world.",
        ),
        (
            "<div><![CDATA[ <table> ]]><p>Hello world.</p></div>",
            "]]>\n\nHello world.",
        ),
        (edge.as_str(), edge_text.as_str()),
    ] {
        let out = fdoc_stdin(&dir, &["-f", "text"], fragment.as_bytes());
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{fragment}: {err}");
        assert_eq!(String::from_utf8_lossy(&out.stdout), format!("{text}\n"));
    }
    // So is a record holding what `main` took for a page, whatever its root;
    // one holding nothing of a page, which `main` could not read, is
    // refused for its plan.
    for (record, text) in [
        (
            "<record><title>Budget vote</title><htmlBody>x</htmlBody>\
             <body>The council voted.</body></record>",
            "Budget votexThe council voted.",
        ),
        (
            "<story><title>Budget vote</title><content><table><tr><td>9</td></tr>\
             </table></content></story>",
            "Budget vote\n\n9",
        ),
    ] {
        let out = fdoc_stdin(&dir, &["-f", "text"], record.as_bytes());
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{record}: {err}");
        assert_eq!(String::from_utf8_lossy(&out.stdout), format!("{text}\n"));
    }
    let out = fdoc_stdin(
        &dir,
        &["-f", "text"],
        b"<record><title>Budget vote</title><body>The council voted.</body></record>",
    );
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--reading-plan"));
    let _ = std::fs::remove_dir_all(dir);
}

// An HTML5 page may leave its `<html>` tag out: named `.xml`, one opening on
// `<!DOCTYPE html>` is the page it says it is, read as `main` read it, plan
// or none, and not a record.
#[test]
fn a_page_named_xml_declared_by_its_doctype_alone_is_read_as_one() {
    let dir = scratch("doctype-page");
    std::fs::write(
        dir.join("page.xml"),
        "<!DOCTYPE html>\n<p>No html element.</p>",
    )
    .unwrap();
    std::fs::write(dir.join("plan.json"), PLAN).unwrap();
    for plan in [&[][..], &["--reading-plan", "plan.json"][..]] {
        let out = fdoc(&dir, &[&["page.xml", "-f", "text"][..], plan].concat());
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{err}");
        assert_eq!(String::from_utf8_lossy(&out.stdout), "No html element.\n");
    }
    let _ = std::fs::remove_dir_all(dir);
}

// A media asset read under the run's plan, which finds nothing in it, is
// said to have been: its default plan reads it in a run of its own.
#[test]
fn an_asset_the_run_s_plan_finds_nothing_in_says_so() {
    let dir = scratch("asset-planned");
    std::fs::write(
        dir.join("plan.json"),
        r#"{ "content": [{ "field": "body" }] }"#,
    )
    .unwrap();
    let out = fdoc_stdin(
        &dir,
        &["-f", "text", "--reading-plan", "plan.json"],
        &utf16(ASSET),
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(err.contains("finds no text in this record"), "{err}");
    assert!(err.contains("applied to this media asset"), "{err}");
    // A record's own plan finding nothing says no more than that.
    let out = fdoc_stdin(
        &dir,
        &["-f", "text", "--reading-plan", "plan.json"],
        b"<record><title>T</title></record>",
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("finds no text in this record"), "{err}");
    assert!(!err.contains("media asset"), "{err}");
    let _ = std::fs::remove_dir_all(dir);
}

const BUDGET_PLAN: &str = r#"{ "title": "title", "content": [{ "field": "title", "kind": "title" }, { "field": "body" }] }"#;

// With a plan, standard input that opens like a record is read by it even
// where it holds what a web page holds: a field named like an HTML element,
// HTML in CDATA, or a table under a root that is no HTML element. One whose
// root is an HTML element and that holds a table is read as HTML, and the
// plan given not applied is said.
#[test]
fn a_record_on_standard_input_is_read_by_the_plan_given_not_as_a_page() {
    let dir = scratch("stdin-record");
    std::fs::write(dir.join("plan.json"), BUDGET_PLAN).unwrap();
    let plan = ["-f", "text", "--reading-plan", "plan.json"];
    for record in [
        "<article><title>Budget vote</title><htmlBody>x</htmlBody>\
         <body>The council voted.</body></article>",
        "<article><title>Budget vote</title><tableOfContents>1</tableOfContents>\
         <body>The council voted.</body></article>",
        "<article><title>Budget vote</title><body><![CDATA[<p>The council voted.</p>\
         <table><tr><td>9</td></tr></table>]]></body></article>",
        "<story><title>Budget vote</title><body>The council voted.<table><tr><td>9</td></tr>\
         </table></body></story>",
    ] {
        let out = fdoc_stdin(&dir, &plan, record.as_bytes());
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{record}: {err}");
        assert!(!err.contains("not applied"), "{record}: {err}");
        let text = String::from_utf8_lossy(&out.stdout);
        let paragraphs: Vec<&str> = text.split("\n\n").map(str::trim).collect();
        assert_eq!(paragraphs[0], "Budget vote", "{record}: {text}");
        // CDATA is a field's text as written, markup and all.
        assert!(
            paragraphs[1].contains("The council voted."),
            "{record}: {text}"
        );
    }
    let page = "<article><p>Opening words.</p><table><tr><td>9</td></tr></table></article>";
    let out = fdoc_stdin(&dir, &plan, page.as_bytes());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(
        err.contains("stdin: read as a web page; --reading-plan not applied"),
        "{err}"
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("Opening words."));
    let _ = std::fs::remove_dir_all(dir);
}

// An XHTML page named `.xml` in a legacy encoding its `<meta>` declares is
// read in it, as the same page named `.html` is.
#[test]
fn a_web_page_named_xml_is_read_in_the_charset_it_declares() {
    let dir = scratch("legacy-page");
    for head in [
        &b"<meta charset=\"windows-1252\">"[..],
        b"<meta http-equiv=\"Content-Type\" content=\"text/html; charset=iso-8859-1\">",
    ] {
        let page = [
            &b"<html><head>"[..],
            head,
            b"<title>Caf\xe9</title></head><body><p>Le caf\xe9 est ouvert.</p></body></html>",
        ]
        .concat();
        std::fs::write(dir.join("latin.xml"), &page).unwrap();
        let out = fdoc(&dir, &["latin.xml", "-f", "text"]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{err}");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            "Le café est ouvert."
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

// `--parse-attachments` reads an attached record by the run's plan, as the
// record given on its own.
#[test]
fn an_attached_record_is_read_by_the_run_s_plan() {
    let dir = scratch("attached");
    std::fs::write(dir.join("plan.json"), BUDGET_PLAN).unwrap();
    let message = "From: a@example.com\r\nTo: b@example.com\r\nSubject: Export\r\n\
        MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b1\"\r\n\r\n\
        --b1\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nSee the attached record.\r\n\
        --b1\r\nContent-Type: application/xml\r\n\
        Content-Disposition: attachment; filename=\"record.xml\"\r\n\r\n\
        <record><title>Budget vote</title><body>The council voted.</body></record>\r\n\
        --b1--\r\n";
    std::fs::write(dir.join("m.eml"), message).unwrap();
    let out = fdoc(
        &dir,
        &[
            "m.eml",
            "-f",
            "text",
            "--reading-plan",
            "plan.json",
            "--attachments",
            "att",
            "--parse-attachments",
        ],
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(err.contains("1 of 1 attached file(s) converted"), "{err}");
    let converted: Vec<String> = std::fs::read_dir(dir.join("att/m"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "txt"))
        .map(|p| std::fs::read_to_string(p).unwrap())
        .collect();
    assert_eq!(converted.len(), 1, "{err}");
    assert_eq!(converted[0].trim(), "Budget vote\n\nThe council voted.");
    let _ = std::fs::remove_dir_all(dir);
}

// An XML or JSON record given with no plan is refused for having none,
// told from its head: not read first, so not refused as malformed either.
#[test]
fn a_record_with_no_plan_is_refused_before_it_is_read() {
    let dir = scratch("no-plan");
    for (name, body) in [
        (
            "cut.xml",
            "<record><title>Budget vote</title><body>The council",
        ),
        ("cut.json", r#"{"title": "Budget vote", "body": "#),
    ] {
        std::fs::write(dir.join(name), body).unwrap();
        let out = fdoc(&dir, &[name, "-f", "text"]);
        assert_eq!(out.status.code(), Some(1));
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("is read with --reading-plan"), "{err}");
        assert!(!err.contains("well-formed"), "{err}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

// A directory holding documents and records, with no plan, converts the
// documents and says how many records it left out.
#[test]
fn a_directory_s_records_left_out_for_want_of_a_plan_are_counted() {
    let dir = scratch("mixed");
    let inputs = dir.join("in");
    std::fs::create_dir_all(&inputs).unwrap();
    std::fs::write(inputs.join("a.xml"), ARTICLE).unwrap();
    std::fs::write(inputs.join("b.json"), r#"{"title": "T"}"#).unwrap();
    std::fs::write(inputs.join("c.html"), "<p>A page.</p>").unwrap();
    let out = fdoc(&dir, &["in", "--out-dir", "out", "-f", "text"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(dir.join("out/c.txt").exists());
    assert!(
        err.contains("note: 2 XML or JSON file(s) not converted"),
        "{err}"
    );
    // Quiet, they are left out as well, and nothing is said.
    let out = fdoc(&dir, &["in", "--out-dir", "out-q", "-f", "text", "-q"]);
    assert!(out.status.success());
    assert!(dir.join("out-q/c.txt").exists());
    assert!(!dir.join("out-q/a.txt").exists());
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
    // With a plan, none is left out, and nothing is said.
    std::fs::write(dir.join("plan.json"), PLAN).unwrap();
    let out = fdoc(
        &dir,
        &[
            "in",
            "--out-dir",
            "out2",
            "-f",
            "text",
            "--reading-plan",
            "plan.json",
        ],
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(!err.contains("not converted"), "{err}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A small PDF with a table, its comment line of binary bytes made ASCII:
/// with no binary line, a header after a prefix is no longer told a PDF's
/// by its bytes, yet the PDF reader salvages it.
fn ascii_pdf() -> Vec<u8> {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../eval/tables/fixtures/probe-booktabs.pdf");
    let mut pdf = std::fs::read(path).unwrap();
    let line = b"%PDF-1.3\n".len();
    assert_eq!(&pdf[line..line + 5], b"%\x93\x8c\x8b\x9e");
    pdf[line + 1..line + 5].copy_from_slice(b"abcd");
    pdf
}

/// What `convert` makes of a PDF the PDF reader salvages, the way it read
/// it before records were: a header after a prefix in a truncated file, a
/// file of objects with no header.
fn salvaged_pdfs() -> [(&'static str, Vec<u8>); 2] {
    let pdf = ascii_pdf();
    let mut prefixed = b"HTTP 200\r\n".to_vec();
    prefixed.extend_from_slice(&pdf[..pdf.len() - 40]);
    let headless = pdf[b"%PDF-1.3\n".len()..].to_vec();
    [("prefixed", prefixed), ("headless", headless)]
}

/// The Markdown `convert` writes of `data` named `name`, which must read.
fn read_as(dir: &Path, name: &str, data: &[u8], args: &[&str]) -> Vec<u8> {
    std::fs::write(dir.join(name), data).unwrap();
    let out = fdoc(dir, &[&[name, "-f", "md"][..], args].concat());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{name}: {err}");
    out.stdout
}

// With no plan, a file sent to the PDF reader is given to it before it is
// looked at as a record: what it salvages is read as a PDF whatever the
// file is called, as it was before records were.
#[test]
fn a_pdf_the_pdf_reader_salvages_is_read_as_one_whatever_its_name() {
    let dir = scratch("salvaged");
    for (what, data) in salvaged_pdfs() {
        let pdf = read_as(&dir, &format!("{what}.pdf"), &data, &[]);
        assert!(
            String::from_utf8_lossy(&pdf).contains("Cambodia"),
            "{what}: {}",
            String::from_utf8_lossy(&pdf)
        );
        for ext in ["xml", "json", "axf"] {
            let named = read_as(&dir, &format!("{what}.{ext}"), &data, &[]);
            assert_eq!(named, pdf, "{what}.{ext}");
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}

// On standard input, a salvaged PDF opening like a record (behind an XML
// declaration, or a JSON object) is read as a PDF too.
#[test]
fn a_pdf_on_standard_input_opening_like_a_record_is_read_as_one() {
    let dir = scratch("salvaged-stdin");
    let pdf = ascii_pdf();
    let expected = read_as(&dir, "pdf.pdf", &pdf, &[]);
    for opening in [&b"<?xml version='1.0'?>\n"[..], b"{\"a\":1}\n"] {
        let data = [opening, &pdf[..]].concat();
        // As a file of no name a reader takes, read by the PDF reader.
        assert_eq!(read_as(&dir, "pdf.bin", &data, &[]), expected);
        let out = fdoc_stdin(&dir, &["-f", "md"], &data);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{err}");
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("Cambodia"),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

// An e-mail's attachment named `.xml` that the PDF reader salvages is
// converted, with no plan, as it was before records were.
#[test]
fn a_salvaged_pdf_attached_as_xml_is_converted_as_one() {
    use base64::Engine;
    let dir = scratch("salvaged-attached");
    let [(_, prefixed), _] = salvaged_pdfs();
    let expected = read_as(&dir, "q.pdf", &prefixed, &[]);
    let body = base64::engine::general_purpose::STANDARD.encode(&prefixed);
    let message = format!(
        "From: a@example.com\r\nTo: b@example.com\r\nSubject: Export\r\n\
         MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b1\"\r\n\r\n\
         --b1\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nSee attached.\r\n\
         --b1\r\nContent-Type: application/xml\r\nContent-Transfer-Encoding: base64\r\n\
         Content-Disposition: attachment; filename=\"q.xml\"\r\n\r\n{body}\r\n--b1--\r\n"
    );
    std::fs::write(dir.join("m.eml"), message).unwrap();
    let out = fdoc(
        &dir,
        &[
            "m.eml",
            "-f",
            "md",
            "--attachments",
            "att",
            "--parse-attachments",
        ],
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(err.contains("1 of 1 attached file(s) converted"), "{err}");
    let converted: Vec<Vec<u8>> = std::fs::read_dir(dir.join("att/m"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "md"))
        .map(|p| std::fs::read(p).unwrap())
        .collect();
    assert_eq!(converted, [expected], "{err}");
    let _ = std::fs::remove_dir_all(dir);
}

// With a plan, a file whose signature names its format is read as that
// format whatever its name: a PDF or a Word file named `.xml` or `.json` is
// no record.
#[test]
fn a_signed_file_named_as_a_record_is_read_by_its_signature_with_a_plan() {
    let dir = scratch("signed");
    std::fs::write(dir.join("plan.json"), PLAN).unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../eval/tables/fixtures");
    for (fixture, ext) in [("probe-booktabs.pdf", "pdf"), ("g1-d001.docx", "docx")] {
        let data = std::fs::read(fixtures.join(fixture)).unwrap();
        let expected = read_as(&dir, &format!("doc.{ext}"), &data, &[]);
        for name in ["doc.xml", "doc.json"] {
            let planned = read_as(&dir, name, &data, &["--reading-plan", "plan.json"]);
            assert_eq!(planned, expected, "{fixture} as {name}");
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}

// With a plan, a file named as a record goes to the record reader, never
// first to the PDF reader: a PDF it would salvage, named `.xml`, is no
// record, and is refused as one.
#[test]
fn with_a_plan_a_file_named_as_a_record_is_not_given_to_the_pdf_reader() {
    let dir = scratch("planned-salvaged");
    std::fs::write(dir.join("plan.json"), PLAN).unwrap();
    for (what, data) in salvaged_pdfs() {
        let name = format!("{what}.xml");
        std::fs::write(dir.join(&name), &data).unwrap();
        let out = fdoc(&dir, &[&name, "-f", "md", "--reading-plan", "plan.json"]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{name}: {err}");
        assert!(err.contains("not a record"), "{name}: {err}");
        assert!(
            !String::from_utf8_lossy(&out.stdout).contains("Cambodia"),
            "{name}"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// A PDF of `objects`, numbered from 1, with no header: the PDF reader
/// still finds its objects.
fn headless_pdf(objects: &[String]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut offsets = Vec::new();
    for (i, o) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).bytes());
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
    for o in offsets {
        out.extend(format!("{o:010} 00000 n \n").bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .bytes(),
    );
    out
}

// With no plan, a PDF the PDF reader refuses past one of its limits is
// refused as it was before records were, with the flag that raises the
// limit: not looked at as a record, whose refusal would name the wrong
// remedy. Here a page tree listing 260,000 pages, past the 250,000 one may
// list unless `--max-pages` says more.
#[test]
fn a_pdf_refused_past_a_limit_is_refused_as_a_pdf_whatever_its_name() {
    let dir = scratch("pdf-limit");
    let fan = |kid: usize, n: usize| {
        let kids = vec![format!("{kid} 0 R"); n].join(" ");
        format!("<< /Type /Pages /Kids [{kids}] >>")
    };
    let pdf = headless_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        fan(3, 260),
        fan(4, 1000),
        "<< /Type /Page >>".into(),
    ]);
    let refusal = |name: &str, data: &[u8]| {
        std::fs::write(dir.join(name), data).unwrap();
        let out = fdoc(&dir, &[name, "-f", "md"]);
        assert!(out.stdout.is_empty(), "{name}");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).replace(name, "NAME"),
        )
    };
    let (code, err) = refusal("many.pdf", &pdf);
    assert_eq!(code, Some(1), "{err}");
    assert!(
        err.contains("its page tree lists more than 250000 pages (raise it with --max-pages)"),
        "{err}"
    );
    let declared = [&b"<?xml version='1.0'?>\n"[..], &pdf[..]].concat();
    for (name, data) in [
        ("many.xml", &pdf),
        ("many.json", &pdf),
        ("many.axf", &pdf),
        ("many", &pdf),
        ("declared.xml", &declared),
    ] {
        assert_eq!(refusal(name, data), (code, err.clone()), "{name}");
    }
    let out = fdoc_stdin(&dir, &["-f", "md"], &declared);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("(raise it with --max-pages)"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = std::fs::remove_dir_all(dir);
}
