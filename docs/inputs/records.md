# Records: XML and JSON

```bash
fdoc convert article.xml --reading-plan plan.json -f doco
fdoc convert ./exports/ --reading-plan plan.json --out-dir ./out
```

An export from a content system is a record: a news article as the fields
its publisher stores it under, a product as its attributes. Read as a file it
is markup with some prose in it. An extractor finds the markup as readily as
the prose, the offsets count escaped characters nobody sees, and the
publication date is one more string.

`fluree-doc-record` reads a record in two steps that are kept apart:

- **Decoding**: the notation (XML, JSON, or an [AXF media
  asset](media-assets.md)) into a `Record`, every field holding a value with
  the path the source keeps it at, and into **tables**: the view a mapping
  is written against.
- **Content assembly**: the fields a **reading plan** names as text, in the
  plan's order, into elements, each saying which field it was read from.

What a field *means* (a fact about the document under some property, a code
in some list) is not this crate's business. It knows no data model, no
property and no list: a consumer that maps records to a model applies its
mapping to the tables, and hands this crate only the part that concerns
reading.

Like a transcript, a record is a flow: `page` is `0` throughout, `bbox` is
absent, and there is nothing to escalate.

## An example

```xml
<?xml version="1.0" encoding="utf-16"?>
<record>
  <id>50417</id>
  <title>Harbour bridge closes for six weeks</title>
  <lead>Work starts on Monday.</lead>
  <body>The city confirmed the closure on Tuesday.
The detour adds about ten minutes.</body>
  <published>2026-09-14T07:15:40Z</published>
  <region>null</region>
  <authors>
    <author role="lead"><name>Anna Reyes</name></author>
    <author><name>Tom Okafor</name></author>
  </authors>
</record>
```

With this plan:

```json
{
  "nullValues": ["null"],
  "title": "title",
  "created": "published",
  "content": [
    { "field": "title", "kind": "title" },
    { "field": "lead" },
    { "field": "body" }
  ]
}
```

it reads as:

```
Harbour bridge closes for six weeks

Work starts on Monday.

The city confirmed the closure on Tuesday.

The detour adds about ten minutes.
```

and the DoCO graph's document node states `dcterms:title` and
`dcterms:created` from the fields the plan names. `id`, `region` and the
authors are in the record and in its tables, for a consumer's mapping to
state; the reader leaves them alone.

## Fields

Every element holding text is a field and so is every attribute, in
document order. A field has three parts:

| part | XML | JSON | what for |
|---|---|---|---|
| `path` | `/record/authors/author[2]/name` | `/authors/1/name` (a JSON Pointer) | one value, one path: where an element was read from |
| `name` | `authors/author/name` | `authors/name` | the same for every value of the field: what a plan and a table column use |
| `value` | the text, entities decoded | the string, escapes undone | as a person reads it |

A JSON key is written in a name as in its path, as a JSON Pointer
reference token: `~` as `~0` and `/` as `~1`. So a `/` in a name always
separates two keys: `{"a/b": "x"}` is the field `a~1b`, which a plan and a
mapping name so, and `a/b` is only ever the key `b` inside the key `a`. A
plan naming `a` does not read `a~1b`.

An XML path numbers a step only where the source has more than one of the
same name under one parent, as XPath counts them (from 1). A JSON number,
boolean or string is a field; `null` and an empty value are not. A JSON
number reads as the source writes it (`1.10`, `1e5`, an identifier past
2^53 or 2^64, `1e400`, which no floating-point number holds), not as a
floating-point number would print it. A JSON key written twice in one object
holds the value it is given last, in the place it was first written, as most
JSON readers do: one key, one field. An XML attribute is named with an `@`
(`authors/author/@role`); a namespace declaration is no field. The name
leaves the root out: every field is under it.

Names are written as the source writes them, **namespace prefix included**:
`<dc:title>` is the field `dc:title`, and the same element written
`<d:title>` with `d` bound to the same namespace is the field `d:title`.
The reader resolves no namespace, so a plan, a `Match` and a mapping name a
field with the prefix the records of the kind use.

A value is the element's text as written, its references resolved and its
ends trimmed. Runs of text a comment, a processing instruction or a CDATA
section splits are one value: `<t>AT<![CDATA[&]]>T</t>` is `AT&T`.

An element holding text of its own and elements too (**mixed content**: a
paragraph with a link in it) is a field whose value is all the text inside
it in document order, the children's and any CDATA included, as a person
reads it: `<p>The mayor <a href="u">Ada Lind</a> said yes.</p>` is `p` =
`The mayor Ada Lind said yes.`. Markup that breaks the text breaks the
value:

| inside a mixed element | in its value |
|---|---|
| an inline element: `a`, `abbr`, `b`, `cite`, `code`, `em`, `font`, `i`, `mark`, `q`, `s`, `small`, `span`, `strong`, `sub`, `sup`, `time`, `u` (by local name, any case) | nothing: part of the line, inside a word too |
| an empty element (`<br/>`) | a line break |
| any other element's start and end (`<p>`, `<div>`, an archive's own `<person>`) | a paragraph break |
| a blank line in the text | a paragraph break |
| whitespace, a single line break among it | one space |

Paragraphs are separated by one blank line, lines by one line break, and of
breaks that meet the widest is kept: `Intro<p>A</p><p>B</p>` is `Intro`,
`A` and `B` as three paragraphs, `Line one<br/>Line two` two lines. An
element of an archive's own schema inside a sentence reads as a block and
splits the sentence; reading a block as inline would fuse two paragraphs'
words. Its children stay fields too (`p/a` = `Ada Lind`, `p/a/@href` =
`u`), for a mapping that states what they say; a reading plan that reads
`p` does not read `p/a` again (see [The reading plan](#the-reading-plan)).
An element with only elements and whitespace in it is a container, and its
own fields are its children's.

## Tables

A record has the parts a workbook has, and `tables` shows it as one:

| table | name | rows |
|---|---|---|
| the record | its root (`record` for JSON, which names none); `~2` added when a group is called that too | one |
| a repeating group | the group's name: `authors/author` in XML, `authors` in JSON | one per occurrence, joined to the row it occurs in |
| a track | `Stratum:` and the track's name (media assets only); `~2`, `~3` added to a name already taken | one per segment, with `start_ms` and `end_ms` |

A column is named by the full field name, the group included
(`authors/author/name`), and a cell holds every value the field has in that
row: an element repeated with text alone (`<tag>a</tag><tag>b</tag>`) or a
JSON array of plain values is one column with several values. Every field is
in exactly one cell. A row carries its `position` (0-based, among the rows
of its table inside the same parent row) and the index of its `parent` row,
so a consumer can name an occurrence (`{$document}/contribution/{$position}`)
and link it to the row it belongs to.

What is a group:

- **XML**: an element that repeats under its parent and holds fields of its
  own, child elements or attributes. Above, `authors/author`.
- **JSON**: an array of objects, named by its key. An object inside an
  object is not a group: its fields are the record's, `meta/author`.
- **AXF**: every multi-valued attribute; see [Media
  assets](media-assets.md#groups-and-tracks).

Groups nest: a group inside an occurrence of another is a table whose
parent is that group's table.

Every table has its own name. A group's name is its field name, which a
mapping looks its cells up by, so where a group is called like the root (a
JSON key `record`, an XML `<item>` repeating inside the root `<item>`) the
root yields: its table is `record~2`, or the first `~N` no group holds.
`root_table(&record, &groups)` says what the root table is called; with the
same groups, the union over a kind, it is the same for every record of the
kind. Names are the source's, non-ASCII included: a consumer minting IRIs
from them encodes them.

`tables` takes time in proportion to the record: its fields' paths, names
and values, and its tracks' segments.

An XML element is only seen to repeat where it does: an article by one
author shows no group. `groups(&record)` returns the groups one record
shows; `tables(&record, &groups)` takes the union a consumer gathered over
several records of the kind, so every record of a kind yields the same
tables, an empty one where it holds no occurrence.

A group is named by the part of a field's name down to it, so a field
under many nested groups yields as many names, each holding the ones above
it: sixty levels of keys of 12 kB under arrays, a 750 kB file, make groups
of 22 MB. `groups_within(&record, &mut budget)` spends them on the budget
the record was read with, and refuses with `TooLarge` past it, as
`tables_within` does; a record from outside goes through it, not through
`groups`. Made, the set stays spent at `groups_footprint(&groups)`, and the
tables made from it, with the three copies of its names they make, are
spent on top of it: `read_within`, `groups_within` then `tables_within` on
one budget spend the record, its groups and its tables together, and the
caller spends nothing of its own. A caller holding more than the steps
made on its budget (the groups of several records, before their union, or
records read on other budgets) spends them itself, at
`groups_footprint(&groups)` and `record_footprint(&record)`, what each step
leaves spent.

## The reading plan

| key | type | what it says |
|---|---|---|
| `nullValues` | strings | values that mean there is none (`null`, `N/A`). A field holding one is read as absent. The empty value always is |
| `title` | a field name | the field holding the document's title (`dcterms:title`), on one line |
| `created`, `modified` | field names | the fields holding when the document was created and last changed (`dcterms:created`, `dcterms:modified`), read as dates |
| `content` | `[{ field, kind }]` | the fields to read, in the document's order. `kind` is `title` (a level-1 `doco:SectionTitle`), `heading` (level 2) or `text` (paragraphs, the default). A title or a heading names its own value: it opens no `doco:Section`, and the fields read after it are not its section's (a plan reads every group's titles before their other fields as readily as after) |
| `tracks` | `[{ track, field, role }]` | for [media assets](media-assets.md#sections-and-turns): the tracks to read, `speech` or `sections` |
| `groups` | group names | the kind's repeating groups, by their tables' names (`authors/author`, `authors`, `AUTHORS`): the union a consumer gathered over the kind's records, as `tables(&record, &groups)` takes it. An element read from a field inside one states its [occurrence](#group-occurrence), where this record holds it once too |

A plan's order is the document's and not the record's: a record that stores
its body before its title is still a document that opens with its title. A
field named in `content` that holds nothing is skipped; a container names
the fields inside it (`body` reads `body/p` too, and not `bodyguard`). An
XML attribute qualifies its element's value and is not its text:
`<title lang="fr">Budget</title>` read as `title` is the title `Budget`,
for `content`, `title`, `created` and `modified` alike. A plan that wants
the attribute names it, `title/@lang`. A
field of a group reads every occurrence, in the record's order. A field
inside one that the same `content` entry reads is not read again: `body`
reads a paragraph with a link in it as the paragraph, whose value holds the
link's text, and not the link after it; `body/p/a` reads the link.

A misspelt key is an error, not a silence. The CLI reads the plan from
`--reading-plan`; a library caller builds a `ReadingPlan` (it derives serde
for convenience, and the crate defines no other schema).

## Paragraphs

A content field is split into paragraphs at its blank lines, a line break
inside one being a wrap. Where it has no blank line, every line is a
paragraph: that is how an export writes prose it holds in one field. A title
or a heading is collapsed onto one line.

## Dates and typed values

`created` and `modified` are read from the forms exports write:
`20260914183000` and `20260914` (a media asset manager's), `2026-09-14
18:30:00` (a database's), and ISO 8601 as written, fraction and zone
included. A date is a day of the calendar (`20230230` is none, 29 February
is one in a leap year only), a time a time of the clock (no hour 24, no
leap second 60, as in XML Schema), and what follows the seconds a fraction
and a zone (`Z` or `±hh:mm`, at most 14 hours off) and nothing else. A
field holding no date leaves the document's date unstated and adds a
warning (on stderr from the CLI).

The same normalization is public for a consumer stating fields under typed
properties: `values::moment(&str)` gives ISO 8601, and `values::typed(&str,
datatype)` gives a value as a literal of an XML Schema type, checked and
normalized, or `None` for a value that is not of its type: a value a store
would refuse, or hold under the type without being of it. It is total over
the types it knows:

| types | a value is | given as |
|---|---|---|
| `date`, `dateTime`, `time` | as above; a `date` may carry a zone | ISO 8601 |
| `dateTimeStamp` | a `dateTime` with a zone | as written |
| `gYear`, `gYearMonth`, `gMonthDay`, `gDay`, `gMonth` | `2026`, `2026-09`, `--02-29`, `---14`, `--09`, a zone allowed; a month of the year, a day of the month | as written |
| `duration`, `dayTimeDuration`, `yearMonthDuration` | `P1Y2M3DT4H5M6.5S`, `-PT1H`; days and times only, years and months only | as written |
| `integer` | any size | canonical: no `+`, no leading zero |
| `long`, `int`, `short`, `byte`, `unsignedLong`, `unsignedInt`, `unsignedShort`, `unsignedByte`, `nonNegativeInteger`, `positiveInteger`, `nonPositiveInteger`, `negativeInteger` | an integer within the type's range | canonical |
| `decimal` | digits with at most one point, no exponent | as written |
| `double`, `float` | finite in the type (`1e39` is a `double`, not a `float`) | as written |
| `boolean` | `true`, `false`, `1`, `0` | `true` or `false` |
| `string`; `normalizedString`; `token`; `language` | any text; no line break or tab; nor two spaces in a row; a language tag | trimmed |
| `anyURI` | no space or control character | as written |
| `hexBinary`, `base64Binary` | pairs of hex digits; base64 in groups of four | as written |

Any other datatype, an XML Schema type not listed or one that is not XML
Schema's, is `None`: a value is stated under a type only where it is known
to be of it.

## Matching a kind of record

A consumer with several mappings tells which applies by a `Match`: the
syntax, the root (any when absent), and the fields every record of the kind
holds a value in. `match.matches(&record, &null_values)` is the test. A
root named `record` is shared by kinds with nothing else in common, and JSON
names no root: the required fields make the match a recognition and not a
coincidence. A required field is read as a plan reads one: a container is
held when a field inside it is, and an XML attribute does not hold its
element (`<title lang="fr"/>` holds no `title`; require `title/@lang` for
the attribute).

`is_null(&value, &null_values)` (and `ReadingPlan::is_null`) says what a
plan and a match read as absent: the empty value, or one of the null
values, spaces aside. A consumer stating the same fields uses it to read
them alike.

## What every output carries

Every element read from a record has:

- `provenance`: `xml` or `json` (`axf` for a media asset), and `evidence`
  `declared`: the class is what the plan says its field is;
- `source_path` in the JSON output, `doc:sourcePath` in the DoCO graph:
  the path of the field it was read from. Its text is that field's value as
  a person reads it, or one paragraph of it, with its whitespace normalized
  (runs of it one space, a title on one line): a mention found in the text
  is found in the field with the same words, not always the same spaces;
- `source_field` in the JSON output, `doc:sourceField` in the DoCO graph:
  the field's name (`body`, `authors/author/name`), what the plan and a
  mapping call it, so a consumer showing the element beside its field need
  not derive the name from the path;
- `group` in the JSON output, `doc:groupName` and `doc:position` in the
  DoCO graph, when its field is inside a repeating group: the occurrence it
  was read from ([Group occurrence](#group-occurrence)).

The document's title and dates go where every reader puts them, on the
document node (`dcterms:title`, `dcterms:created`, `dcterms:modified`).
The document node states the record's notation too, `doc:recordSyntax`
(`xml`, `json` or `axf`), and what the record says it is, `doc:recordRoot`:
the name of an XML record's root element, the class (`mdclass`) of a media
asset. A JSON record names no root, and its document states none. Both are
evidence of the kind of record a document was read from, for a consumer
choosing the mapping to read it with.

### Group occurrence

A path tells two authors' fields apart, but each notation writes it its
own way: the second author's name is `/record/authors/author[2]/name` in
XML, counted from 1 and numbered only where the element repeats, and
`/authors/1/name` in JSON, counted from 0 and always numbered. So every
element read from a field inside a repeating group states the occurrence
it was read from, the same in every notation:

| JSON output | DoCO | value |
|---|---|---|
| `group.name` | `doc:groupName` | the group, as `tables` names it: `authors/author`, `authors`, `AUTHORS` |
| `group.position` | `doc:position` | the occurrence's place, counted from 1 within the occurrence enclosing it, each enclosing occurrence's place before it: `2`, `2.1` |

Only the innermost group is stated, and its position carries the rest:
`2.1` is the first occurrence of the inner group inside the second
occurrence of the outer one. It is the row the field is in among the
[tables](#tables), its `position` plus one, through each `parent` row up to
the record's. A position is a string, a place and not a number. An
occurrence holding no value is not counted, as it is no row: in
`{"m": [{}, {"v": "B"}]}` the `v` at `/m/1/v` is occurrence `1`, so a
position can be less than the index its path writes. Every
element read from the field states it, each paragraph of a long value
among them; a field outside every group states none, and neither does
what a track holds.

The groups stated are those the record shows and those the plan names in
`groups`. An XML element is seen to repeat only where it does, so an
article by one author shows no group of authors: a plan naming
`authors/author`, as a consumer gathered it over the kind, has that author
stated as occurrence `1` all the same, and every record of the kind says
alike which author a field is of. A JSON array of one object is a group of
one in any case.

A group is a name, and its occurrences are counted as its table's rows
are. A JSON array of arrays of objects (`{"m": [[{"v": 1}, {"v": 2}],
[{"v": 3}]]}`) is one group, `m`, whose occurrences are counted through
both arrays in the path's order: `1`, `2`, `3`, as its table holds three
rows. The inner arrays have no name of their own to state, so no level of
the position stands for them.

```json
{"title": "Harbour season",
 "episodes": [{"title": "Docking", "guests": [{"name": "Lena Holt"}]},
              {"title": "Storms", "guests": [{"name": "Omar Diaz"}, {"name": "Lena Holt"}]}]}
```

read with `episodes/guests/name`, states `episodes/guests` and `1.1` for
Lena Holt in the first episode, `2.1` for Omar Diaz and `2.2` for Lena Holt
in the second.

## Detection

A file is a record by its content, after any byte order mark and
whitespace: XML if it opens with `<`, JSON if it opens with `{` and then,
whitespace aside, a key's `"` or the `}` of an empty object. A file opening
with `{` and anything else (an RTF file opens `{\rtf1`) is no record. A
file opening with `[` and then an object's `{`, a string's `"` or the `]`
of an empty array is JSON too, and is refused for what it holds, a list
and not one record ([Limitations](#limitations)). So is a file opening with
`[` and a number or a literal (`[1, 2]`, `[null]`) when the whole file is a
JSON array: an INI section opens alike (`[1]`), so such a file is read to
its end, or to its first character that is no JSON, to tell the two apart.
One opening with `[` and anything else (an INI file's `[section]`) is no
JSON.

XML is read up to its root element and no further, past a declaration,
comments, processing instructions and a document type with its internal
subset, however long they run: an AXF export is XML whose root is `AXFRoot`
([media assets](media-assets.md#detection)), and a file whose root or
document type declares a **document vocabulary** is a document, never a
record, whatever its fields: XHTML, SVG, MathML, DocBook, TEI, JATS, DITA,
Office Open XML and OpenDocument parts, XSLT and XML Schema. A vocabulary is
told by the root's namespace or the document type's public identifier, never
by the root's local name (a content system may name its root `article` or
`book`), `html` aside: a root or a document type named `html` makes a web
page, so an HTML5 page opening on `<!DOCTYPE html>` without its `<html>`
tag is one. Feeds (Atom, RSS) are records. `root_name(&bytes)`
says what an XML file's root is called, read as `sniff` reads, for a
caller that tells a record from an HTML fragment by it (`fdoc` does, on
standard input with a plan). `sniff(&bytes)`
answers `Sniffed::Record(syntax)` or `Sniffed::Document(vocabulary)`, and
`read` takes the same decision on the same bytes: a file sniffed as a
record is read as one (or refused for what it holds), and one sniffed as a
document or as nothing is `RecordError::NotARecord`. Telling a file costs
a few kilobytes, whatever its size, and time in proportion to its prolog:
`sniff` decodes as it goes and makes no copy of the file. A file whose XML
declaration names an 8-bit encoding (`ISO-8859-1`, `windows-1252`) costs
one pass over its bytes besides, to tell whether they are ASCII, or UTF-8
despite the declaration (below).

The bytes are read in their encoding, told in this order: a byte order mark
(UTF-8, UTF-16 either way); with none, UTF-16 when the first or second byte
is zero (exports from Windows systems are UTF-16 as often as not); else the
encoding the XML declaration names (`<?xml version="1.0"
encoding="ISO-8859-1"?>`, `windows-1252`, any label the WHATWG Encoding
Standard knows); else UTF-8, as XML and JSON both say. The declaration is
read at the start of the file, whitespace aside. UTF-32 is refused.

Two declarations are set aside, the bytes plainly not being what they say
(the file was re-saved and kept its declaration): one naming UTF-16 in a
file of 8-bit bytes, and one naming a single-byte encoding (`windows-1252`,
`ISO-8859-1`) over bytes that are valid UTF-8 and not all ASCII. The file is
read as UTF-8, and the second is said in the record's `warnings`. A
declaration of ASCII (`US-ASCII`) over a byte above 0x7F is an error, not
`windows-1252` as the WHATWG maps the label; so are a declaration of an
encoding the reader cannot decode (`ISO-2022-KR`, which the WHATWG maps to
`replacement`), of `x-user-defined`, and of one it does not know. Bytes that
are not text in the encoding (Latin-1 accents in a file that declares
nothing, so is UTF-8) are `RecordError::Malformed`, never a value with its
letters replaced, and the error says what named the encoding: the byte
order mark, the declaration, or nothing. `decode_strict(&bytes)` is that reading;
`decode(&bytes)` is the same with what cannot be read replaced, for a look
at the head of a file.

`fdoc convert` reads an `.xml` or `.json` file as a record only with
`--reading-plan`, since those extensions name data of every kind and only a
plan says which fields are text. Without one, every input `convert` read
before it read records is read as it was, with the same output and exit
code: a web page or delimited text named `.xml` or `.json` is read as one,
and so is standard input holding a record that reads as a page (an
`<htmlBody>` field, a `<table>`). A file sent to the PDF reader (named
`.pdf`, or named as no format a reader takes, or standard input no reader
names) is given to that reader first: it salvages a header after a
prefix, a truncated file, objects with no header, which no test of the
bytes foretells. A PDF it refuses past one of its limits (its pages,
memory, work, or a bound of its own) is refused as before, with the flag
that raises the limit. Only what it refuses as no PDF is looked at as a
record: a media asset is read by its default plan, an XML or JSON record is an error, and
a file in a document vocabulary is said to be what it is. What `convert`
refused or never looked at may now be read: a directory scan lists `.axf`
files (a directory holding a PDF and one is two inputs, which need
`--out-dir`), an e-mail's media asset is read under
`--parse-attachments`, and a note on stderr counts a directory's `.xml`
and `.json` files left out; see [`convert`](../cli/convert.md#inputs). A
file whose signature names its format (a PDF, a DOCX, …) is read as that
format whatever its name, with a plan too. The error is
told from the file's head (its root, or its opening `{`), before the record
is read: a large export given with no plan costs the reading of its bytes,
not their decoding. With the option, a directory is scanned for `.xml` and
`.json` too, and standard input opening like a record is one. One plan
applies to every input of the run, and to the `.xml` and `.json` files an
e-mail carries when `--parse-attachments` converts them. A media asset in the
run (an `.axf` file, or one an e-mail carries) is read by that plan too,
not by its default one: when it finds no text in the asset, the note on
stderr says the run's plan was applied to it, and the asset reads by its
default plan in a run of its own. A directory holding
only `.xml` and `.json` files, with no plan, says to give one; one holding
other documents too converts them, and says on stderr how many `.xml` and
`.json` files it left out for want of a plan.

Standard input has no name, so with a plan its content says what it is.
It reads as a web page, and is read as HTML, when it opens with an HTML
doctype, or when it is markup holding an `html` or a `table` element in
its first kilobyte: an HTML fragment, a `<table>`, or a `<body>` or a
`<div>` holding one. A tag name counts whole (`<htmlBody>` and
`<tableOfContents>` are a record's fields), and markup in a CDATA section
or a comment does not count: a record carrying HTML as a field's text is a
record. Standard input opening like an XML record whose root is no HTML
element (`<story>`, `<item>`) is read as a record even when it holds a
`<table>`; one whose root is an HTML element (`<article>`, `<div>`) and
that holds one is read as HTML, and a note on stderr says the plan was not
applied to it. Standard input opening like a record that no reader takes
is refused with no plan, with a word on how to give one. A media asset is
recognised by its root whatever its name (with no plan, where no reader
takes it), and has a default plan. An `.xml` file or standard input in a document
vocabulary is never a record: an XHTML page is read as a page (as an
`.xhtml` file is: in the encoding its byte order mark or XML declaration
names, else the charset its `<meta>` declares), and a file in another
vocabulary (an SVG drawing, a DocBook book) is refused, saying what it is,
as an input that failed (exit code 1).

This routing is a library's, `fluree_doc_read::route`, which `fdoc` calls
for every input but those `fluree_doc_read::detect` names a message, an
image or an XPS document, read by their own readers first. It sends a
transcript, a web archive and a format no reader reads to their reader (or
their refusal), plan or not: a program reading files with the crates sends
a record where `fdoc` does. Giving a file to the PDF reader first, with no plan, is
`fdoc`'s, as are the reading plan and the messages that point to
`--reading-plan`.

## In Rust

```rust
use fluree_doc_model::budget::{Budget, MAX_WORK};

let record = fluree_doc_record::read(&bytes)?;           // XML, JSON or AXF, within Budget::default()
let groups = fluree_doc_record::groups(&record);          // no limit
let tables = fluree_doc_record::tables(&record, &groups);
let plan: fluree_doc_record::ReadingPlan = serde_json::from_str(plan_json)?;
let read = fluree_doc_record::read_document(&record, &plan);
// The same on one document's budget: each step spends what it makes on
// top of what the steps before it left spent, the record first.
let mut budget = Budget::new(64 << 20, MAX_WORK);         // or Budget::default(): --max-memory
let record = fluree_doc_record::read_within(&bytes, &mut budget)?;
let groups = fluree_doc_record::groups_within(&record, &mut budget)?;
let tables = fluree_doc_record::tables_within(&record, &groups, &mut budget)?;
let read = fluree_doc_record::read_document_within(&record, &plan, &mut budget)?;
// read.elements, read.info (title, created, modified), read.warnings
// (the plan's, and what the reader left out or set aside: record.warnings)
```

`Budget::default()` is `fdoc`'s: the memory limit in effect on the thread
(`budget::limited_to`, `--max-memory`), 2.5 GiB by default, or what
`budget::within` leaves. A step refused leaves the budget as it found it,
so a caller reading many records on one budget (the records of a kind)
goes on from what it had. A caller that drops what a step made and goes
on gives it back with `Budget::free_blocks`, at `record_footprint` or
`groups_footprint`.

## Limitations

- One record per file. A JSON array of objects is a batch, and which record
  a document is about is not something a reader can decide; it is refused.
- No markup inside a value: an XML field holding XHTML is read as its text,
  the children's included (mixed content, above), not as a document with
  headings and lists.
- No namespace resolution: a field is named with the prefix the source
  writes.
- No schema: a field is whatever the source writes, and two kinds of record
  that share a root are told apart by a consumer's `Match`, not here.
- XML, a media asset included, nests at most `xml::MAX_DEPTH` (256)
  elements deep, libxml2's default limit; JSON at most `json::MAX_DEPTH` (126) arrays and objects, the
  reader stopping one level short of serde_json's own limit so that a file
  too deep is said to be so. Both are `RecordError::TooDeep`. A record is a
  form a few levels deep, and every field carries the path of the elements
  above it.
- Reading a record is held to the document's budget
  (`fluree_doc_model::budget::Budget`, [Limits](../reference/limits.md#a-records-blocks)),
  by estimate: `read_within(&bytes, &mut budget)`, or `Budget::default()`
  for `read`, whose memory is `--max-memory` (2.5 GiB unless set). The
  limit is absolute, the same for a file of any size, and the caller's
  `bytes` are not in it. `read_document`, `groups` and `tables` build from
  the record as much again, in proportion to what they read (`groups` in
  proportion to its names, which nest: see [Tables](#tables)):
  `read_document_within`, `groups_within` and `tables_within` spend what
  they build on the budget the record was read with, on top of it. A
  record a person maps is kilobytes to a few megabytes and takes a few
  times its bytes; a file past the limit is millions of empty elements, a
  list of a million numbers, markup that multiplies itself (kilobyte names
  at every level of a deep tree, long keys over a long array), or one
  value of hundreds of megabytes, and is refused with `TooLarge` instead
  of taking gigabytes.

  **Blocks and units.** The reader and the builders spend the budget
  block by block (`Budget::spend_block`), at what the allocator takes for
  each block (`budget::block_footprint`), and give back each block they
  free: their fields, paths and tables are structures of their own, whose
  every block they know before they ask for it. The elements of the
  document are spent as every reader's are, at the budget's unit costs
  (an element 2 KiB, a byte of its text 12 B), which cover what writing
  them takes in any output after; a document of 200,000 one-line fields
  takes about 400 MiB of the budget for its elements. Read, a record stays
  spent at `record_footprint`, a set of groups at `groups_footprint`: what
  a step held on the way and freed is given back when it returns.

  **What is enforced.** Every allocation the reader and the builders make
  that grows with the input is charged to a budget *before* it is made (but
  the few named below), at the estimate below, and the record is refused as
  soon as the budget passes the limit. That
  covers the text decoded from
  a file that is not UTF-8 (charged at the most the decoder may write for
  its bytes, then settled to the block it made); what telling the file
  takes (the label of its encoding and the warning quoting it, the words
  of its head, a few kilobytes at most, charged at their bound while the
  head is told); every element, attribute, run of text, name and
  path of the parsed XML, and quick-xml's own list of the names of the
  elements open, whose growth for the next start tag is charged before
  quick-xml reads it; every value and key of the parsed JSON, the text
  copy its numbers are set aside from, and serde_json's buffer for escaped
  strings (charged at three times the longest one), and the error it
  stops with when the budget refuses a value (256 bytes set aside while it
  reads); every object, value and
  segment of an AXF export; every group's name, the set of groups a caller
  holds while its tables are made, the steps a field's path is told in,
  and every field, element, table, row and cell; where each field sits
  among its groups' occurrences, and each element's group and position
  (spent at the text cost, as DoCO writes them); every
  warning that quotes the record; and the message of a refusal for
  malformed text (a kilobyte, set aside while the text is read). An error
  quotes at most 80 characters of a name or a token, whatever its length:
  the reader checks that an end tag closes the element last opened itself,
  against where that element's name is in the text, rather than let
  quick-xml copy both names into its error, so an end tag of megabytes
  costs the refusal a few hundred bytes. Copies are few: an
  attribute's value and a JSON string are moved into their field, not
  copied again; a field is read a paragraph (or, for a title, a run of
  words) at a time and never copied whole; a warning quotes at most 80
  characters of a name or a value. Grouping captions into turns
  charges every block as it allocates it and gives back every block it
  frees (`fluree_doc_transcript::caption_turn_spans_within`), so a caption
  shaped to cost far more than its length (a voice tag every few bytes,
  words of one letter) is refused while it grows.

  **What is not.** The charge is an estimate of the block the allocator
  takes, not a measure, and the limit bounds the estimate, not the
  process. One estimate covers the two allocators a Linux build links:
  glibc's `malloc`, and musl's (mallocng), which static builds use. Each
  string and list is charged the larger of their two blocks: glibc's (its
  size and an 8-byte header rounded up to 16, 32 at least; from 128 KiB,
  the pages it may map it in) and mallocng's, at the most mallocng 1.2.5
  gives it whatever it has served before: the slot of its size class for
  the size and a 4-byte header, the class above for an even class it
  serves from the odd one while little used, 16 bytes more past 2 KiB,
  and the pages of its own mapping from 12 KiB; for a block of 10.9 to
  26 KB, the pages of the largest block of its class, since mallocng keeps
  a group of one slot mapped for such a block when it sees its class
  allocated and freed again and again, and serves a smaller block of the
  class from it (a quarter larger than its slot at most); and from 131,052
  bytes, which mallocng maps on its own, the pages of the block, its
  headers and 4,080 bytes more, the most it may start the block into its
  mapping, which `realloc` keeps when it grows the mapping (a page more).
  The two agree on small blocks; from 157 bytes to 128 KiB mallocng's slot
  is about half again as large (1.5015 times glibc's block at the most,
  for 5,437 to 5,448 bytes), so the estimate errs high under glibc there,
  and past it by a page a block. `fluree_doc_model::budget::block_footprint(n)`
  is that estimate for an `n`-byte allocation, for a caller spending what
  it keeps beside a record on the same budget. A list is charged at the capacity it grows to, the block it
  leaves held with the new one while the items move across. A hash table
  is charged at the block std's table takes for its buckets, the old
  table and the new one both while it grows; a row's map of cells at its
  first node and, past eleven cells, at a node every five. Not modelled:
  other allocators (jemalloc, mimalloc), what an allocator keeps beyond
  the blocks it hands out (freed blocks it holds on to, a mallocng group's
  free slots and header, glibc's arenas), all of which the resident memory
  counts; and a block shrunk where it is by `realloc`, which mallocng may
  leave in the slot of the class above its new size: the readers shrink
  none (a value kept shorter than the block it was built in is copied
  at its length). One allocation is not charged: telling whether a label opening
  a caption names a speaker copies it and lists its words, 40 characters
  at most, freed at once.
  Rendering is not counted in blocks: what `fdoc convert` writes
  (JSON-LD, Markdown, text) is built from the elements after the library
  has returned them, and is covered by the unit costs the elements were
  spent at (12 bytes a byte of text), as for every reader. A caller using
  `read_document`, `groups` and `tables` without a budget has no bound
  past reading.

  **Measured.** On Linux, release build, one document's budget of 256 MiB
  (`Budget::new(256 << 20, MAX_WORK)`), through the library alone
  (`read_within` then `read_document_within` by the default plan, or
  `groups_within` then `tables_within`, each on that one budget), 57
  inputs shaped to cost the most for their size, under glibc 2.43 and
  under musl 1.2.5 (a static `x86_64-unknown-linux-musl` build): two
  figures as a share of the limit, the peak of the blocks the allocator
  took (read from its own headers: glibc's chunk, mallocng's slot, the
  pages of a block mapped on its own), and the peak resident memory of the
  process with its memory before reading (3 MB under glibc, 1 MB under
  musl) and the input's bytes taken away. The ranges are over runs of the
  same build.

  | input | outcome | blocks, glibc | resident, glibc | blocks, musl | resident, musl |
  |---|---|---|---|---|---|
  | JSON, 60 levels of keys of 1 kB and 2,000 keys at the bottom (79 kB) | refused while building tables | 0.905 | 0.905 | 0.985 | 0.986 |
  | JSON, 10 levels of keys of 10 kB and 500 keys at the bottom (104 kB) | built | 0.940 | 0.939 to 0.940 | 0.985 | 0.984 to 0.986 |
  | JSON, 60 levels of keys of 100 bytes and 20,000 keys at the bottom (215 kB) | refused while reading | 0.750 | 0.750 | 0.796 | 0.796 |
  | JSON, 60 levels of keys of 200 to 400 kB, each under an array (12 to 24 MB) | refused while finding its groups | 0.962 to 0.966 | 0.963 to 0.967 | 0.963 to 0.966 | 0.962 to 0.966 |
  | JSON, 30,000 to a million arrays nested 10 to 100 deep (6 to 23 MB) | refused while reading | 0.902 to 0.912 | 0.897 to 0.907 | 0.902 to 0.912 | 0.918 to 0.930 |
  | XML, one element of 2 M attributes (25 MB) | refused while reading | 0.965 | 0.933 to 0.984 | 0.801 | 0.794 to 0.797 |
  | XML, one and three million elements of three attributes (22 and 66 MB) | refused while reading | 0.957 | 0.857 to 0.859 | 0.844 | 0.759 to 0.761 |
  | AXF, 300,000 values of attributes of as many names (23 MB) | refused while reading | 0.924 | 0.827 to 0.843 | 0.861 | 0.804 to 0.806 |
  | AXF, 200,000 tracks of one segment (21 MB) | refused while building tables | 0.843 | 0.810 to 0.811 | 0.812 | 0.810 to 0.811 |

  No input's blocks passed the limit under either allocator, and neither
  did the resident memory: at most 0.984 of it under glibc and 0.986 under
  musl. At the least limit each is built within, the 23 inputs under 3 MB
  that are built at all (one is too deep) peaked in blocks at 0.75 to 0.988
  of it under glibc (median 0.88) and at 0.72 to 0.999 under musl (median
  0.84), an AXF export of three objects aside, built within 14 kB, most of
  it the bound on what telling its head may take. The estimate is tight
  for musl's slots, and errs high under glibc where mallocng's are larger:
  JSON keys of 100 bytes nested 60 deep, whose names are 6 kB, are built
  within a third more than glibc alone would need. A malformed file whose
  error would quote a name or a token of 10 MB (an end tag closing nothing
  or another element, an element never closed, a token that is no JSON
  number) is refused at 0.60 of a limit of 16 MiB at most, and one of 1 MB
  at 0.002 of a limit of 1 MiB, its message a few hundred bytes. Earlier
  sweeps, not run again on this build, read values of 100 to 250 MB as an
  attribute, an element's text, a JSON string or a key, and captions of
  millions of voice tags or one-letter words, at no more than 0.983
  resident.
  Time is linear in the attributes of an element: one XML element of
  200,000 attributes (2.3 MB) reads in 0.2 s, one of 600,000 (6.6 MB) is
  refused for its memory in 0.3 s.
  A test (`tests/peak_memory.rs`) counts the blocks the allocator takes,
  read from its headers, for the same shapes, and `groups_within` then
  `tables_within`, on one budget of 16 MiB and, for groups of 55 to 86 MB
  and 128,500 keys, of 256 MiB, and the malformed files above,
  and fails past 1; it checks first that the blocks a busy allocator
  hands out (a class mallocng sees bounce, a mapped block grown by
  `realloc`) are within the estimate: under glibc by
  `cargo test`, under musl by `cargo test --target
  x86_64-unknown-linux-musl --test peak_memory`. The library's own tests
  count the estimate's blocks for each reader, for decoding, for telling
  the head and for the tables, at every limit around the least each shape
  is read within.
- An entity a document declares in its own type (`<!ENTITY co "Acme">`) is
  not expanded: `&co;` is kept as written, and the predefined entities and
  character references beside it are resolved.

## Errors

`RecordError::Malformed` for a file that is not well-formed (an unclosed
element, two roots, invalid JSON) or not text in its
encoding (above), its message quoting at most 80 characters of a name or
a token of the file (an encoding's label aside, a kilobyte at most), `RecordError::NotARecord` for one that is and holds no
record (no element, a JSON value that is not an object, an AXF export with
no asset, a document in a document vocabulary), `RecordError::TooDeep` for
XML (a media asset included) nested past `xml::MAX_DEPTH` or JSON past `json::MAX_DEPTH`, refused at
the first level too deep, `RecordError::TooLarge(TooLarge)`
for a record that would take more than its budget, refused as the
reader passes it: the budget's `TooLarge`, also the error's `source()`,
naming the limit passed (`TooLarge::limit()`, `TooLarge::max()`), so that
`fdoc` says which flag raises it (`record too large: blocks of memory past
the 64 MiB of memory a document may take (raise it with --max-memory)`).
An error or a warning quoting the file (a name, a value that is not a
date, the encoding a declaration names, an AXF index or stratum) escapes
the control characters and the bidirectional controls it quotes (`\n`,
`\u{1b}`, `\u{202e}`), so a name cannot reorder or break the message
around it.
