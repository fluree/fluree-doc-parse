//! Real Outlook messages, from other projects' public test files
//! (`tests/fixtures/msg/README.md` names each source and license), read in
//! the code pages their 8-bit strings and HTML bodies are in.

use fluree_doc_email::{parse, Email};
use std::path::Path;

fn read(name: &str) -> Email {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/msg")
        .join(name);
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    parse(&bytes).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn subject(email: &Email) -> &str {
    let head = email.elements[0].message.as_deref().expect("a header");
    head.subject.as_deref().expect("a subject")
}

/// The text of the elements after the header, joined.
fn body(email: &Email) -> String {
    let texts: Vec<&str> = email.elements[1..]
        .iter()
        .map(|e| e.text.as_str())
        .collect();
    texts.join("\n")
}

#[test]
fn eight_bit_text_kept_in_its_languages_page_is_read_in_it() {
    // Declared UTF-8 under German, the strings in Windows-1252.
    for name in [
        "poi-ASCII_UTF-8_CP1252_LCID1031.msg",
        "poi-ASCII_UTF-8_CP1252_LCID1031_HTML.msg",
    ] {
        let email = read(name);
        assert_eq!(subject(&email), "Subject öäü Subject", "{name}");
        assert_eq!(body(&email), "Body öäü Body", "{name}");
    }
    // The HTML body is UTF-8, the subject Windows-1252.
    let email = read("poi-HTMLBodyBinary_UTF-8.msg");
    assert_eq!(subject(&email), "Subject öäü Subject");
    assert_eq!(body(&email), "HTML öäü");
    // Declared ISO-2022-JP under Japanese, the strings in Shift_JIS.
    let email = read("msgreader-js-nonUnicodeCP932.msg");
    assert_eq!(subject(&email), "日本語 Non Unicode タイトル");
    assert_eq!(body(&email), "日本語 Non Unicode 本文");
    let email = read("msgreader-js-contactAnsi.msg");
    assert_eq!(subject(&email), "コム ドット イグザンプル 殿");
}

#[test]
fn the_nul_that_ends_a_body_in_rich_text_is_no_paragraph() {
    // Its body is rich text alone, an empty paragraph and a NUL.
    let email = read("msgreader-js-contactAnsi.msg");
    let kinds: Vec<&str> = email.elements.iter().map(|e| e.kind.as_str()).collect();
    assert_eq!(kinds.len(), 1, "{kinds:?}");
}

#[test]
fn eight_bit_text_a_page_of_one_byte_reads_whole_stays_in_it() {
    // Declared Windows-1251 under German. The subject's `F6 E4 FC` are
    // German's `öäü` in Windows-1252, but Windows-1251 reads every byte, so
    // they read `цдь`: a known limit (docs/inputs/email.md, Outlook .msg).
    // Telling the two apart by the language's letters turns `à` alone in a
    // French sentence under a Russian locale into `а`, and a short Arabic or
    // Hebrew string under a Latin locale into Latin letters. The HTML body is
    // Cyrillic, in the page declared for it.
    let email = read("poi-HTMLBodyBinary_CP1251.msg");
    assert_eq!(subject(&email), "Subject цдь Subject");
    assert_eq!(body(&email), "HTML автоматически");
}

#[test]
fn eight_bit_text_in_the_page_it_declares_stays_in_it() {
    let email = read("poi-ASCII_CP1251_LCID1049.msg");
    assert_eq!(subject(&email), "Subject автоматически Subject");
    assert_eq!(body(&email), "Body автоматически Body");
}

#[test]
fn a_message_attached_whole_is_read_in_its_own_page() {
    let email = read("msgreader-js-msgInMsg.msg");
    assert_eq!(subject(&email), "I have attachments!");
    let attached = email
        .attachments
        .iter()
        .find(|a| a.info.filename.as_deref() == Some("Microsoft Outlook テスト メッセージ.eml"))
        .expect("the message attached whole, named in Japanese");
    let inner = parse(&attached.bytes).unwrap();
    assert_eq!(subject(&inner), "Microsoft Outlook テスト メッセージ");
    let body = body(&inner);
    assert!(
        body.contains("この電子メール メッセージは、アカウントの設定のテスト中に"),
        "{body}"
    );
}
