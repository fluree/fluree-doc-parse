# Changelog

## Unreleased

## 1.1.0 - 2026-12-31

More kinds of files are read, and the pictures inside them. The changes in
full, with what each asks of a consumer, follow this summary.

**New inputs:** EPUB books; web archives (`.mht`); Outlook's `winmail.dat`;
GIF, BMP and WebP images; XML and JSON records by a reading plan, and AXF
media assets; and audio and video.

**Audio and video** are read by a Gemini model in `vlm` mode, long recordings
included. Without a model, speech is read from a recording's subtitles, or
heard on your machine by Whisper, and OCR reads the text a video shows
(`--on-screen`). Whisper needs a build with the `whisper` feature, which the
prebuilt binaries do not have. Whisper and OCR of a video's frames need an
ffmpeg you install, 5.1 or later.

**Pictures can be described.** With `--describe-images`, the configured model
writes a short paragraph on each picture that is not text. Off by default.

**OCR reaches more.** The pictures in PPTX, OpenDocument and EPUB files and in
web archives, and more of those on XPS pages, are figures now, and the `ocr`
and `vlm` modes read the text in them, as they do a DOCX's. In
`deterministic` mode they are listed as unread.

**Also:** Gemini by an API key as well as on Vertex AI; legacy text that
declares no encoding read in the one it is in; superscripts, subscripts and
equations in DOCX; invoice line items and other PDF tables with few rules;
PDF tables with figures set close together, columns in pairs, or more than one
heading line; and small hostile Office files that no longer hang or abort
their reader.

**Before you upgrade from 1.0.0**, look for the entries marked "Output
changes", and for these:

- A DOCX's raised and lowered digits are written as superscripts and
  subscripts (`10⁴`, not `104`).
- So is every power and note number on a PDF line that draws no spaces, as
  most made with TeX do not. Only the first on the line was.
- In `--format json`, a media asset's section titles carry their span as
  `time`, not `turn`.
- Some public Rust items changed. `Turn`'s times are in `turn.span`;
  `fluree_doc_image::is_big_tiff` and `fluree_doc_cli::detect` are gone; and
  `fluree_doc_ooxml::relationships`, `Package::relationships` and
  `PartNames::resolve` return a `Result`. `ParseWarning` has a new field,
  `time`: build one with `ParseWarning::new`.

### All changes

- Pictures are described on request: `fdoc convert --describe-images`
  (`--describe-language`) sends each picture that is not text to the
  configured model reader and places its answer, a short paragraph, after
  its figure as a `doc:Description`, with a `doc:descriptionReadings` entry
  for each one written; an answer dropped is said on stderr. A bare image,
  the pictures a DOCX, an XLSX, a PowerPoint deck (PPTX or 97-2003), an
  OpenDocument file, an EPUB, a web archive or an e-mail places, those
  attached to an e-mail (with `--parse-attachments`), those an XPS page
  draws as figures, and a PDF's figures and images, cut from the page's
  render, are described; a scanned page, a picture under the floor a model
  is sent (48 × 400 pixels) or thinner than 48 pixels once shrunk, or one
  that is text is not, and a picture drawn several times is sent once. One
  document sends at most 64 pictures and 32 MiB, each shrunk to 768 pixels on
  its long side, at the lowest media resolution and thinking level the model
  takes; the prompt is `describe-image-v1`. Descriptions are written in
  English unless `--describe-language`
  (`describe::Options::language`) names a language. Works in any mode;
  without a reader configured, or with `--no-escalate`, the flag is an error
  that says so. Without the flag no output changes. The library makes no
  call: `fluree_doc_image::describe` plans the requests, supplies the prompt
  and settles the answers (`settle`, `place`), through a `Describer` a
  caller implements; `fluree_doc_pdf::describe::plan` picks a PDF's
  figures, and `Analysis::figures` lists them. `ImagesRead` carries the
  readings (`descriptions`). A description does not make its page read: a
  page nothing read stays listed in `doc:unreadPages`. What is taken for
  text, and the measurements, are in `docs/design/image-description.md`.
- A Gemini 4 model (`gemini-4-carbon`, `-neon`, `-hydrogen`) is asked to
  think by `thinkingConfig.thinkingLevel`, as Gemini 3 is, in an
  escalation as in a description. It was sent `thinkingBudget: 0`, which
  the provider calls deprecated on Gemini 4 and maps to a level with a
  warning: Gemini 4's thinking cannot be turned off.

- A recording's speech can be heard on the machine by Whisper, with nothing
  sent anywhere: `fdoc convert talk.mp3 --transcribe whisper
  --whisper-model ggml-small-q8_0.bin`, in a build with the `whisper` feature
  (off by default; it builds whisper.cpp, and needs cmake and a C++
  compiler). Unset, `--transcribe` keeps the model where one is configured
  and called, in mode `vlm`, and picks Whisper elsewhere where
  `whisper.model` is set; `FDOC_TRANSCRIBE` and `transcribe` in the config
  set it too. `tools/whisper-assets/fetch.py` fetches the pinned models and
  the voice activity detector (`whisper.vad`). The language Whisper tells
  from the opening, and keeps for the whole recording, is said on stderr
  (`--whisper-language` names it), and picks the subtitles where the container
  declares none. The output has a model's shape, with no speaker and no
  shots, provenance `asr`; `doc:transcriptionReadings` gains `engine` and
  `language`. What was doubtful is noted (`DoubtfulSpeech`), and sound past
  `whisper.max_minutes` (four hours) is not heard. The library is
  `fluree-doc-speech` (`SpeechEngine`) and `fluree_doc_media::hear`
  ([why, and seven models measured](https://github.com/fluree/fluree-doc-parse/blob/main/docs/design/speech-engines.md)).

- The text a video shows is read on the machine too, beside Whisper or
  subtitles: `--on-screen` (or `--split=frames`) has OCR read the frames
  ffmpeg decodes, in mode `ocr` or above, each text one element timed from the
  first frame that shows it to the last (`fluree_doc_media::merge_screen_text`).
  Where nothing can read it `--on-screen` is an error, and without the flag
  `PictureNotRead` says it was not read. A flag that can do nothing for a
  recording says so ([what reads what](https://github.com/fluree/fluree-doc-parse/blob/main/docs/inputs/audio-video.md#what-reads-what)).

- A recording past one inline request is read all the same with `--mode vlm`,
  in this order: uploaded through the Gemini API's Files API (with an API key
  only; 2 GB at most, deleted once read, and said on stderr, `--quiet` or
  not, if it could not be), else cut at its keyframes into videos of their
  own (`fluree_doc_media::segment`), else its sound cut into parts and its
  frames read as pictures (`split`, `read_split`). Nothing is decoded but the
  frames and a sound no model takes: MP4, MOV, 3GP, Matroska, WebM, AVI, FLV
  and transport streams are written again around their packets, edit lists,
  delays and the rotation of a video filmed upright kept, and an AIFF of PCM
  is sent as WAV (`sendable`). The answers go on one timeline; a part with no
  reading is left out and noted with its time (`PartNotRead`, `time` in
  `doc:parseWarnings`: `ParseWarning::time`). `fdoc convert` takes
  `--split[=segments|frames]`, `--no-split`, `--no-upload` and
  `--max-part-seconds N`. How frames were chosen is in `doc:frameReadings`,
  what decoded a sound in `decoder`.

- A recording's speech is read from its subtitles where they say what is
  spoken, in every mode and with no model call
  (`fluree_doc_media::subtitles`): a `.vtt` or `.srt` named for it beside it,
  else a text track of its container (MP4 `tx3g` and `wvtt`; Matroska and
  WebM SubRip, ASS, SSA and WebVTT) in the speech's language, neither forced
  nor partial. `--transcript auto|subtitles|model` and `--subtitles FILE`
  choose, and `--on-screen` still asks the model for a video's picture. The
  reading is recorded in `doc:subtitleReadings`, its turns of provenance
  `subtitles`; subtitles that may be the wrong ones are noted
  (`SpeechLanguageUnknown`, `PartialSubtitles`, cues past the recording's end
  dropped as `PastDuration`). In a folder, the subtitle files no recording is
  read from are named and counted in the summary. Bitmap subtitles,
  CEA-608/708 captions and TTML are not read.

- Of a recording's several sound tracks one is read and sent: the one its
  container marks as the default, else the first. `--audio-track N` and
  `--audio-language LANG` choose, and `-v` lists them.

- What must be decoded, a video's frames and a sound no model takes (AC-3,
  DTS, WMA), is by an ffmpeg the user installs, 5.1 or later, run as a
  bounded subprocess (`fluree-doc-ffmpeg`) and never shipped
  ([why](https://github.com/fluree/fluree-doc-parse/blob/main/docs/design/ffmpeg.md)). It is found at `FDOC_FFMPEG`, `media.ffmpeg`
  or on `PATH`; `media.ffmpeg` is read from the user's own config alone, and
  a folder's `.fdoc/config.toml` naming one is said not to be followed.

- `fdoc` reaches Gemini on the Gemini API (Google AI Studio) with an API key
  as well as on Vertex AI with a service account's key: `fdoc config gemini
  --api-key-file <file>` names a file holding the key
  (`escalation.gemini.api_key_file`; the config never holds the key
  itself), or, with no
  credential file in the config, `GEMINI_API_KEY` gives it. A file the
  config names always wins over the variable, so a key set in a shell for
  other tools never moves a Vertex AI deployment onto a service with other
  terms; a config naming both files is refused, and `fdoc config gemini`
  removes the other when it sets one. The key is sent in the
  `x-goog-api-key` header, never in the URL, and replaced by `[redacted]` in
  any message that quotes it. Both services are sent the same
  `generateContent` body, which the Gemini API's pages document field for
  field (checked 2026-12-18), and a recording is held to the same 20 MB
  request. A request the service refuses now says what it said
  (`INVALID_ARGUMENT: …`), not only its status, and `--verbose` prints the
  tokens each document's requests were billed (`usageMetadata`: prompt,
  response, thinking).

- Audio and video are read (`fluree-doc-media`, `fdoc convert talk.mp3`) by
  one call to a multimodal model, the library making none: WAV, AIFF, MP3,
  AAC, FLAC, Ogg, MP4/M4A/MOV/3GP, Matroska/WebM, AVI, MPEG transport and
  program streams, FLV and ASF are recognised by their content
  (`fluree_doc_read::Kind::Media`; not a HEIF, AVIF or WebP image, a short
  text that happens to open with sync bytes, or a UTF-16 text) and their
  containers read, without decoding and against hostile lengths, for their
  duration (none where it is stated as zero; a chained Ogg file's links
  added up), tracks and codecs. `request` gives the media type Vertex AI
  lists for it (AIFF, which it lists none for, is refused there and
  rewrapped as WAV by `sendable`), a named prompt
  and a JSON schema within Vertex's structured-output subset, and refuses a
  recording past one inline request (20 MB, base64 included), an hour of
  audio or 45 minutes of video; `place` reads the answer, dropping and
  counting in `doc:parseWarnings` each entry that does not hold (one stating
  a field twice included; an answer stating a list twice is refused), and
  puts speech (turns, by the transcript reader's `utterance_turns`), the
  text on the screen (`doc:onScreen`) and, with `--describe-shots`, each
  shot (a timed `doc:Description`) on one timeline, the reading recorded as
  a `TranscriptionReading` in `Notes::transcriptions`
  (`doc:transcriptionReadings`): a record of its own beside
  `DescriptionReading`, as one call makes a whole recording's elements and
  names no figure. `Sent` gains `duration_ms`, written `duration_ms` as
  `start_ms` and `end_ms` are, what audio and video are billed by. `fdoc`
  sends a recording to the configured Gemini model with `--mode vlm` alone,
  or reads the answer from `--tier-results` (`<stem>_media.json`); a run of
  recordings alone needs no OCR assets for either. In any other mode, which
  sends nothing, with no model configured or with `--no-escalate`, a
  recording that neither its subtitles nor Whisper gives the speech of (both
  above) is refused saying what to set, and an e-mail's recording
  attachment is listed as not converted, with why. A `media` fuzz target
  reads both halves.
- `fdoc convert` on a folder holding recordings that nothing set up can read
  (no `--mode vlm`, subtitles or Whisper) exits 1: each is refused, saying how
  to have it read, and the other files are converted. They were skipped, and the run exited 0.
- The element model can say what a model wrote about a picture or a stretch
  of a recording, and place more than speech in time, for the readers that
  will describe images and read audio and video. A `doc:Description`
  element (`Element::description`, `Element::describes`) holds a model's
  description of a figure or a shot: in the text projection as its own block
  at its place, with no marker, told apart by its kind, its provenance and a
  `DescriptionReading` in `Notes::descriptions` (model, prompt, what was
  sent, why an answer was dropped; a dropped one is said by
  `Notes::summary`, on stderr and in the Markdown and XHTML comment, as an
  unread page is, and is not in the graph). DoCO writes it as a `doc:Description`
  node with `doc:describes` to the figure's nodes and `doc:provenance`, and
  the readings as `doc:descriptionReadings`; Markdown as a quote labelled
  `*Description:*`; XHTML as `<p class="doc-description">`. Time is one
  `TimeSpan`, which a `Turn` holds and `Element::time` holds for what is not
  speech, with `Element::on_screen` for text shown on the screen
  (`doc:onScreen`). A turn's fields are now `turn.span.start_ms` and
  `turn.span.end_ms` (`Turn::new`); its JSON is unchanged, and so is every
  output of a document without these elements, but a media asset's JSON and
  XHTML and an escaped `"` (both below).
- XHTML's `data-speaker` and `data-figure` escape a `"` in the name they
  hold (`&quot;`), which ended the attribute.
- A media asset's section titles carry their span as `time`, not as a
  `turn` with no speaker: a turn is speech. In `--format json` a section
  title's `"turn": {"start_ms": …, "end_ms": …}` is now
  `"time": {"start_ms": …, "end_ms": …}`; a consumer that took every
  element with a `turn` for speech no longer counts the titles. XHTML
  writes the span on the heading (`data-start-ms`, `data-end-ms`), as on
  every other element placed in time. DoCO, Markdown and the text are
  unchanged.
- An XML file whose name says nothing of it (none, or an extension no reader
  takes: `.svg`, `.rss`, `.xsd`) that opens with an XML declaration or a
  first element of XML's (closed at its end: told, in a file past 128 KiB,
  by its first and last 64 KiB, which are all that is decoded,
  `fluree_doc_text::is_xml_at_ends`, so that one with no declaration whose
  prolog or first start tag runs past 64 KiB is not taken for XML), or one
  typed `application/xml` under such a name, is read as text with its tags
  (`fluree_doc_read::detect`), in the encoding its declaration names
  (`fluree_doc_text::decode`, `fluree_doc_model::charset::xml_encoding`) and
  in UTF-16 by its mark or its first tag; it went to the PDF reader, which
  refused it as a corrupt PDF. One whose root is `html` is read as a web
  page, as before. An `.xml` file, XML on standard input and a media asset
  are records', read as before (`--reading-plan`, `fluree_doc_read::route`),
  an `.xml` file and a media asset typed `application/xml` or `text/xml`
  too: an XML media type names no reader
  (`fluree_doc_read::Kind::by_media_type`), as `.xml` names none, and
  `application/xhtml+xml` makes a web page of neither, nor of an Office
  document saved as XML. An Office document saved as XML (Word 2003's, a
  flat Office package, a flat OpenDocument file) is refused by name, as
  Excel 2003's is, wherever it is named or given, `.xml`, standard input and
  an XML or XHTML type among them, each by the instruction in its prolog
  (not one a comment cites) or the name of its root in the namespace the
  root declares, whatever its prefix (a `package` or a `document` of another
  namespace is a record's or text), its start tag read to its end, within
  64 KiB; a web page Word saved, whose head holds a `<w:WordDocument>` of
  settings, is read as a page, as before, and neither a stylesheet that
  writes WordML nor a page that names `progid="Excel.Sheet"` is refused.
- An XML file read as text keeps its tags throughout
  (`fluree_doc_text::is_markdown`). Two lines of path patterns
  (`**/target/**`), taken for bold, or a link in a comment had it read as
  Markdown, which dropped the tags of some of its blocks and ran their lines
  together. A path's pattern or a power (`2**3**2`) is no longer taken for
  bold in any text.
- Text marked as UTF-8 and then marked as UTF-16 (`EF BB BF FF FE`), or
  whose first tag past the UTF-8 mark is in UTF-16, is decoded in UTF-16
  (`fluree_doc_text::decode`), as detection already read it. It was decoded
  as UTF-8: the UTF-16 mark came out as two replacement characters and every
  character past ASCII was lost. A second UTF-8 mark is still a character.
- `winmail.dat` (TNEF, `application/ms-tnef`), what Outlook sends a message
  in rich text as, is read as a `.msg` is: its header where it has one, its
  body and its attachments (`fluree_doc_email::Format::Tnef`). In an e-mail,
  `--parse-attachments` follows it for the files it holds.
  Its 8-bit strings and its HTML body are decoded as a `.msg`'s are, the
  code page the stream states (`attOemCodepage`) before those its
  properties name.
- A `.msg` whose body is in compressed RTF alone is read from it
  (`fluree_doc_email::Body::Rtf`, `fluree_doc_rtf::parse_within`); it was
  read as having no body.
- An Outlook message's attachment it names and does not hold, and a body whose
  RTF does not read, are said in a warning (`Email::left_out`). A
  `winmail.dat` cut short or damaged is read as far as it goes and says what
  it does not hold, of a message attached whole in it too. A property of a
  type whose length the format does not say ends what is read of its list,
  and the rest of the list is said, not the message refused; in a recipient,
  every recipient after it is said lost with it. Of a message, with what the
  messages attached whole in it leave out, the first 20 things are said and
  the rest counted (`and 980 more`), its own body that does not read first,
  each message attached whole named by the first 100 characters of its
  subject.
- A message attached whole in a `.msg` or a `winmail.dat` is spent from the
  message's budget as it is read, at what it comes to in the `.eml`s it is
  written into: its body, a file, or the message itself, that does not fit is
  left out, said in `Email::left_out`, before more of it is read. A message's
  own body is read before the files it carries, so what it forwards takes what
  the body leaves. An RTF body read for its text gives back what its elements
  spent once the text is made (`fluree_doc_model::budget::Budget::released`),
  and the text is spent before it is made (`fluree_doc_model::doco::text_len`,
  the length of `to_text`'s string without making it), then made in a string
  of that length (`fluree_doc_model::to_text_into`).
- GIF, BMP and WebP images are read, on their own or placed in a document,
  as PNG, JPEG and TIFF are and under the same limits (`fluree_doc_image`,
  `fluree_doc_pdf::image::Format`). Of an animated GIF the first frame is
  read, with a warning on stderr; an animated WebP is refused. The configured
  model is sent a GIF or a BMP as a PNG, of no more pixels than a page is
  rendered with (`--max-render-pixels`): a larger one is reduced to fit them,
  as a page is drawn at the scale that fits, and `--verbose` says so. What
  decoding, reducing and making that PNG hold, up to 24 bytes a pixel, is
  charged to the document's memory (`--max-memory`) while it is made, and the
  PNG's size to the 512 MiB of images one document sends. A GIF or BMP logo,
  listed `UnsupportedFormat` until now, is listed, and counted on stderr, as a
  PNG one is. `fluree_doc_image::may_decode` tells from its header whether an
  image may be decoded, `fitted_size` the size it is reduced to for a number
  of pixels, and `reduced` reduces it (an area average).
  `fluree_doc_image::is_big_tiff` is gone: `Format::sniff` tells a BigTIFF.
- MHTML web archives are read (`fluree_doc_email::mhtml`, `fdoc convert
  page.mht`): the page a browser, Word or Excel saved in one file, by the
  HTML reader, as its `.html` would be, and a frameset's frames in its
  place. An archive used to be read as a message; it is told from one by its
  content, whatever its name (`fluree_doc_read::Kind::Mhtml`), and
  `fluree_doc_email::Format::sniff` no longer takes one for an `.eml`. Its
  page is the part `start` names, else the first HTML part no other sets in a
  frame; one in XHTML is read as XML means it, and one that holds no text is
  said to on stderr. The pages held that a page read links to are read after it
  and after a frameset's frames, or in the place of a frame that shows links
  alone (Excel's sheet tabs, a menu). Each part of a frameset, or of a page
  with no text, that nothing read shows or opens (a hidden sheet) is named on
  stderr and in `Reading::left_out`, now a `Vec<String>`. A web page or delimited text named `.mht` is read as what it
  is. A page, in an archive or not, whose `<meta>` declares
  `x-user-defined` is read as Windows-1252, as a browser reads it, not as
  private-use characters.
- **Output changes (web archives):** an image a page of an `.mht` draws
  (`<img src>`, an SVG `<image>`) is a `doco:Figure` as an EPUB page's is,
  its text its `alt`, its id `figure-0-<n>`, `n` counted through the archive
  past any id a page names itself; its image is listed as media and read as a
  DOCX picture's is (OCR, `--ocr-words`, `--tier-results`, a model), the text
  read after the figure, or listed in `doc:unreadImages`. Its source names a
  part of the archive by `Content-Location` (from the page's `<base>` where
  it has one, else from where the page was saved) or by `cid:`, and a frame's
  source and a link to another page are found so too, whichever of the ways
  to write one address each uses (`%20` or a space, a host's case, `./`, a
  Windows path). A source naming no part is a figure
  whose image is not in the file, never fetched or opened. The part is read
  once however many times it is drawn, its format told from its bytes.
  `fluree_doc_email::mhtml::Archive` gains `media`, `media_bytes` and
  `media_head`, and borrows the archive. `fdoc dev render-routed` writes the
  images as `<stem>_m<n>.png`.
- What `fdoc` writes to a terminal about a file is printed escaped: each
  control character (C0, DEL, C1) and each invisible format character that
  reorders or hides text (U+061C, U+180E, U+200B, U+200E, U+200F, U+2028–U+202E,
  U+2060–U+2064, U+2066–U+206F, U+FEFF, U+FFF9–U+FFFB, the tags
  U+E0000–U+E007F) reads `\u{1b}`, `\n`, `\0`, `\u{202e}`, as Rust's
  `char::escape_debug` writes it, and every other character as it is
  (accents, any script, quotes, a backslash in a Windows path). An EPUB or
  OpenDocument image path is percent-decoded, so `%1b` in one put an ESC on
  the terminal. Covered: every line the CLI writes to stderr (warnings,
  notes, errors, `--verbose` timings, the readers' messages it quotes,
  clap's errors, which quote the arguments a shell glob filled with file
  names, and every panic's message), and the reports `triage`, `config`,
  `render` and `dev` write to stdout (`triage` escapes each column and keeps
  its tabs; `dev conform --json` escapes with JSON's `\uXXXX`, surrogate
  pairs for the tags). Not covered: the converted document and `forms`'
  JSON, written as they are where the user sends them, and the PDF reader's
  `FDOC_*_DEBUG` trace lines, a developer's switch. The escaping is for
  reading, not reversible: a name holding the characters `\u{1b}` prints as
  one holding an ESC. clap's errors are written without colour. A directory
  that cannot be read is an error, where it was a panic, and the `dev`
  commands that read a path (`probe`, `gaps`, `leading`, `timings`,
  `render-pages`, `render-routed`, `weights`, `glyphs`) exit 1 where it
  cannot be read. A config file whose
  TOML does not read is said on one line, `path: line L, column C: why`,
  where the parser's message of several lines quoted the line at fault;
  `fdoc config set` refusing a value says why, by the key, without a
  position.
- **Output changes (XPS):** a picture on an XPS page that no crop of the
  page is cut from (one beside a page's own picture, one a page of text
  holds outside its routed regions, any on a page read as text) is a
  `doco:Figure` where it is drawn, its text its path's
  `AutomationProperties.Name` (else `HelpText`), its id
  `figure-<page>-<n>`; its image part is read whole as a DOCX picture's is
  (OCR, `--ocr-words`, `--tier-results`, a model), the text read after the
  figure, or listed in `doc:unreadImages`. Such pictures were left out
  without a word before. A page that is a picture, and a raster region of a
  page of text, are read as they were. `fdoc dev render-routed` writes
  their crops as `<stem>_m<n>.png`. `fluree_doc_xps::PageImage` gains
  `alt`; `fluree_doc_xps::place_figures` places pictures as figures with
  their `Media`.
- **Output changes (EPUB):** an image a book's page draws (`<img src>`, an
  SVG `<image>`) is a `doco:Figure` after the paragraph, list item or table
  holding it, its text its `alt`, its id `figure-0-<n>`, `n` counted through
  the book past any id a page names itself (`<figure data-figure>`); its
  image is listed as media, by the part its source names
  relative to the page, and read as a DOCX picture's is (OCR,
  `--ocr-words`, `--tier-results`, a model), the text read after the figure,
  or listed in `doc:unreadImages`. A book's images were left out before. A
  source naming anything outside the package (a URL, `file:`, a path
  climbing above its root) is a figure whose image is not in the file, never
  read; a `data:` image, or one the page hides, is no figure.
  `fluree_doc_epub::Epub` gains `media`, and `parse_package_within` reads an
  opened package; `fluree_doc_html::parse_with_images_within` reads a page
  with the images it draws.
- **Output changes (OpenDocument):** a picture in an `.odt`, `.ods` or
  `.odp` is a `doco:Figure` where it is read (after the paragraph it is
  anchored to, after the table whose cell holds it, in a slide's order, on a
  sheet by its cell), its text its description (`svg:desc`) else its title
  (`svg:title`), its id `figure-<page>-<n>`; its image is listed as media and
  read as a DOCX picture's is (OCR, `--ocr-words`, `--tier-results`, a
  model), the text read after the figure, or listed in `doc:unreadImages`.
  Pictures were left out before. A chart's or an embedded object's
  replacement image is one, and so is a picture in a text box whose text
  is not read (in a table's or a sheet's cell, among a sheet's shapes or
  in a group of them); a table's or a text box's preview image, a header's
  or footer's logo, a comment's or a slide's notes' picture is not; a
  footnote's picture is a figure with its note; a linked image is a figure
  whose image is not in the file.
  `fluree_doc_odf::parse_package_within` reads an opened package within a
  budget with its pictures (`Odf`); `fluree_doc_xlsx::GridSheet` gains
  `figures` (`GridFigure`), placed by `grid_elements`;
  `fluree_doc_ooxml::href_part` and `PartNames::href` resolve a relative
  URI reference to a part, never to anything outside the package.
- **Output changes (PPTX):** a picture on a slide (`p:pic`) is a
  `doco:Figure` where the slide places it, its text the picture's
  alternative text (`descr`, else its `title`, as a DOCX picture's) and its
  id `figure-<slide>-<n>`, `n` counted through the deck; its image is listed
  as media, as a DOCX's is: with `fdoc convert --mode ocr` (or `--ocr-words`,
  `--tier-results`, a model in `vlm` mode) the text read in it follows the
  figure, and with nothing to read it, it is listed in `doc:unreadImages`
  (`NotRead`) and in the summary of what the output is missing. A deck's
  pictures were left out before. A picture an `mc:Fallback` repeats for the
  choice it stands in for is listed once; one linked to a file outside the
  package (`r:link`) is a figure listed as not in the file; a picture filling
  a shape or a background is decoration, and not listed.
  `fluree_doc_pptx::parse_package_within` gives a deck's elements,
  information and pictures from an opened package, `read_media` and
  `read_media_head` their bytes.
- EPUB is read (`fluree-doc-epub`, `fdoc convert book.epub`): the spine's
  XHTML pages in reading order, each by the HTML reader, within the book's one
  budget; title, creators (at most 256) and dates from the package document.
  Pages of the spine that are not read (an SVG page, one the archive does not
  hold) are said in a warning, and a book whose pages are encrypted is refused
  as such. It is recognised by its `mimetype` whatever its name
  (`fluree_doc_read::Kind::Epub`), so a caller of `fluree_doc_read::read`
  reads it without a change. `fluree_doc_ooxml::Package::read_bytes_within`
  reads a part's bytes within the document's budget, as `read_within` reads
  its text.
- An `.xhtml` page is read as XML means it (`fluree_doc_html::xhtml`), and so
  are an EPUB's: `<title/>` or `<script src="…"/>` no longer takes in the rest
  of the page, a CDATA section is text, and an entity the document type
  declares is its value. A page in UTF-16 without a byte-order mark is decoded
  by its XML declaration, and one in another encoding by the one that names,
  where it has no `<meta>` charset.
- New crate `fluree-doc-read`: a file's format told from its bytes, and
  from its name or declared media type where they cannot tell (`detect`,
  `Hint`, `Kind`, `refusal`), and every format not laid out as pages read
  by its reader (`read`, `read_with`, `read_any`). It is the routing
  `fdoc convert` reads its inputs by, moved out of the CLI, so a library
  caller sends a file to the reader `fdoc` does. Records are told there
  too (`route`, `Route`): where a file goes once records are looked for,
  to the record reader, to an XML document vocabulary's, or to its kind's,
  with a reading plan given or not; the reading plan and the reading of a
  record stay the caller's. `fdoc`'s behaviour is unchanged. `Kind`,
  `Hint`, `Options`, `Reading`, `ImagesRead` and `ReadError` are
  `#[non_exhaustive]`: a hint is built by `Hint::named` and
  `with_media_type`, options by `Options::default().with_comments(…)`.
  A `ReadError` has no source (its message says its cause);
  `ReadError::limit_passed` gives the bound a document passed.
- `fluree_doc_cli::detect`, hidden and kept for the fuzz targets, is gone:
  the `detect` target calls `fluree_doc_read::detect` and `refusal`, and
  `fluree_doc_cli::dispatch` for where a file goes, the PDF reader given
  it first where no plan is given.
- Text with no byte-order mark that is not UTF-8 and declares no charset
  (plain text, CSV and TSV, SubRip, a web page without a charset) is
  decoded in the legacy encoding its text shows it is in, guessed by
  chardetng (`fluree_doc_model::charset::decode_undeclared`), rather than
  always as Windows-1252: Cyrillic, Greek, Arabic and CJK text no longer
  comes out garbled, nor Polish or Czech text of a few paragraphs. Western
  European text, Icelandic and Dutch among it, and text that shows too
  little, reads as before: another Latin alphabet is taken only where more
  of the text's words read as one of its languages' than as one Western
  language's, and Vietnamese only where three of the four letters
  Windows-1252 lacks (`ă`, `đ`, `ơ`, `ư`) show.
- Small hostile `.docx`, `.pptx`, `.xlsx`, `.xls`, `.rtf`, `.xps` and
  `.msg` files that made their reader abort or run for seconds are read, or
  refused as too large ([Limits](https://github.com/fluree/fluree-doc-parse/blob/main/docs/reference/limits.md)).
- What an Outlook message holds that does not read is left out and said in
  a warning, the rest of the message read. Its 8-bit text is read in the
  page of the language it states where its declared code page does not
  read it, the message's strings deciding together, and where it declares
  none. Its HTML body, where the message names no code page for it, or one
  unknown, is read in the charset its `<meta>` declares, else in the page
  its 8-bit strings are found in; where no string past ASCII tells (a
  message of Unicode strings), in the page it declares for them, or in its
  language's where that is Windows-1252; it was read as Windows-1252,
  unless valid UTF-8. Under UTF-16 the same, unless its bytes show UTF-16
  from their first character, and under US-ASCII, Latin-1 or Windows-1252
  valid UTF-8 and its `<meta>` come first. Code pages 51949 (EUC-KR) and
  38598 (Hebrew) are read.
- An HTML file, and an Outlook message's HTML body, that declares UTF-8 in
  its `<meta>` and of which UTF-8 reads next to nothing (a page in
  Windows-1252 saved under a template's `<meta charset="utf-8">`) is read as
  declaring nothing: an HTML file in Windows-1252, a message's body in the
  page its strings are found in, where most of its accented letters were
  U+FFFD; so is one of Windows-1250 whose capitals read as letters of
  another script (`ÓŁ` as `ӣ`). Only a `<meta>` tag declares a charset, the
  first that declares one known and fitting: `charset=` in a page's text, or
  in a description, declares nothing, nor does a tag in a comment.
  `iso-2022-kr` and the other labels of
  the `replacement` encoding declare nothing, where they made the page one
  U+FFFD, and `x-user-defined` is read as Windows-1252.
- An RTF comment that names no author no longer takes the author of the
  comment before it.
- An `.xls` workbook's sheets of one name are each read for itself, where
  the last was read for all.
- An `.eml` header of many parameters is read in one pass, where 80,000 of
  them, in a 949 KB file, took 13 s.
- For library callers: `fluree_doc_ooxml::relationships` and
  `Package::relationships` return a `Result`, and `PartNames::resolve`
  takes the document's `&mut Budget` and returns
  `Result<MediaSource, TooLarge>`; `fluree_doc_email::Email` has a new
  public field, `left_out`, and `parse_attachments_of` returns it beside the
  files, as a pair; `fluree_doc_ooxml::short_name` and
  `fluree_doc_html::decode_or` are new.
- XLSX: a number format that asks for more decimals than the 30 Excel's
  Format Cells dialog offers no longer panics the reader, or spells its
  zeros into every cell it styles. Such a format is read at 30 decimals, and
  one that pads with more than 255 integer zeros, or quotes more than 255
  characters of text on either side of its digits, at 255, the length of
  Excel's longest format code. A PPTX chart's cached values, shown through
  the same number formats, are fixed with it.
- XLSX: a percentage is rounded as the other number formats are, from the
  fifteen significant digits Excel keeps and half away from zero: `0.00%`
  shows 0.02675 as 2.68%, not the binary double's 2.67%, thirty decimals
  show no binary noise, and a negative that rounds to zero shows 0%, not
  -0%. A percent format with optional decimals (`0.##%`) or more than one
  `%` is read placeholder by placeholder where the number format reads it;
  one it does not, with a condition such as `[>0]`, shows the decimals it
  always shows. Many `%` or scaling commas no longer overflow on their
  multiplier alone, and a value a format scales past the largest double
  shows as General rather than as a wrong number.
- XLSX: a percent format keeps its literals, sections and grouping, as any
  other number format: `#,##0.00%` shows 12.345 as 1,234.50%, not
  1234.50%, `0.00%;(0.00%)` a negative in parentheses, `0.00 %` its space,
  and an accounting format's zero section its dash rather than 0%. One
  whose first section has a `%` but which the number format does not read,
  with a condition, an exponent or a fraction, is still shown as a bare
  percentage at the decimals it always shows; one whose `%` is only in a
  later section, as `[=0]?;0%`, shows as General, as before.
- Records are read (`fluree-doc-record`): XML and JSON by a reading plan
  (`fdoc convert --reading-plan plan.json`), and AXF media assets with or
  without one. An element read from a record says which field it came from
  (`doc:sourcePath`, `doc:sourceField`), and a media asset's turns and
  sections carry `doc:startMs` and `doc:endMs`. A directory scan now lists
  `.axf` files, and an e-mail's `.axf` attachment is read (#697).
- An element read from a record's repeating group states the group and its
  place in it (`doc:groupName`, `doc:position`; `group` in JSON), one read
  from a media asset's track the segments it came from
  (`doc:firstSegment`, `doc:lastSegment`, `doc:trackOrdinal`; `track_span`
  in JSON), and the document node the record's syntax and root
  (`doc:recordSyntax`, `doc:recordRoot`) (#716).
- **Output changes (DOCX):** raised and lowered digits and signs that join
  the text before them are written as superscripts and subscripts (`10⁴`,
  `H₂O`, `reported¹`), where they were plain digits (`104`), and an
  equation reads in a linear form (`a/b`, `t_R`, `√(x)`) (#693).
- **Output changes (PDF):** every power and note number on a line that draws
  no spaces, as most made with TeX do not, is written as a superscript:
  `4.52 × 10⁶ to 4.66 × 10⁶`. Only the first on the line was, and the rest
  ran into the text before them (`4.66 × 106`), author lists' affiliation
  numbers among them. A note's letter now parts from its word there too, as
  it did for the first. A consumer that matched the flat text of such lines
  has to match the superscripts (#742).
- Parsing fixes: PDF tables with few or no rules, invoice line items among
  them, read a row to each item in more layouts (#694, #696, #704); an
  XHTML page's internal subset is no longer read as its text (#698); a
  small hostile Word equation no longer hangs the reader (#703);
  in a PDF table, a value wrapped at its `±` is one cell of its row (#743);
  a table ruled under every row is read a row to each band between its
  rules where the cells are centred there, however many lines they take
  (#748);
  a ruled list of fields that opens on a code or a date has no header row
  (#747);
  columns set in pairs stay apart over values centred on each pair (#746);
  two figures set close in columns no line parts are two cells (#745);
  WordPerfect's symbol fonts are read under their shortened names (#741);
  a PDF table's lower heading row whose names hold digits or a `%` (`Day 0`,
  `U11`, `% RSD`) is a heading and no longer the first row (#744);
  a PDF table's heading line of shares, dates or spans of time over groups
  of columns (`50% | 71%` over `A | B` twice) is part of the table (#750).

## 1.0.0 - 2026-12-04

The first tagged release of `fdoc` and the `fluree-doc-*` crates.

**Inputs:** PDF and XPS; DOCX, PPTX and XLSX; DOC, PPT and XLS (97–2003);
ODT, ODP and ODS; RTF; HTML; Markdown and plain text; CSV and TSV; WebVTT
and SubRip transcripts; e-mail (`.eml`, `.msg`); and images (PNG, JPEG,
TIFF).

**Outputs:** Markdown, XHTML, JSON, plain text, and a DoCO JSON-LD graph that
carries sections, table cells, character offsets, and each element's page
and bounding box.

**Three modes**, each building on the one before
([modes](https://github.com/fluree/fluree-doc-parse/blob/main/docs/getting-started/modes.md)):

- `deterministic`, the default, reads only the document itself. Nothing
  leaves the machine.
- `ocr` adds the built-in OCR engine for text set as pixels. It runs on the
  machine and needs the OCR assets
  ([the assets directory](https://github.com/fluree/fluree-doc-parse/blob/main/docs/cli/ocr.md#the-assets-directory)).
- `vlm` adds a model reader (Gemini on Vertex AI) for the pages and regions
  OCR cannot settle.

**Prebuilt binaries** for macOS on Apple silicon, Linux on x86-64 and ARM64
(glibc), and Windows on x86-64 are attached to the release, each with a
SHA-256 checksum. The OCR assets are not included in them.

The library crates are versioned 1.0.0 and are used as git dependencies.
They are not published to crates.io.
