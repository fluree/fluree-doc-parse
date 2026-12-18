# Media assets: AXF

```bash
fdoc convert episode.axf -f doco
fdoc convert episode.axf --reading-plan episode-plan.json -f md
```

AXF, the Asset eXchange Format, is what Avid's asset management exports an
asset as: a programme, an episode, a news story, with everything the archive
knows about it. It is XML by notation and a small database by content. This
reader turns it back into a [record](records.md): the asset's fields, its
repeating groups and its tracks, and, by a reading plan, into what the
recording is called and what was said in it:

```
Evening news

Good evening. The harbour bridge closes on Monday for six weeks.

How long is the detour?

About ten minutes.
```

The container is Avid's and is the same everywhere, so it needs no plan to
decode. What is in it is the archive's: the classes, the field names and the
tracks are the data model each site configures, and a track named
`EDIT_LOG` means something to one archive only. Which field is text and
which track is speech is therefore a plan's to say. With none, the reader
reads what every asset has.

Like a transcript, an asset is a flow: `page` is `0` throughout, `bbox` is
absent, and there is nothing to escalate.

## The container

```xml
<?xml version="1.0" encoding="utf-16"?>
<AXFRoot>
  <MAObject type="default" mdclass="PROGRAM">
    <GUID dmname="">a-100</GUID>
    <Meta name="MAINTITLE" format="string">Evening news</Meta>
    <Meta name="REGISTRATION_DATETIME" format="string">20260914183000</Meta>
    <Meta name="REMARK" format="string" />
    <StratumEx name="SUBTITLES">
      <Group orderidx="0" id="0">
        <Segment id="0" contentid="c-1" begin="1000" end="3500" />
        <Segment id="1" contentid="c-2" begin="5000" end="7500" />
      </Group>
    </StratumEx>
    <StratumEx name="CHAPTERS">
      <Group orderidx="0" id="0">
        <Segment id="0" contentid="s-1" begin="5000" end="20000" />
      </Group>
    </StratumEx>
  </MAObject>
  <MAObject type="default" mdclass="SUBTITLE_CUE">
    <GUID dmname="">c-1</GUID>
    <Meta name="SUBTITLES" format="string">Good evening.</Meta>
  </MAObject>
  <MAObject type="default" mdclass="CHAPTER">
    <GUID dmname="">s-1</GUID>
    <Meta name="NUMBER" format="string">1</Meta>
    <Meta name="CHAPTER_NAME" format="string">Harbour bridge closes</Meta>
  </MAObject>
  <MVAttribute type="AUTHORS" index="0" mdclass="PROGRAM" objectid="a-100">
    <Meta name="NAME" format="string">Anna Reyes</Meta>
    <Meta name="FUNCTION" format="string">12</Meta>
    <Meta name="PSEUDONYM" format="string" />
  </MVAttribute>
  <MVAttribute type="AUTHORS" index="1" mdclass="PROGRAM" objectid="a-100">
    <Meta name="NAME" format="string">Tom Okafor</Meta>
  </MVAttribute>
</AXFRoot>
```

- An `AXFRoot` holds `MAObject`s, each with a `GUID` and a class
  (`mdclass`). The **asset** is the object the others are about, wherever
  it is listed; its class is the record's root. It is an object no segment
  points at, and of those (an export can hold a caption whose segment was
  cut, a related clip) the one holding a track, else the one the most
  multi-valued attributes are about, else the first listed; ties go to the
  first listed.
- An object's `Meta` elements are flat fields, a name and a string value.
  An empty `Meta` holds no value and is no field: exports write every field
  of the class, most of them empty. An object written inside another is an
  object of its own, and the outer one's fields after it are still the
  outer one's.
- A `StratumEx` is a track: a timeline cut into `Segment`s, each with a
  `begin` and an `end` in milliseconds and, by `contentid`, the object that
  holds what the segment says. A track with no segment is not one the asset
  has. A segment whose `begin` or `end` is not a whole number of
  milliseconds has no place in time: it is left out, and the record's
  `warnings` (and so the document's, and the CLI's stderr) count them by
  track.
- An `MVAttribute` is one value of a multi-valued attribute: a group of
  `Meta` fields naming its object by `objectid` (an attribute written inside
  an object and naming none is that object's; one beside the objects naming
  none is the asset's). An attribute whose fields are all empty is no value.

So a caption is three things in three places: a segment on the caption
track, the object it points at, and that object's one field. The reader puts
them back together.

## Paths

| what | path | name |
|---|---|---|
| the asset's GUID | `GUID` | `GUID` |
| a field of the asset | `Meta:MAINTITLE` | `MAINTITLE` |
| a field of an attribute's value | `Attribute:AUTHORS[1]/Meta:NAME` | `AUTHORS/NAME` |
| a track | `Stratum:SUBTITLES` | (the track's name) |
| a field of a segment | `Stratum:SUBTITLES/Meta:SUBTITLES` | `SUBTITLES` |

An attribute's field is named by the attribute and the field: an attribute
often has a field called what a field of the asset is (a rendition's title), and
it is not a value of that one. The index is the file's; a value the file
does not number takes the first number from its place among the values of
its attribute on that object that no value the file numbers holds: two
values are never one row.

## Groups and tracks

As [tables](records.md#tables), an asset is:

- the root table, named by its class (`PROGRAM`): one row, the asset's own
  fields;
- a table per multi-valued attribute, named by its type (`AUTHORS`):
  one row per value, columns `AUTHORS/NAME`, `AUTHORS/FUNCTION`.
  Every attribute is a group, even when the asset holds one value of it;
- a table per track, named `Stratum:SUBTITLES`: one row per segment,
  with its `start_ms` and `end_ms` and the fields of the object it points
  at. A segment pointing at an object the export left out keeps its place
  in time and holds nothing.

## Sections and turns

A plan's `tracks` say which tracks to read:

```json
{
  "title": "MAINTITLE",
  "created": "REGISTRATION_DATETIME",
  "content": [{ "field": "MAINTITLE", "kind": "title" }],
  "tracks": [
    { "track": "SUBTITLES", "field": "SUBTITLES", "role": "speech" },
    { "track": "SPOKEN_WORD", "field": "TEXT", "role": "speech" },
    { "track": "CHAPTERS", "field": "CHAPTER_NAME", "role": "sections" }
  ]
}
```

- **Speech**: the segments' `field` values are captions, grouped into
  speaker turns the way a [caption file](transcripts.md#turns)'s cues are,
  each a `doco:Paragraph` with its start and end. Of several speech tracks,
  the first the asset holds words in is read: captions and a transcript of
  the same recording are the same words twice. Another that holds words
  too (captions in a second language) is not read, and a warning names it
  and the one read (on stderr from the CLI); a track of sections alike.
- **Sections**: each segment is a `doco:SectionTitle` with its times
  (its `time` in [JSON](../formats/json.md): a title is not speech, so it
  has no `turn`), level 2 under a title, level 1 without one, and what was said from its
  start to the next section's is its content. A turn never runs across the
  start of a section: the first words of a story are not the last of the
  one before.

Segments are taken in the order they play, not the order they were logged.

## Segment identity

Every turn read from a track carries the track's path, and its times are
not its identity: two voices in one caption are two turns under one timing
([A change of voice](#a-change-of-voice)). So each turn and each section
states the segments it was assembled from and its place among the track's
elements:

| JSON output | DoCO | value |
|---|---|---|
| `track_span.first_segment` | `doc:firstSegment` | integer: the segment its first words were read from |
| `track_span.last_segment` | `doc:lastSegment` | integer: the segment its last words were read from |
| `track_span.ordinal` | `doc:trackOrdinal` | integer: its place among the elements read from the track, from 1 |

A segment's number is its place in its track, from 1: the track table's
row `position` plus one. It is not its place among the segments that hold
text, nor among the segments in the order they play: a segment logged late
keeps its number, and a turn's first segment can then come after its last.
A section is one segment, its first and its last alike. Turns are counted
across the whole speech track, the sections that cut it into parts
notwithstanding, and sections across the sections track. Two voices in one
caption are two turns of the same segment, each with its own ordinal.

The segments are two properties and not one list: a JSON-LD array is a
set, and would not say which segment is the first.

## A change of voice

Broadcast captions name no speaker. What they mark is the change of one: a
line opening with a dash is another voice. The dash opens a new turn and is
left out of the text, on any line of a caption: `Are you coming?` over
`- Yes.` is two voices in one caption, and the second turn opens there,
under the caption's timing. A dash before a digit (a negative number) or
before another dash (a rule) marks nothing.

## With no plan

`default_plan` reads what every asset has, Avid's own fields that a site
does not rename: the title (`MAINTITLE`, also read as a level-1 heading),
when the asset was registered and last changed (`REGISTRATION_DATETIME`,
`MODIFICATION_DATETIME`), and what was said: a track whose segments each
hold one field and nothing else, which is what a caption or a transcript
line is, and of which more than half last some time. A marker (a locator)
is a point, its segment ending where it begins, so a track of markers is
not taken for speech even when each holds a single note; a track of
chapters holding a number and a title is not either. A track of chapters
holding its titles alone, each lasting, has the shape of captions and is
taken for them: an archive with one names its speech in a plan of its own.
The longest such track is the one read, and each other one is named in a
warning: an asset captioned in two languages reads one, and says which it
left. What an attribute says of a segment is beside the point: a caption
with a note on it is a caption.

The archive's own fields (a synopsis, a description) are read only by a plan
that names them. Avid's data model makes none of them mandatory, so no
default can count on one: `ABSTRACT` and `REMARK` are a site's own, and
`DESCRIPTION`, the one its common attributes name, need not be filled in.

## Detection

By content: XML whose root element is `AXFRoot`, past a declaration,
comments or a document type of any length, in any encoding a
[record](records.md#detection) is read in, whatever the file is called
with `--reading-plan`. With none, only in a file sent to the PDF reader
(named `.axf` or `.pdf`, named as no format a reader takes, or standard
input), and only once that reader has refused it as no PDF: a PDF it
salvages is read as one, and one it refuses past a limit is refused as
such. A file named as a format another reader takes (a web page,
delimited text, plain text, Markdown, a spreadsheet, …) goes to that
reader, as it did before records were. A
directory is scanned for `.axf`, plan or not. An `.axf` file that is not an AXF export is
read as an XML record, and needs a plan.

## Limitations

- One asset per file, chosen as [above](#the-container). An export of
  several unrelated assets is read as the first that holds a track.
- What a segment's object holds is read; nested groups inside a segment's
  attributes are cells of the segment's row, not tables.
- Times are the file's milliseconds. A timecode track or a frame rate is
  not interpreted.
- A segment's fields are those of the object it points at, repeated for
  each segment pointing at it; with a document's [memory
  budget](records.md#limitations), an export pointing thousands of segments
  at one large object is refused.
- Two values of an attribute the file numbers alike (`index="1"` twice) are
  two rows: the second takes the next number no other value has, and the
  record's `warnings` say so. An attribute written inside another is its
  own value, and the outer one goes on after it.

## Errors

`RecordError::Malformed` for a file that is not well-formed XML or not
text in its encoding, `RecordError::NotARecord` for an `AXFRoot` that holds
no object, `RecordError::TooLarge` for one that would take more than the
document's memory budget to read ([Records](records.md#errors)).
