# How the limits were sized

The [limits](../reference/limits.md) say what a document may take; this
page records what each bound was measured against, what failed before it,
and what it still does not see. It is for a contributor moving a bound,
not for a caller setting one.

## Batches

A document at its whole budget was measured to fit in 4 GB: its budget,
2.5 GiB, and 1.25 GiB for what the readers' own bounds let a library take
beside it, plus its input, held whole. That is the most a batch admits a
document at ([Batches](../reference/limits.md#batches)).

Every document was first admitted at that, whatever its file: a 16-core
Mac with 11.3 GiB free by `vm_stat` ran 12 one-page PDFs two at a time.
Each is now counted from its file, by what documents were measured to
peak at as DoCO or Markdown (the more of the two), one at a time, without
OCR (`fdoc convert -f doco --no-escalate`, `/usr/bin/time`'s maximum
resident size), on 865 files: opendataloader's 200 PDFs, the tough set,
private business documents and PDFs, LibreOffice's DOCX test files, and
generated HTML pages, DOCX and an XLSX of 50,000 rows.

- The least was 9 MB, and all but nine peaked under 128 MiB: the base.
- By the file's bytes past that, the most was 110 (a generated HTML table
  of 8 MB, 969 MB as DoCO); real PDFs 32 at the most (`erp-2023.pdf`, 12
  MB, 525 MB): counted at 128.
- A zip container peaked at up to 1,165 times its file (a DOCX of 0.34 MB
  of paragraphs, 524 MB as DoCO), but 38 times at the most what its parts
  inflate to (a DOCX table of 9.4 MB of XML, 483 MB): counted at 48.
- An image decoded is four bytes a pixel, and as many for a copy turned,
  scaled or binarised: 8.

A mixed batch of 211 of them (`-j 0`, 12 cores, 15.6 GiB free under
`ulimit -v`) ran 12 at once where it had run 4, in 1.7 s where it took
2.3 s, peaking at 2.2 GB, and wrote the same files. Six DOCX that each
peak at 524 MB as DoCO, under a 4 GB address space with `-j 6`, run four
at once, at 2.6 GB, where they ran one at a time.

Counted by bytes, files of short elements or cells were counted far too
low, in every output: each element and cell costs a fixed amount however
short its text, and a CSV cell of one digit is two bytes. Generated, one
at a time, release builds (peak against file, or against XML inflated):

| file | DoCO | Markdown |
|---|---|---|
| CSV, records of twenty one-digit cells, 1 MB | 1,445 MB (1,515) | 50 MB |
| CSV, one one-digit cell a record, 1 MB | 1,420 MB | 118 MB (124) |
| HTML table leaving out `</td>`, `<td>1`, 1 MB | 534 MB (560) | 101 MB |
| HTML `<p>a`, 250,000 times, 1 MB | 964 MB | 251 MB (263) |
| text of one-letter paragraphs, 0.9 MB | 1,138 MB | 195 MB (227) |
| Markdown list of `- a`, 1 MB | 882 MB | 191 MB (200) |
| Markdown table of `\|1\|`, 1 MB | 1,296 MB | 90 MB |
| DOCX, 120,000 one-letter paragraphs, 4.1 MB of XML | 464 MB (119 of XML) | 151 MB |
| XLSX, 200,000 one-digit cells, 5.2 MB of XML | 886 MB (171 of XML) | 156 MB |

These are now counted by their elements and cells, at what a document's
budget charges each: 2 KiB an element and 512 bytes a table cell in every
output, since DoCO is written a node at a time (below), and a CSV record's
cell 256 bytes as DoCO and 128 otherwise; a cell 128 bytes more for its
slot, and a CSV record 128 bytes more as DoCO and as the text for its row. The peaks above were measured while DoCO was still built whole.
Each file above is counted at more than it peaked, from 1.05 times (the
XLSX as DoCO) to 5.8 (the Markdown table as Markdown), and so are all of
the 865 measured files. Of those, the count rose by more than 5 % only for
the generated HTML tables and XLSX, and only as DoCO. An RTF of one-digit cells
peaked at 122 times its file as DoCO, within its bytes' count, and is not
counted by its cells. The binary formats (`.xls`, `.xlsb`, `.doc`,
`.ppt`) are counted by their bytes: their records are not walked.

An e-mail converted with `--parse-attachments` converts its files in the
same job, one at a time, while the message is held. It was counted by its
own bytes: one of 17.6 KB carrying a DOCX of one-letter paragraphs (12.7
KB) was counted at 130 MiB and peaked at 455 MB as DoCO. Each file it
carries, down through attached messages within the bounds the conversion
follows, is now counted by its own content, and the largest added: 599
MiB.

The estimate is read in memory that does not grow with the document: a
zip's central directory one record at a time, an image's header in its
first 256 KiB, a text or markup file in one pass a buffer at a time, an
office package's XML parts inflated a buffer at a time, an e-mail's files
decoded. Nothing is read past what can change the count: a file its
bytes already count at a whole budget is read no further, so a text file
is read only under 30 MB, a package's parts only under 80 MB inflated,
and an e-mail only under 30 MB. On the 211 files of the mixed batch, the
estimate changed none of the outputs, and the time and peak within the
noise of a run (2.7 to 3.3 s, 2.0 to 2.2 GB, both before and after). It
does not see a PDF's compressed content (a page of 31 KB drawing 20
million glyphs was counted at 128 MiB and is read to its budget), nor
the images a document holds when OCR decodes them.

What a group uses is counted less the file cache the kernel reclaims
first, `inactive_file` in its `memory.stat` (`total_inactive_file` in
cgroup v1), as docker and the kubelet count a working set: cgroup v2's
`memory.max` less `memory.current`, v1's `memory.limit_in_bytes` less
`memory.usage_in_bytes`, for the process's group and each above it, from
the path `/proc/self/cgroup` names under `/sys/fs/cgroup`.

Before the bound, six `.docx` that each make 300 MB of DoCO, converted with
`-j 6` under a 4 GB address space, aborted the batch; they now convert one
at a time. Three HTML tables that each peak at 1.5 GB, converted with `-j
3` in a group limited to 3 GB on a host with 23 GB available, had the
batch killed, silently; they now convert one at a time. And a group
limited to 9 GB, after 4 GB written to a file had left 3.1 GB of cache
counted in its use, no longer lowers `-j 2` to one.

Every worker was first counted at the batch's largest input: one 2 GB
file lowered `-j` for every other document. Each document is now admitted
by its own size, and the workers counted at the smallest input.

On macOS the memory free was first what `vm_stat` counts free, inactive
or speculative. That leaves out the file cache among the active pages,
which the system drops for the asking: a 48 GB Mac that had run for a
while counted 11.3 GiB. It is now what Activity Monitor does not count as
memory used: the memory (`hw.memsize`) less the applications' own pages
(anonymous, less purgeable), the wired ones and those the compressor
occupies, as Linux's `MemAvailable` counts the file cache in. No more is
counted than the kernel counts free (`kern.memorystatus_level`, the
percentage `memory_pressure` prints), by which it decides when to kill
processes short of memory. Where `vm_stat` has no anonymous pages (an
older system, or a report cut short), the kernel's share stands alone;
where `sysctl` answers nothing either, the first count. Both were read
from reports, not measured on a Mac. A 48 GB Mac under load reported 11.1
GiB free, inactive or speculative, and 47 % free by the kernel: 22.6 GiB,
the file cache in. Twelve one-page PDFs ran at `-j 16` there with no note.

With the OCR engine's defaults and four pipelines, a batch runs one
document counted at a whole budget at once with 12 GiB free, two with 16
GiB, three with 24 GiB and six with 32 GiB.

## DoCO, written a node at a time

DoCO's graph was built whole, every node a map of JSON values, then
printed into one string: a table's cell took about 3 KB, so an element or
a cell was counted at 4 KiB for DoCO and 2 KiB or less for the others, and
a table of 570,000 filled cells was refused as DoCO where Markdown
converted it. It is now written a node at a time (`doco::write_doco`): the
elements are walked once to find what each node contains, which is held as
runs of node numbers (a table's cells are one run), then again to write
each node once it is whole. An element and a cell cost DoCO what they cost
the others; a `.csv` record's cell costs it 256 B rather than 128, for the
copies of the table the writer keeps while it writes it (its rows, merges
read, and each cell's place in the text), which a `.csv` reader's own
strings are smaller than. A record costs DoCO and the text a row more (128 B,
`CSV_ROW_BYTES`): records of one one-digit cell were measured at 433 B a
record as DoCO and 330 B as the text (release, 4 to 8 MB of file), past the
396 and 268 B their cells count, by more the larger the file. The labels DoCO copies into each cell are still
counted, though no longer held: they bound what a file of a few kilobytes
can make it write.

Peak memory, debug build, before and after:

| Input | md | doco, held whole | doco, written |
| --- | --- | --- | --- |
| 500,000 cells (`.csv`, 50,000 rows by 10, `r{row}c{col}`) | | 1,512 MB | 180 MB |
| 2,000,000 cells, the same (`.csv`) | 259 MB | 5,970 MB | 645 MB |
| 2,000,000 one-digit cells (`.csv`) | 200 MB | 5,863 MB | 603 MB |
| 500,000 one-digit cells (`.xlsx`) | 405 MB | 2,350 MB | 413 MB |
| 500,000 cells (Markdown table) | 127 MB | 1,507 MB | 179 MB |
| 1,000,000 paragraphs (`.txt`) | 731 MB | 3,808 MB | 712 MB |
| 600,000 links on one line (Markdown) | 280 MB | 2,530 MB | 280 MB |
| 2,000,000 links on one line (Markdown) | 886 MB | | 887 MB |

The output is the same, byte for byte: every document under the
repository that converts (1,423 of them, 74 MB of DoCO) was converted by
both and compared, and the tests hold each graph they build to the one
built whole. The second walk costs little time, as the first writes
nothing and skips a cell's labels: a table of two million cells took 32 s
in a debug build, 33 s held whole, and one of half a million 7.8 s, 6.9
s held whole.

## A PDF's content

Before the budget was spent on what a page draws, a page of 31 KB drawing
20 million glyphs peaked at 4.1 GB, took 37 s, and aborted under a 4 GB
address space.

What a glyph costs ([A PDF's
content](../reference/limits.md#a-pdfs-content)) was measured on text
PDFs of fifty lines of words a page, which peaked at 217 bytes a glyph:
1.47 GB for 2,100 pages, 3.64 GB for 5,000. Dense text costs a little more
than counted: fifty lines of 100 characters in 7 pt peaked at 233 bytes a
glyph (2.45 GB for 2,100 pages, 2.36 GB counted), 4% over: a document of
such text at the budget's edge takes about 100 MB more than it is counted.
The gap is left, small, rather than closed: counted at 240 bytes a glyph,
3,500 pages of ordinary text would be cut short.

A page is laid out with its glyphs all at hand, so a crowded page costs
more: two million glyphs in lines of words peaked at 374 bytes each on one
page, 278 on two, 211 on ten; a line each, at 412 on one page and 251 over
a thousand. Counted at 384 bytes a glyph, whatever the page, the 2,100
pages were refused; they convert now, as do 3,500 (2.4 GB), and 5,000,
past the budget by what they take, were refused at 2.5 GB in 32 s
(`--max-memory 4000` converts them); by the costs counted, they are now
read to about their 3,500th page, the rest listed `PastMemoryLimit` (an
estimate, not measured). Counted at 192 bytes, 12
million glyphs a line each on one page (an 88 KB file) were within the
budget and aborted under a 4 GB address space; they are refused now, at
1.2 GB. 20 million glyphs on lines of words on one page are refused at 1.3
GB, in 17 s, 3 s and 0.3 GB under `--max-memory 512`; 3 million, 1.1 GB,
convert as before, as do two million rules (0.14 GB).

A document past its budget was first refused whole: a text PDF of some
3,500 to 4,500 pages, which had converted before glyphs were counted, was
refused, and the page limit never applied to text PDFs. It is now read to
its last whole page.

An image's probe is decoded at most 256 pixels square, 4,096 steps at a
step for every sixteen pixels. Counted for every draw, whether the probe
ran or not, about 65,000 draws of one picture (picture bullets, a scan
tiled in strips) passed the shipped work; a draw now costs a step, and
the probe's steps only where it decodes.

## A PDF's page tree

hayro-syntax walks the tree by recursion, one call for each level of
`/Pages` nodes: a 1.7 MB file of 20,000 nested nodes overflowed the main
thread's stack, and 5,000 a batch worker's. A release build overflowed 8
MiB between 5,000 and 10,000 levels, about 1 KB a level; 256 levels are
walked on a 2 MiB thread in a debug build. The 12 KB file of a million
pages took 1.4 GB (2.8 GB as `fdoc convert` opened it, twice), and one of
three levels aborted. A tree of 250,000 pages took 360 MB more than one of
a single page as `fdoc convert` opened it: about 370 MB at the bound,
within the 1.25 GiB a batch keeps beside each document's budget, with the
cross-reference entries'.

The measure reads every object the file holds as the parser reads one:

- its header, `N G obj`, wherever the parser's lexer reads one, white
  space and comments between its parts, glued to what precedes it
  (`endobj3 0 obj`);
- its body, scanned first as the parser skips one, without recursion: an
  object nesting dictionaries and arrays more than 2,048 deep is refused,
  since the parser reads one by recursion too: 100,000 dictionaries deep
  overflowed the measure and the parser, and on a batch worker's 2 MiB
  stack about 22,000 overflow it;
- each version an incremental update left, and each object an object
  stream holds, the stream read at its `/Length` (resolved, where it is
  given by reference, to the last object written with its number) and
  decoded by the parser's own filters (any chain of Flate, with its
  predictors, LZW, ASCIIHex, ASCII85 and RunLength), each stage's output
  bounded before it runs, and its objects read in place, each up to the
  next. Listing an object at one offset 200 times over 60 MiB of padding,
  a 61 KB file, copied the rest of the stream for each and aborted the
  measure itself, as did a real stream of 20,000 objects (7.2 GB); the
  latter is now measured in 8 ms, and converts in 41 MB. Read up to the
  first `endstream` instead, as a stream whose length is given by
  reference once was, a stream stored uncompressed whose objects held
  that word was cut short, and its 20,000 levels aborted the process;
- each object of an object stream under every number the parser may find
  it by: the number a cross-reference stream's entry gives the index it
  sits at, which is how the parser finds it, whatever number the stream's
  header writes there; and the header's number, which is how the parser
  numbers it when it rebuilds a table it cannot read. A 196 KB file whose
  cross-reference stream placed a chain of 20,000 levels at indexes the
  header numbered otherwise was measured one deep and aborted the process.
  The cross-reference streams are read as the parser reads one, wherever
  a stream gives `/W` and `/Size`, and their entries, each one the parser
  keeps in its table, about 88 bytes, are refused past four million:
  thirty million, from a 219 KB file, took 2.6 GB as it was opened.

Over that graph, the kids of each `/Pages` node (or one whose `/Type` is a
reference) followed to every version of the objects they name, the depth
and the pages are no fewer than the parser's walk makes. The walk starts
at the object a catalog names by `/Pages`, so the measure counts from
every object a dictionary names so, each version of it; first counted over
every node, a tagged PDF whose structure tree's `/K` is an array of more
than 250,000 references was refused as a page tree of that many pages.
Where no dictionary naming `/Pages` is seen, every node is still measured.
A cycle the parser cuts (it does not walk again an object already on its
path) is counted as though every path through it were walked; a cycle
among objects of object streams, which the parser does not keep on its
path and walks forever, is past both bounds.

The scan is bounded at 16 passes over the file and what its object
streams decode to: counted against the file alone, a few kilobytes whose
object stream held 3 MB of objects, each read once, were refused as
overlapping.

The chain of 20,000 levels is refused in 0.01 s however its headers are
written or its nodes packed, 200,000 levels (17 MB) in 0.16 s, the 12 KB
file of a million pages in 0.01 s; on 19 real PDFs of 0.1 to 21 MB the
measure took at most 5 ms, and of 66 converted none was refused and the
total time was unchanged.

What the measure does not see, and the parser may still walk unbounded:

- an encrypted document's object streams: the measure does not decrypt,
  so a tree packed in them (as Word and Acrobat write an owner-password
  file) is not measured; three of 19 real PDFs tried were such. A catalog
  packed so is not seen either: where no other dictionary names `/Pages`,
  every node the measure sees is counted, and where one does, only what
  it names;
- an object stream coded by an image filter (CCITT, JBIG2, DCT, JPX) or
  `Crypt`, which the parser decodes too;
- an object stream itself packed in another, and an object stream's
  `/N`, `/First`, `/Filter` or `/DecodeParms` given by reference to an
  object in an object stream (one written in the file resolves to its
  last version), or a filter's parameters given by reference inside them;
- objects of an object stream that overlap the next one, read only up to
  it;
- the entries of a cross-reference table written as text, not counted:
  20 bytes of the file each, they are bounded by its size (four times it
  in the parser's table);
- a header the cross-reference table points to inside a token: into the
  digits of a number (`12 0 obj` read as object 2), or past a sign or a
  point within one; the measure reads a number from the start of its run
  of digits, signs and points;
- an object the measure's scan and the parser's lexer delimit
  differently, read short;
- a document whose page tree the parser cannot read at all, which it
  reads by brute force, every dictionary with `/Contents` a page: bounded
  by the file's size only;
- the parser's time, which nothing bounds.

## A Word equation

The DOCX reader holds an equation (`m:oMath`) as a tree while it writes it
as linear text, and walks the tree by recursion:

- it nests at most 256 elements: 5,000 nested roots (a 1.2 KB `.docx`)
  overflowed a batch worker's 2 MiB stack, and 35,000 (2.9 KB) overflowed
  a 16 MiB one. An equation past that is not refused; it reads as its
  runs in a row;
- each node is spent from the document's memory budget before it is made:
  60 million of `<a/>`, a 234 KB `.docx`, aborted at 8 GB;
- a delimiter's separator is one character, as the format has it: one of 80
  KB between 20,000 parts, a 621-byte `.docx`, asked for 1.6 GB.

## A name written once and copied

An Office file writes a name or a text once and refers to it from many
places, and a reader that copies it at each has the file choose the
product of the two. Where the copy says nothing the reader needs, it is
not made: a numbered paragraph keeps its list's number, not its name (1 MB
of name over 10,000 paragraphs, a 6.2 KB `.docx`, aborted at 8 GB), and
borrows the levels it is numbered with, where it copied them and the names
that lead from its style to them (a 2 MB bullet over 40,000 paragraphs, a
14 KB `.docx`, took 18 s). Where it is:

- a list's label is spent from the document's memory budget on each
  paragraph it heads: one of 1 MB on 10,000 paragraphs of one cell, a 4.4
  KB `.docx`, aborted at 8 GB;
- the name of an image's part is spent for each figure that draws it:
  20,000 pictures of one 1 MB name, a 6.6 KB `.docx`, aborted at 8 GB;
- a part's relationships, each target resolved against the part's
  directory, are refused once their targets come to more than 64 MiB, the
  bound their part has: 200,000 of a part 60,000 characters deep, a 260 KB
  `.docx`, aborted at 8 GB;
- an XPS's references and pictures, each the name of a part resolved the
  same way, are refused once the names come to more than 256 MiB: 200,000
  references, a 146 KB package, aborted at 8 GB;
- an Outlook message's directory may name one stream's bytes from any
  number of entries: the message is refused once the streams read come to
  more than twice its file, counted as read: counted as the directory
  states them, a message of one damaged size was refused whole. 9,000
  recipients of one name of 1 MB, a 3.4 MB `.msg`, aborted at 8 GB;
- a number's text is spent as its format makes it, before the cell's white
  space is collapsed: a format of 1 MB of spaces over 20,000 cells, a 100
  KB `.xlsx`, took 12 s to keep none of them.

What is read once is kept by its place, not by its name: a deck's slides
are places among its parts (200,000 listings of one slide of a 60,000
character name, a 130 KB `.pptx`, aborted at 8 GB), a style's marks are set
on its place in the styles (a style of a 1 MB id, bold 400,000 times, a 6
KB `.docx`, took over a minute), and a drawing several sheets name is read
for the first (100 sheets of one of a million relationships, a 150 KB
`.xlsx`, took 27 s).

## Renders

At the model's 2x, a 3,000 x 3,000 pt page is 36 million pixels, a 6,000
pt one 144 million (576 MB of RGBA). The renderer sizes its canvas in 16
bits and pads it: a page 32,764 points wide and three high, 393,000 pixels
at 2x, asked for 16 GiB and aborted the process; a canvas 65,528 pixels
wide aborted, 65,527 drew. Half of that, 32,767, leaves room for whatever
else in the renderer rounds a side up. The 32,764-point page is now drawn
32,767 pixels wide, in 12 MB. `fitted_scale` counts the pixels as the
renderer sizes its canvas, in `f32`, each side rounded down.

Rendered by `fdoc render` at 2x, a 3,000 pt page, 36 million pixels, is
within the bound and peaks at 300 MB, as before; under
`--max-render-pixels 16000000` it is drawn at 1.33x, 4,000 pixels a side,
and peaks at 140 MB. A 6,000 pt page peaked at 1.17 GB; drawn at 1.33x, 64
million pixels, it peaks at 530 MB.
