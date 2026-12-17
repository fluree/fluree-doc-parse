# EPUB

```bash
fdoc convert book.epub -f doco
```

An EPUB is a zip whose first entry, `mimetype`, says `application/epub+zip`.
`META-INF/container.xml` names its package document (the OPF), which lists
what the book holds (its manifest), what it declares about itself (its
metadata) and the order it is read in (its spine). Each page of the spine is
an XHTML document, so the book is read as its pages are, one after another,
by the [HTML reader](office-and-web.md#html): headings, lists, tables and
links come out as they do from a web page, and a heading a page shows by
keyword and number (`CHAPTER IV`) is read as one there too. There is no
geometry and nothing to escalate. Provenance is `epub`, the evidence the
HTML reader's.

- **Reading order** is the spine's, not the manifest's. A page marked
  `linear="no"` (a footnote page, a pop-up the book links to) is auxiliary
  content the reading order skips, as reading systems skip it, and is left
  out. So is a spine item that is no (X)HTML page (an SVG cover, an image;
  an OEB 1 book's `text/x-oeb1-document` is HTML, and read),
  one the manifest does not list, and one the archive does not hold. `fdoc`
  warns of what it left out (`warning: book: not read: pages that are images
  or SVG`; a page of another media type, a DTBook or plain text, is one of
  the `pages in a format not read`), and a library caller finds it in
  `left_out`.
- **Names** in the manifest are URLs relative to the package document:
  `text/chapter%20two.xhtml` is the part `OEBPS/text/chapter two.xhtml`.
- **XHTML**: a page is read as the XML it is (an empty `<title/>` or
  `<a id="p4"/>` holds nothing), as an
  [`.xhtml` file](office-and-web.md#html) is.
- **Encoding**: each page, and the package document, is decoded as a web page
  is, by its byte-order mark, then UTF-8, then the charset it declares, then,
  where it declares none, in the legacy encoding its text shows it is in,
  Windows-1252 where it shows none
  ([Text encodings](office-and-web.md#text-encodings)).
- **Ids** run across the book (`elem-00001`, …): one id space, as for any
  document, and an element's reference to another (`continues`) follows it.
- **Metadata**: the first `dc:title` is the title, each `dc:creator` a
  creator (the first 256; `fdoc` warns of `creators past the first 256 its
  metadata names`), and `dcterms:modified` the modification date. A
  `dc:date` is read by the `opf:event` an EPUB 2 package gives it:
  `creation` is the creation date, `publication` or none is the creation
  date where no `creation` one gives it, whatever their order,
  `modification` is the modification date where no `dcterms:modified`
  gives one, and another event is not kept. Of each, the first real date
  is kept; one that is not a real date is left out. A field's text is all
  of it, in an element of its own too (`Tom <i>and</i> Jerry`), and an
  HTML entity (`&eacute;`) or a bare `&` in it is read as a web page reads
  it.
  A package in OEB 1's form, its fields grouped in `dc-metadata` and
  `x-metadata` and named `dc:Title`, is read the same way.
- **Pages**: none. `page` is `0` throughout, as for HTML; a book's chapters
  are sections, which its headings already say.

A zip without `META-INF/container.xml`, or whose container names no
package document, is refused (`not an EPUB: …`), and so is one whose package
document is missing. So is a book whose pages are encrypted, as DRM leaves
one (`encrypted EPUB: …`), by what `META-INF/encryption.xml` lists; a book
whose fonts alone are obfuscated, or encrypted, is read, as a font is no
page. Every page is read within the book's one
[budget](../reference/limits.md): each part's bytes are counted before they
are inflated whole, each page's elements as the HTML reader makes them, and a
metadata field's text where it is read as HTML.
At most 100,000 spine items are read.

A file is recognised as an EPUB by its `mimetype`, whatever its name.
Images in the book are not read, by OCR or otherwise: a page's `<img>` is a
figure, as on a web page.
