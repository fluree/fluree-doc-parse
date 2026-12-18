//! What of a record is read as text, and how a kind of record is told.
//!
//! A record says what it holds and not what it is for: `body` is prose,
//! `published_at` a date, `region` a code, and nothing in the notation tells
//! them apart. The consumer knows, from a mapping someone wrote for the kind
//! of record. This crate is told only the part that concerns reading: which
//! fields are text, in which order, and what the tracks are. The facts are
//! the consumer's to state.
//!
//! The types derive serde so a plan can be written as JSON (the CLI's
//! `--reading-plan`); the library defines no schema beyond that.

use crate::record::{Field, Record, Syntax};

/// What a content field's text is in the document.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ContentKind {
    /// The document's title: a `doco:SectionTitle` of level 1.
    Title,
    /// A heading inside the document: a `doco:SectionTitle` of level 2.
    Heading,
    /// Prose, one `doco:Paragraph` per paragraph of the value.
    #[default]
    Text,
}

/// A field that is text to read.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Content {
    /// The field's name ([`Field::name`](crate::Field::name)). A container
    /// names the fields inside it: `body` reads `body/p` too.
    pub field: String,
    #[serde(default)]
    pub kind: ContentKind,
}

/// What a track of a recording holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrackRole {
    /// What was said: captions or a transcript, read into speaker turns.
    Speech,
    /// The parts of the recording, each with a title: a bulletin's stories.
    Sections,
}

/// A track to read, and the field of its segments that holds the text.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrackRule {
    /// The track's name ([`Track::name`](crate::Track::name)), without the
    /// `Stratum:` its path and its table carry.
    pub track: String,
    /// The segment field holding the words, or the section's title.
    pub field: String,
    pub role: TrackRole,
}

/// How a record is read as a document.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadingPlan {
    /// Values that mean there is none. An export writes `null` or `N/A`
    /// into a field it has nothing for, and a field holding one is read as
    /// absent. The empty value always is.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub null_values: Vec<String>,
    /// The field holding the document's title (`DocumentInfo::title`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The field holding when the document was created.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<String>,
    /// The field holding when the document was last modified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<String>,
    /// The fields to read, in the order the document reads them. The order
    /// is the plan's and not the record's: a record that stores its body
    /// before its title is still a document that opens with its title.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub content: Vec<Content>,
    /// The tracks to read. Of those given as speech, the first the record
    /// holds words in is read and the others are not: captions and a
    /// transcript of the same recording are the same words twice. Sections
    /// cut the speech into parts, and a turn never runs across the start of
    /// one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tracks: Vec<TrackRule>,
    /// The kind's repeating groups, by the names their tables take
    /// (`authors/author`, `authors`, `AUTHORS`): the union a consumer
    /// gathered over the kind's records ([`groups`](crate::groups)), as
    /// [`tables`](fn@crate::tables) takes it. Each element read from a
    /// field inside a group states the occurrence it was read from
    /// ([`Element::group`](fluree_doc_model::Element::group)), of the groups
    /// this record shows and of these. XML shows a group only where it
    /// repeats, so a record holding one author shows no group of authors:
    /// named here, the group is stated there too, and every record of the
    /// kind says alike which author a field is of.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<String>,
}

impl ReadingPlan {
    /// Whether `value` means there is none: empty, or one of the plan's
    /// `null_values` ([`is_null`]).
    pub fn is_null(&self, value: &str) -> bool {
        is_null(value, &self.null_values)
    }
}

/// How a kind of record is told from any other.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Match {
    pub syntax: Syntax,
    /// The record's root: the root element of XML, the class of an asset.
    /// Any root when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    /// Fields a record of this kind always holds a value in. A container is
    /// held when a field inside it is, and a value that means there is none
    /// is not a value. An XML attribute qualifies its element and does not
    /// hold it: `<title lang="fr"/>` holds no `title` (name `title/@lang`
    /// to require the attribute).
    ///
    /// A root named `record` or `item` is shared by kinds that have nothing
    /// else in common, and JSON names no root at all. The fields a record
    /// must hold are what makes the match a recognition and not a
    /// coincidence.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required: Vec<String>,
}

impl Match {
    /// Whether `record` is of this kind, reading the `null_values` as
    /// absent.
    pub fn matches(&self, record: &Record, null_values: &[String]) -> bool {
        self.syntax == record.syntax
            && self.root.as_deref().is_none_or(|r| r == record.root)
            && self.required.iter().all(|required| {
                record
                    .fields
                    .iter()
                    .any(|f| reads(record.syntax, f, required) && !is_null(&f.value, null_values))
            })
    }
}

/// Whether `value` means there is none: empty, or one of `null_values`,
/// spaces aside on both. What a [`ReadingPlan`] and a [`Match`] read as
/// absent, for a consumer stating the same fields to read them alike.
pub fn is_null(value: &str, null_values: &[String]) -> bool {
    let value = value.trim();
    value.is_empty() || null_values.iter().any(|n| n.trim() == value)
}

/// Whether the field called `name` is the field `field` names, or under it.
///
/// A plan names `body` and means what `body` holds: the value, or the
/// values of the fields inside it when the source nests them.
pub(crate) fn is_field(name: &str, field: &str) -> bool {
    name == field
        || name
            .strip_prefix(field)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Whether `f` is read as the text of the field `field` names.
///
/// What [`is_field`] says, attributes aside: `<title lang="fr">Budget</title>`
/// is a title in French, not a title `fr` followed by a title `Budget`. An
/// XML attribute qualifies its element's value and is read as text only
/// where the plan names it, `title/@lang`.
pub(crate) fn reads(syntax: Syntax, f: &Field, field: &str) -> bool {
    f.name == field || (is_field(&f.name, field) && !is_attribute(syntax, f))
}

/// Whether `f` is an XML attribute, which its path's last step says.
fn is_attribute(syntax: Syntax, f: &Field) -> bool {
    syntax == Syntax::Xml
        && f.path
            .rsplit('/')
            .next()
            .is_some_and(|s| s.starts_with('@'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{json, xml};

    fn web() -> Match {
        Match {
            syntax: Syntax::Xml,
            root: Some("record".into()),
            required: vec!["id".into(), "title".into(), "body".into()],
        }
    }

    #[test]
    fn a_plan_reads_from_json_with_its_defaults() {
        let plan: ReadingPlan = serde_json::from_str(
            r#"{ "nullValues": ["null"], "title": "title",
                 "content": [{ "field": "title", "kind": "title" }, { "field": "body" }],
                 "tracks": [{ "track": "SUBTITLES", "field": "TEXT", "role": "speech" }] }"#,
        )
        .unwrap();
        assert_eq!(plan.content[0].kind, ContentKind::Title);
        assert_eq!(plan.content[1].kind, ContentKind::Text);
        assert_eq!(plan.tracks[0].role, TrackRole::Speech);
        assert!(plan.is_null(" null ") && plan.is_null("") && !plan.is_null("nul"));
        let again: ReadingPlan =
            serde_json::from_str(&serde_json::to_string(&plan).unwrap()).unwrap();
        assert_eq!(again, plan);
    }

    #[test]
    fn a_misspelt_key_is_an_error_and_not_a_silence() {
        let err = serde_json::from_str::<ReadingPlan>(r#"{ "nulValues": [] }"#).unwrap_err();
        assert!(err.to_string().contains("nulValues"), "{err}");
    }

    #[test]
    fn a_record_is_matched_by_its_root_and_its_fields() {
        let article =
            xml::read("<record><id>1</id><title>T</title><body>B</body></record>").unwrap();
        assert!(web().matches(&article, &[]));
        // The same root, another kind of record.
        let other = xml::read("<record><sku>1</sku><price>2</price></record>").unwrap();
        assert!(!web().matches(&other, &[]));
        // The same fields, another root.
        let item = xml::read("<item><id>1</id><title>T</title><body>B</body></item>").unwrap();
        assert!(!web().matches(&item, &[]));
        // Another notation.
        let json = json::read(r#"{"id": 1, "title": "T", "body": "B"}"#).unwrap();
        assert!(!web().matches(&json, &[]));
    }

    #[test]
    fn a_required_field_holds_a_value_and_may_be_a_container() {
        let absent =
            xml::read("<record><id>1</id><title>T</title><body>null</body></record>").unwrap();
        assert!(web().matches(&absent, &[]));
        assert!(!web().matches(&absent, &["null".into()]));
        let nested =
            xml::read("<record><id>1</id><title>T</title><body><p>B</p></body></record>").unwrap();
        assert!(web().matches(&nested, &[]));
        // Two fields that only begin alike are two fields.
        let apart =
            xml::read("<record><id>1</id><title>T</title><bodyguard>B</bodyguard></record>")
                .unwrap();
        assert!(!web().matches(&apart, &[]));
    }

    #[test]
    fn an_attribute_does_not_hold_its_element() {
        // An empty title in French holds no title.
        let empty =
            xml::read("<record><id>1</id><title lang=\"fr\"/><body>B</body></record>").unwrap();
        assert!(!web().matches(&empty, &[]));
        let titled =
            xml::read("<record><id>1</id><title lang=\"fr\">T</title><body>B</body></record>")
                .unwrap();
        assert!(web().matches(&titled, &[]));
        // Named, the attribute is required like any field.
        let lang = Match {
            required: vec!["title/@lang".into()],
            ..web()
        };
        assert!(lang.matches(&empty, &[]));
        // A JSON key opening with `@` is a key.
        let json = json::read(r#"{"title": {"@value": "T"}}"#).unwrap();
        let m = Match {
            syntax: Syntax::Json,
            root: None,
            required: vec!["title".into()],
        };
        assert!(m.matches(&json, &[]));
    }

    #[test]
    fn a_null_is_empty_or_listed() {
        let nulls = ["N/A".to_string()];
        assert!(is_null("  ", &nulls) && is_null(" N/A ", &nulls));
        assert!(!is_null("n/a", &nulls) && !is_null("0", &nulls));
    }
}
