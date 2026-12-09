//! XML vocabularies whose files are documents, never records.
//!
//! A web page, a drawing, a book or a stylesheet is well-formed XML like a
//! record, and reading it as one would make fields of its paragraphs. Such
//! a file is told by what it declares about itself in its head: the
//! namespace of its root element, or the public identifier of its document
//! type. Never by the root's local name alone: a content system's export
//! may well name its root `article`, `book` or `section`, and that record is
//! data. The one exception is `html`, which names no record anyone exports,
//! as a root or as a document type (`<!DOCTYPE html>`, which an HTML5 page
//! may declare and then leave its `<html>` tag out).
//!
//! Feeds (RSS, Atom) are not in the list: an item has a title, a date, an
//! author and a link, which is data a mapping states.

/// A document vocabulary a file in XML is written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Vocabulary {
    Xhtml,
    Svg,
    MathMl,
    DocBook,
    Tei,
    Jats,
    Dita,
    OfficeOpenXml,
    OpenDocument,
    Xslt,
    XmlSchema,
}

impl Vocabulary {
    /// The vocabulary's name, as people call it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Xhtml => "XHTML",
            Self::Svg => "SVG",
            Self::MathMl => "MathML",
            Self::DocBook => "DocBook",
            Self::Tei => "TEI",
            Self::Jats => "JATS",
            Self::Dita => "DITA",
            Self::OfficeOpenXml => "Office Open XML",
            Self::OpenDocument => "OpenDocument",
            Self::Xslt => "XSLT",
            Self::XmlSchema => "XML Schema",
        }
    }

    /// What a file in it is, as a sentence names it: `an XHTML document`,
    /// `an SVG drawing`.
    pub fn what(self) -> &'static str {
        match self {
            Self::Xhtml => "an XHTML document",
            Self::Svg => "an SVG drawing",
            Self::MathMl => "a MathML formula",
            Self::DocBook => "a DocBook document",
            Self::Tei => "a TEI document",
            Self::Jats => "a JATS article",
            Self::Dita => "a DITA topic",
            Self::OfficeOpenXml => "an Office Open XML part",
            Self::OpenDocument => "an OpenDocument file",
            Self::Xslt => "an XSLT stylesheet",
            Self::XmlSchema => "an XML Schema",
        }
    }

    /// Why a file in it is no record, for [`crate::RecordError::NotARecord`]:
    /// what it is, and that it is a document, which a document reader reads
    /// if there is one for it.
    pub(crate) fn why(self) -> &'static str {
        match self {
            Self::Xhtml => "the file is an XHTML document, written in a document vocabulary",
            Self::Svg => "the file is an SVG drawing, written in a document vocabulary",
            Self::MathMl => "the file is a MathML formula, written in a document vocabulary",
            Self::DocBook => "the file is a DocBook document, written in a document vocabulary",
            Self::Tei => "the file is a TEI document, written in a document vocabulary",
            Self::Jats => "the file is a JATS article, written in a document vocabulary",
            Self::Dita => "the file is a DITA topic, written in a document vocabulary",
            Self::OfficeOpenXml => {
                "the file is an Office Open XML part, written in a document vocabulary"
            }
            Self::OpenDocument => {
                "the file is an OpenDocument file, written in a document vocabulary"
            }
            Self::Xslt => "the file is an XSLT stylesheet, written in a document vocabulary",
            Self::XmlSchema => "the file is an XML Schema, written in a document vocabulary",
        }
    }
}

/// What in a file's head says it is written in a vocabulary.
enum Mark {
    /// The root element's namespace is exactly this.
    Namespace(&'static str),
    /// The root element's namespace starts with this (a family of them).
    NamespacePrefix(&'static str),
    /// The document type's public identifier contains this (a vocabulary
    /// whose files often declare a DTD and no namespace).
    PublicId(&'static str),
}

/// The document vocabularies, each by the namespace or the document type
/// its files declare: what a file says of itself, not the local name of its
/// root, which a record may share (see the module's doc). `html` is checked
/// apart, by name ([`document_vocabulary`]).
const DOCUMENT_VOCABULARIES: &[(Vocabulary, Mark)] = &[
    (
        Vocabulary::Xhtml,
        Mark::Namespace("http://www.w3.org/1999/xhtml"),
    ),
    (
        Vocabulary::Svg,
        Mark::Namespace("http://www.w3.org/2000/svg"),
    ),
    (
        Vocabulary::MathMl,
        Mark::Namespace("http://www.w3.org/1998/Math/MathML"),
    ),
    (
        Vocabulary::DocBook,
        Mark::Namespace("http://docbook.org/ns/docbook"),
    ),
    (Vocabulary::DocBook, Mark::PublicId("//DTD DocBook")),
    (
        Vocabulary::Tei,
        Mark::Namespace("http://www.tei-c.org/ns/1.0"),
    ),
    (Vocabulary::Jats, Mark::PublicId("//NLM//DTD")),
    (Vocabulary::Jats, Mark::PublicId("JATS")),
    (Vocabulary::Dita, Mark::PublicId("//DTD DITA")),
    (
        Vocabulary::OfficeOpenXml,
        Mark::NamespacePrefix("http://schemas.openxmlformats.org/"),
    ),
    (
        Vocabulary::OpenDocument,
        Mark::NamespacePrefix("urn:oasis:names:tc:opendocument:xmlns:"),
    ),
    (
        Vocabulary::Xslt,
        Mark::Namespace("http://www.w3.org/1999/XSL/Transform"),
    ),
    (
        Vocabulary::XmlSchema,
        Mark::Namespace("http://www.w3.org/2001/XMLSchema"),
    ),
];

/// The document vocabulary the XML text `text` is written in, if any: by
/// its root element's namespace, its document type's public identifier, or
/// a root or a document type named `html`. Read up to the root and no further, past the
/// declaration, comments and document type however long they are; a text
/// that holds no root element names none.
pub fn document_vocabulary(text: &str) -> Option<Vocabulary> {
    crate::head::root(text.chars()).and_then(|root| crate::head::root_vocabulary(&root))
}

/// The vocabulary a root's `namespace` or a document type's `public_id`
/// marks, by [`DOCUMENT_VOCABULARIES`].
pub(crate) fn vocabulary_of(
    namespace: Option<&str>,
    public_id: Option<&str>,
) -> Option<Vocabulary> {
    DOCUMENT_VOCABULARIES
        .iter()
        .find(|(_, mark)| match mark {
            Mark::Namespace(ns) => namespace == Some(*ns),
            Mark::NamespacePrefix(p) => namespace.is_some_and(|n| n.starts_with(p)),
            Mark::PublicId(part) => public_id.is_some_and(|id| id.contains(part)),
        })
        .map(|(vocabulary, _)| *vocabulary)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(xml: &str) -> Option<Vocabulary> {
        document_vocabulary(xml)
    }

    #[test]
    fn each_vocabulary_is_told_by_its_namespace_or_document_type() {
        use Vocabulary::*;
        let cases: &[(&str, Vocabulary)] = &[
            (
                r#"<html xmlns="http://www.w3.org/1999/xhtml"><body/></html>"#,
                Xhtml,
            ),
            ("<html><body><p>Hi</p></body></html>", Xhtml),
            (r#"<HTML xmlns="urn:other"><BODY/></HTML>"#, Xhtml),
            (r#"<x:page xmlns:x="http://www.w3.org/1999/xhtml"/>"#, Xhtml),
            (
                r#"<svg xmlns="http://www.w3.org/2000/svg"><title>A</title></svg>"#,
                Svg,
            ),
            (r#"<s:svg xmlns:s='http://www.w3.org/2000/svg'/>"#, Svg),
            (
                r#"<math xmlns="http://www.w3.org/1998/Math/MathML"><mi>x</mi></math>"#,
                MathMl,
            ),
            (
                r#"<article xmlns="http://docbook.org/ns/docbook" version="5.0"/>"#,
                DocBook,
            ),
            (
                r#"<!DOCTYPE book PUBLIC "-//OASIS//DTD DocBook XML V4.5//EN" "docbookx.dtd"><book/>"#,
                DocBook,
            ),
            (
                r#"<TEI xmlns="http://www.tei-c.org/ns/1.0"><text/></TEI>"#,
                Tei,
            ),
            (
                r#"<!DOCTYPE article PUBLIC "-//NLM//DTD Journal Publishing DTD v3.0 20080202//EN" "journalpublishing3.dtd"><article/>"#,
                Jats,
            ),
            (
                r#"<!DOCTYPE article PUBLIC "-//NLM//DTD JATS (Z39.96) Journal Archiving and Interchange DTD v1.2 20190208//EN" "JATS-archivearticle1.dtd"><article/>"#,
                Jats,
            ),
            (
                r#"<!DOCTYPE topic PUBLIC "-//OASIS//DTD DITA Topic//EN" "topic.dtd"><topic id="t"/>"#,
                Dita,
            ),
            (
                r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"/>"#,
                OfficeOpenXml,
            ),
            (
                r#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"/>"#,
                OpenDocument,
            ),
            (
                r#"<xsl:stylesheet version="1.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform"/>"#,
                Xslt,
            ),
            (
                r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"/>"#,
                XmlSchema,
            ),
        ];
        for (xml, expected) in cases {
            assert_eq!(of(xml), Some(*expected), "{xml}");
        }
    }

    // A content system may name its root as a document vocabulary does: it
    // is a record unless the file says it is written in that vocabulary.
    #[test]
    fn a_record_named_like_a_document_is_a_record() {
        assert_eq!(of("<article><title>Floods</title></article>"), None);
        assert_eq!(of("<book><title>A</title></book>"), None);
        assert_eq!(of("<svg><width>3</width></svg>"), None);
        assert_eq!(
            of(r#"<article xmlns="urn:example:news"><title>A</title></article>"#),
            None
        );
        // The default namespace names the root's; a prefixed one does not.
        assert_eq!(
            of(r#"<story xmlns:h="http://www.w3.org/1999/xhtml"><h:p>A</h:p></story>"#),
            None
        );
        // A system identifier that mentions a vocabulary is no public one.
        assert_eq!(
            of(r#"<!DOCTYPE story SYSTEM "docbook-like.dtd"><story/>"#),
            None
        );
    }

    // Feeds are data: an item's title, date, author and link are facts.
    #[test]
    fn a_feed_is_no_document_vocabulary() {
        assert_eq!(
            of(r#"<feed xmlns="http://www.w3.org/2005/Atom"><title>A</title></feed>"#),
            None
        );
        assert_eq!(
            of(r#"<rss version="2.0"><channel><title>A</title></channel></rss>"#),
            None
        );
    }

    #[test]
    fn a_vocabulary_is_told_past_a_long_head() {
        let notice = "x".repeat(20_000);
        let svg = format!(
            "\u{feff}<?xml version='1.0'?>\n<!-- {notice} -->\n<svg xmlns=\"http://www.w3.org/2000/svg\"/>"
        );
        assert_eq!(
            of(svg.trim_start_matches('\u{feff}')),
            Some(Vocabulary::Svg)
        );
        let docbook = format!(
            "<?xml version='1.0'?><!-- {notice} --><!DOCTYPE book PUBLIC \"-//OASIS//DTD DocBook XML V4.5//EN\" \"x.dtd\"><book/>"
        );
        assert_eq!(of(&docbook), Some(Vocabulary::DocBook));
    }

    #[test]
    fn a_head_with_no_root_names_none() {
        assert_eq!(of("<?xml version='1.0'?><!-- only a comment -->"), None);
        assert_eq!(of(""), None);
    }
}
