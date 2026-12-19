# Changelog

## Unreleased

- A recording's speech can be heard on the machine by Whisper, with nothing
  sent anywhere: `fdoc convert talk.mp3 --transcribe whisper
  --whisper-model ggml-small-q8_0.bin`, in a build with the `whisper` feature (off
  by default; it builds whisper.cpp 1.8.3 through `whisper-rs` 0.16, and
  needs cmake and a C++ compiler). Unset, `--transcribe` keeps the model
  where one is configured and picks Whisper where none is (or with
  `--no-escalate`) and `whisper.model` is set; `FDOC_TRANSCRIBE` and
  `transcribe` in the config set it too. The new crate `fluree-doc-speech`
  holds the engine interface (`SpeechEngine`: 16 kHz mono samples heard
  into timed segments), the walk that feeds an engine ten minutes at a time
  so the decoded sound held does not grow with the recording, and a duration
  limit (`whisper.max_minutes`, four hours). The sound is decoded by the
  ffmpeg the user installs, of any container and codec it reads, from the
  sound track chosen, and the file is not held: 3.3 GiB were heard in 348 MiB.
  `fdoc` maps a recording past 64 MiB, whatever reads it. The model file is
  never built in: it is loaded at
  run time from a path and checked against the SHA-256 the build pins,
  `tools/whisper-assets/fetch.py` fetching the pinned ggml models (OpenAI's
  weights, MIT) and the Silero voice activity detector (`whisper.vad`), with
  their licence. The document is the model's shape, less what only a model
  gives: turns with their times and no speaker (Whisper does not tell
  voices apart) and no shots, provenance `asr`,
  evidence `speech`; `doc:transcriptionReadings` records `engine`, the model
  file, the language heard and the sound given, and gains `engine` and
  `language` (unset for a model's reading, whose output does not change).
  `fluree-doc-media` hears a recording through any engine (`hear::hear`)
  and places its transcript (`hear::place_heard`).
  `docs/design/speech-engines.md` measures seven models against the
  model's reading, in English, French, German and noise, and in a 2 GB,
  one- or two-CPU limit like a function's. A batch sets aside the
  memory Whisper may take before it counts documents, as for OCR. Words
  repeated over and over, or more than can be said in their time, are kept and
  warned of (`DoubtfulSpeech`), and so is sound past the limit, heard to there
  (`SoundPastLimit`). Who hears, who reads the picture and whether a model may
  be called are decided once for a recording, before it is read.

- A video is read entirely on the machine, with no model: beside the speech
  Whisper hears, or its subtitles, `--on-screen` (or `--split=frames`) has the
  text it shows read by OCR in the frames ffmpeg decodes, in mode `ocr` or
  above with the OCR assets. Without either flag it is not read: beside
  Whisper, stderr and `PictureNotRead` say so. Where nothing can read it,
  `--on-screen` is an error. Each text is one
  element, timed from the first frame that shows it to the last, a channel's
  logo included; unsure readings and one- or two-letter ones are dropped
  (`fluree_doc_media::merge_screen_text`, `legible`). The frames
  `--split=frames` keeps for a model's reading are read by the same rules, and
  one OCR finds no word in is not sent to the model, whatever its pixels look
  like. One whose text is seen and read by nobody is in `doc:unreadImages`. A
  number whose marks alone are read otherwise (`12,50`, `12.50`) is one text;
  `1.5` and `15`, or `by -5%` and `by 5%`, are two.
- A recording's flag that can do nothing says so: `--split` and
  `--max-part-seconds` with no model reading it, `--on-screen` on a sound,
  `--describe-shots` with `--split=frames`. `--split=frames` asks for the
  picture with subtitles too, where it was ignored without `--on-screen`
  ([what reads what](docs/inputs/audio-video.md#what-reads-what)).

- Whisper's small model is pinned in two quantized forms, `small-q8_0` and
  `small-q5_1`. `small-q8_0` is the one recommended, and what
  `tools/whisper-assets/fetch.py` fetches unless told otherwise: it kept
  small's words in 710 MiB of memory against 920
  ([measured](docs/design/speech-engines.md#small-quantized)).

- With a Whisper model and its voice activity detector named, the language of
  a recording whose container declares none is told from its first thirty
  seconds of speech, and the subtitles in that language are read, where the
  default ones were taken
  (`fluree_doc_media::hear::language`).

- A recording uploaded through the Files API is deleted on every way out: its
  state refused or not answered, and `fdoc` interrupted (Ctrl-C, `SIGTERM`),
  included; one left there is said on stderr in each case, an upload whose
  answer was lost among them. The key goes with the file to Google's
  addresses alone, and follows no redirect. Every file is deleted at once
  when `fdoc` is interrupted, a second Ctrl-C leaves them there, and a signal
  it was started to ignore (`nohup`) does not interrupt it.

- A recording whose file was cut short, as a download that stopped is, is
  read for what it holds, and `fdoc` now says so: how long it states and how
  much is there (`fluree_doc_media::held_ms`).

- `Speaker 1` at the end of one part and `Speaker 1` at the start of the next
  are one turn only where speech runs through the cut: each part numbers the
  speakers it hears afresh. Names are joined as before.

- `talk.hi.srt` beside `talk.mp4` is its Hindi subtitles, not a file for the
  hard of hearing; `talk.en.hi.srt` still is one. Of a Matroska file's
  tracks, the first 64 are looked at for subtitles.

- The channels of a sound ffmpeg decodes are mixed to one no louder than they
  were. Stereo AAC or MP3 came out 3 dB louder, past full scale and clipped,
  which moved the times and words heard in it. In a surround sound the centre,
  where the speech is, weighs twice a front channel, and those behind less.

- What ffmpeg started and left running when it ended is killed with it, and
  no longer holds the conversion. It is given no path that names what `fdoc`
  has open (`/dev/stdin`), nor one whose bytes were rewrapped.

- What is said is timed where it is heard in a recording whose sound starts
  late, stops for a while, or is trimmed: MP4 edit lists (delays and trims),
  Matroska's codec delay, an AVI stream's start and a transport or program
  stream's stamps are followed, in parts and in segments, which keep such a
  sound beside its picture. It was timed as if it ran on from 0. A recording
  timed from later than 0 is placed on its own clock, frames included. Of a
  transport or program stream, frames and sound that ffmpeg decodes are timed
  from the first of the two, not each from its own start. What an MP4 edit
  list cuts out in the middle or at the end is neither heard nor shown, and
  what follows it is timed as played; a list that plays a sound twice or out
  of order has it decoded by ffmpeg, and one that cuts the pictures in
  several pieces is not cut into segments.
  Frames of sound laced in one Matroska block follow each other. A file cut
  short claims the time it holds, not the time it states; one whose track
  changes its sample description, or whose transport packets are scrambled,
  is not cut; tables listing the same bytes over and over are cut short.

- A recording's sound is cut into parts to its end in files where it was
  not: a FLAC file past 16 MB (refused, its scan stopped there), an MP3 or
  AAC file holding a tag with its cover art between two pieces joined, or
  changing rate (the rest was left out, unsaid). So is one that opens in
  the middle of a frame, as the recording of a broadcast does (refused). A sound in a file that is
  not cut as it is (FLAC or Speex in Ogg, MP3 in WAV) is decoded by ffmpeg
  where there is one. An AVI file whose `AVIX` part states a length under
  four bytes no longer panics.

- A recording is decoded by an ffmpeg the user installs, 5.1 or later, run
  as a bounded subprocess (`fluree-doc-ffmpeg`); it is never shipped, and
  what needs no decoding needs none installed. It is found at `FDOC_FFMPEG`,
  `media.ffmpeg` or on `PATH`. A video's frames are now read of every codec,
  kept where ffmpeg's scene score passes 0.02, which sees a slide replaced on
  the same ground. A sound no model takes (AC-3, DTS, WMA, an AIFF-C codec,
  a Theora video's) is decoded to FLAC and read. What decoded is recorded
  (`decoder`, `doc:frameReadings`). The features `vp8`, `av1` and `h264` of
  `fluree-doc-media`, and their decoders, are gone
  ([why](docs/design/ffmpeg.md)).

- Of a recording's several sound tracks, the one its container marks as the
  default is read, else the first; `--audio-track N` and `--audio-language
  LANG` choose, and `-v` lists them. It alone is sent: in segments, in parts,
  and in a copy of a recording that would go whole. Its language, or the one
  given, picks the subtitles; where neither is known the default ones are
  read and `SpeechLanguageUnknown` is counted. The tracks of a transport
  stream that DVB sends as private data (AC-3, E-AC-3, DTS) are listed.

- A video's sound read apart from its frames is cut into parts of a minute:
  a model's times drift on a long sound, up to two minutes early at the end
  of twelve, and put words against the wrong frame.

- A recording's speech is read from its subtitles where they say what is
  spoken, with no model call (`fluree_doc_media::subtitles`): text tracks
  read without decoding (MP4 `tx3g` and `wvtt`; Matroska and WebM SubRip,
  ASS, SSA and WebVTT, zlib or header-stripped), their language, name and
  default, forced and hearing-impaired flags with them; a track is taken
  when in the speech's language, neither forced nor partial (under 2 % of
  the recording, or a third of the most covering other track), the default
  where a language is not declared. ASS speakers and WebVTT voices are
  kept; the cues become turns through the caption grouping of
  `fluree-doc-transcript`. `fdoc convert` takes `--transcript
  auto|subtitles|model`, `--subtitles FILE`, and a `.vtt` or `.srt` named
  for the recording beside it (read with it, not alone, in a directory);
  `--on-screen` still asks the model for a video's picture alone (prompts
  `screen-video-v1`, `screen-video-shots-v1`; `Options::with_speech`).
  The reading is recorded in `doc:subtitleReadings` (`SubtitleReading`,
  `Notes::subtitles`), its turns of provenance `subtitles`. Bitmap
  subtitles, CEA-608/708 captions and TTML are not read yet.

- Subtitle tracks are checked on files real muxers write: FFmpeg's
  fragmented MP4 (`frag_keyframe+empty_moov`), mkvmerge's `S_TEXT/SSA`,
  `S_TEXT/WEBVTT` (its BlockAdditions, a cue's settings, identifier and
  comments, not read as words) and zlib, and header stripping (a mkvmerge
  file rewritten). A SubRip cue stored with CRLF line ends, as mkvmerge
  stores them, is read with one break per line.

- Apple's forced-only subtitle track is forced: the track a `forc`
  reference names (QuickTime File Format's pairing of a regular track with
  its forced subtitles), or one each of whose cues carries a `frcd`
  extension. Apple's `elng` and `tagc` are checked on a file written by
  that specification.

- A recording's subtitle file (`--subtitles`, or a `.srt` or `.vtt` beside
  it) is read as a text track holding the same cues is, through one
  grouping (`fluree_doc_transcript::captions`, then
  `caption_turns_within`): a line opening with a dash is another voice in
  both, and both give the same turns. The file's reading records its cue
  count. A transcript converted on its own is read as before.

- `--on-screen` with a video's speech read from its subtitles works in
  parts too: `--split=frames` cuts no part of its sound (it failed, the
  sound alone holding nothing asked for) and reads its frames with no
  model; with no frame decoded, its subtitles are kept and the picture said
  not read. In segments each is asked for its picture alone, the subtitles'
  turns placed once among them.

- A recording attached to an e-mail is read from its subtitle track with
  no model, as one given on its own is: `--parse-attachments` no longer
  asks for a model before the subtitles are looked at. `--subtitles` is
  not passed on to the files a message carries.

- A video past one inline request is cut at its keyframes into videos of
  its own (`fluree_doc_media::segment`), each read whole by one call,
  picture and sound, with nothing decoded: MP4, MOV and 3GP rewritten as
  the same container (sample tables rebuilt, B-frame composition offsets
  and edit lists kept), Matroska and WebM as WebM (VP8, VP9, AV1 with Opus
  or Vorbis) or MP4 (H.264, HEVC, AV1 with AAC, MP3 or Opus), AVI as MP4
  (H.264) or AVI, FLV as MP4 (H.264), transport streams as transport
  streams from a keyframe found by the random-access indicator or the
  picture header. Program streams, ASF, encrypted tracks and keyframes
  further apart than a segment holds are refused, saying why
  (`MediaError::NotSegmented`). The answers go on one timeline as parts'
  do, and a word both sides of a cut heard is said once.
  `SplitOptions::with_max_part_ms` bounds parts and segments shorter;
  `Split::cut` says which way a recording was cut.

- `fdoc convert` reads a recording past one inline request, in order:
  uploaded through the Gemini API's Files API (API-key mode only; 2 GB at
  most, deleted once read), else in segments, else its sound in parts and
  its frames. `--split` now takes a value: `segments` (the default) or
  `frames` (the previous behaviour); `--max-part-seconds N` and
  `--no-upload` are new.

- A recording past one inline request is read in parts
  (`fluree_doc_media::split`, `read_split`; `fdoc convert` on its own past
  the limit, `--split` for one that fits, `--no-split` to refuse instead):
  a video's sound is copied out of its container without decoding (AAC as
  ADTS, Opus and Vorbis as Ogg, MP3 and MP2 as their frames, FLAC, PCM as
  WAV), cut at frame or page boundaries into parts each under the limit
  with its offset, each part answered by the model or by
  `<stem>_media_<k>.json` in `--tier-results`, the answers put back on one
  timeline and a turn a part's end cut joined to the same speaker's going
  on; a part with no reading is counted (`PartNotRead`) and left out. A
  video's frames are kept where its picture changes, at least one a minute
  and at most one every five seconds, 120 at most, each a `doco:Figure` at
  its time whose text is read as a placed picture's. An AIFF of
  uncompressed PCM is rewrapped as WAV and sent as `audio/wav` (`sendable`).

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
  sends a recording to the configured Gemini model in any mode, as it has no
  other reading, or reads the answer from `--tier-results`
  (`<stem>_media.json`), which for a run of recordings alone needs no OCR
  assets; without either, or with `--no-escalate`, a recording is refused
  saying what to set, and an e-mail's recording attachment is listed as not
  converted, with why. A `media` fuzz target reads both halves.

- The element model can say what a model wrote about a picture or a stretch
  of a recording, and place more than speech in time, for the readers that
  will describe images and read audio and video. A `doc:Description`
  element (`Element::description`, `Element::describes`) holds a model's
  description of a figure or a shot: in the text projection as its own block
  at its place, with no marker, told apart by its kind, its provenance and a
  `DescriptionReading` in `Notes::descriptions` (model, prompt, what was
  sent, why an answer was dropped; a dropped one is said by
  `Notes::summary`, on stderr and in the Markdown and XHTML comment, as an
  unread page is). DoCO writes it as a `doc:Description`
  node with `doc:describes` to the figure's nodes and `doc:provenance`, and
  the readings as `doc:descriptionReadings`; Markdown as a quote labelled
  `*Description:*`; XHTML as `<p class="doc-description">`. Time is one
  `TimeSpan`, which a `Turn` holds and `Element::time` holds for what is not
  speech, with `Element::on_screen` for text shown on the screen
  (`doc:onScreen`). A turn's fields are now `turn.span.start_ms` and
  `turn.span.end_ms` (`Turn::new`); its JSON is unchanged, and so is every
  output of a document without these elements, but a media asset's JSON
  (below).
- A media asset's section titles carry their span as `time`, not as a
  `turn` with no speaker: a turn is speech. In `--format json` a section
  title's `"turn": {"start_ms": …, "end_ms": …}` is now
  `"time": {"start_ms": …, "end_ms": …}`; a consumer that took every
  element with a `turn` for speech no longer counts the titles. DoCO,
  Markdown, XHTML and the text are unchanged.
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
  refused as too large ([Limits](docs/reference/limits.md)).
- What an Outlook message holds that does not read is left out and said in
  a warning, the rest of the message read.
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
  files, as a pair; `fluree_doc_ooxml::short_name` is new.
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
