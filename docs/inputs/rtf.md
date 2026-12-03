# RTF

```bash
fdoc convert memo.rtf -f doco
```

Rich Text Format is text interleaved with control words (`\par`, `\b`,
`\cell`) in nested groups, some of which are destinations holding something
other than text: the font table, the style sheet, a picture, a footnote.
It declares its structure, so it is read as a [Word file](office-and-web.md#docx)
is, with no geometry and nothing to escalate. Provenance and evidence are
`rtf`; the `\info` group's title and author go on the document node.

- **Paragraphs** end at `\par`; `\line` is a line break, `\tab` a space,
  and `\pard` resets what the paragraph is.
- **Headings**: a paragraph with an outline level (`\outlinelevelN`, set on
  it or on its style `\sN` in the style sheet), or in a style named
  `heading N`, is a heading at that level, numbered or not (Word and
  LibreOffice number a heading by putting it in a list too); one in the
  style named `Title` is the document's `doco:Title`.
- **Lists**: a paragraph in a list (`\lsN`) that is no heading is a list
  item, its level (`\ilvlN`) its `depth`. The number a list draws
  (`\listtext`, `\pntext`, as Word wrote it) opens the paragraph, as a Word
  file's computed number does (`2. Nuts`, `1. Introduction`), or the cell
  it is drawn in; a bullet adds nothing. A bullet is a label with no letter
  or figure, or one character in a font of pictures (Wingdings, Webdings),
  or the `o` Word draws in Courier New; a letter in a text font numbers its
  item (`a Lettered`). A label set in Symbol is read as the characters it
  shows: its letters are Greek and number their item (`α Alpha`), as its
  figures do, and its dot (`\'b7`) is a bullet. Each flow keeps its own label, so a note
  read inside a numbered paragraph neither takes its number nor leaves one.
- **Tables**: paragraphs in a table (`\intbl`) fill its cells, `\cell` ends
  a cell and `\row` a row. Each row states its cells' right edges
  (`\cellxN`); the table's columns are the edges all its rows state, so a
  cell as wide as two is one cell and the column it covers a continuation
  (`merged_left`), as is a cell merged into the one before it (`\clmrg`);
  one merged into the cell above (`\clvmrg`) is a `merged_down`
  continuation. A row that states no edges is read cell by cell from the
  left. Nested tables are read flat. The rows a table opens with that
  repeat as its header (`\trhdr`) are its `header_rows`; where none does,
  `header_rows` is left undetected.
- **Footnotes and endnotes** (`\footnote`, `\ftnalt`) are read after the
  body, each opening with its number (`1`, `i`), marked `footnote` or
  `endnote`; the reference mark adds nothing to the body. **Comments**
  (`\annotation`) come last, opening with their author (`\atnauthor`);
  `fdoc convert` keeps them only with `--comments`, as a DOCX's. The
  page **header and footer** (`\header`, `\footer` and their first-page and
  left/right variants) are read once each, before and after the body: a
  line the first page's header says again is read once, a line one header
  repeats as often as it does. A note, comment, header or footer the file
  ends inside of (its group never closed) is read as far as it goes.
- **Encodings**: `\ansicpg` names the code page of the text's bytes and of
  `\'hh` escapes (Windows-1252 by default, so `\'e9` is `é`), and a font's
  character set (`\fcharsetN` in the font table) that of text set in that
  font (`\f1`, Cyrillic under `\fcharset204`); `\uN` is a Unicode
  character, two of them a surrogate pair (an emoji), after which the
  `\ucN` fallback characters are skipped.
- **Pictures** (`\pict`) are each an empty `doco:Figure` where they stand;
  a picture Word also writes for older readers (`\nonshppict`) is not a
  second one. A field shows its result, not its instruction.
- **Text boxes**: a shape's text (`\shptxt`) is read after the paragraph
  it is anchored in, as an OpenDocument frame's is; in a table's cell, it
  is the cell's text, after the cell's own.
- **Skipped**: the colour, list and revision tables, the font table's and
  the style sheet's own text, document variables, shapes' drawing data,
  embedded objects, and any destination marked ignorable (`\*`) not named
  above.

A file is recognised by its opening, `{\rtf`, whatever its name: Word and
Outlook save RTF as `.doc` often enough. Groups nest at most 1,024 deep;
at most 100,000 notes, comments, headers and footers are read, each made
as it opens; a row definition states at most about four million cells.
What the document makes is counted against the memory one document may
take before it is made: each paragraph with its text, each picture, each row with the
copy of its definitions it keeps, and each table's cells, a short row's
padding to its table's width counted too, and the copies DoCO writes of
them (a value merged down, `\clvmrg`, in each row it covers, and each
cell's labels). A file past any of these fails
as too large. `\binN` data is skipped, never past
the end of the file. In a library, `fluree_doc_rtf::parse_with_info`.
