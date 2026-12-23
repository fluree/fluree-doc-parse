# Outlook messages from other projects' test files

Real `.msg` files that pin how the Outlook reader picks the code page of a
message's 8-bit strings and of its HTML body
([Outlook messages](../../../../../docs/inputs/email.md)). The test that
reads them is `tests/msg_code_pages.rs`.

Each is a copy, unchanged, of a test file of a project published under the
Apache License 2.0, the license this repository is under
([LICENSE](../../../../../LICENSE)). Each file's SHA-256 is that of the
copy taken.

## Apache POI

<https://github.com/apache/poi>, `test-data/hsmf/`, at commit
`8e751e86c9cb41a2c9e74039a413a14b0e500143`. Apache License 2.0.

> Apache POI
> Copyright 2003-2026 The Apache Software Foundation
>
> This product includes software developed at
> The Apache Software Foundation (https://www.apache.org/).

The lines above are those of Apache POI's `NOTICE` file, which the
Apache License 2.0 asks to be kept with copies of its work.

| File | Upstream name | Bytes | SHA-256 | What it pins |
| --- | --- | --: | --- | --- |
| `poi-ASCII_UTF-8_CP1252_LCID1031.msg` | `ASCII_UTF-8_CP1252_LCID1031.msg` | 3584 | `ddbbbdfa745caf868120d3847a408beb08d441b8f4baf8b86b081e8dd1b7c27d` | Declared UTF-8 under German, strings in Windows-1252: `öäü` |
| `poi-ASCII_UTF-8_CP1252_LCID1031_HTML.msg` | `ASCII_UTF-8_CP1252_LCID1031_HTML.msg` | 3584 | `da9c8731ac16dde690493a8ca0d96323d36ea4300dc7d34614292f18d9b58eb8` | The same, with an HTML body |
| `poi-HTMLBodyBinary_UTF-8.msg` | `HTMLBodyBinary_UTF-8.msg` | 3584 | `6e6a9b5ad0045dae5477608bc67827741f074f61c80d6f005466ae931894d336` | A subject in Windows-1252 beside an HTML body in UTF-8 |
| `poi-HTMLBodyBinary_CP1251.msg` | `HTMLBodyBinary_CP1251.msg` | 3584 | `fbab3d7d2ba92ad8cd917c3ce220f5efec19f5a21afab823ed1f9cf1d584792c` | Declared Windows-1251 under German: the subject reads `цдь`, not `öäü` (a known limit); the HTML body Cyrillic |
| `poi-ASCII_CP1251_LCID1049.msg` | `ASCII_CP1251_LCID1049.msg` | 3584 | `591eb7aab7d3a16dc64845fec7c211c245eaa6489ba6df39602df5ca93180649` | Russian in Windows-1251, as declared |

## msgreader

<https://github.com/HiraokaHyperTools/msgreader>, `test/`, at commit
`3ac08a088d32f120e3ec4e8e917a26820d24dc3e`. Apache License 2.0.

> Copyright 2019 HIRAOKA HYPERS TOOLS, Inc.
> Copyright 2016 Yury Karpovich

| File | Upstream name | Bytes | SHA-256 | What it pins |
| --- | --- | --: | --- | --- |
| `msgreader-js-nonUnicodeCP932.msg` | `nonUnicodeCP932.msg` | 23552 | `4ed496f2d6af082662b8af96c55b3338763d39206d34c46753bc720063096f06` | Declared ISO-2022-JP under Japanese, strings in Shift_JIS |
| `msgreader-js-contactAnsi.msg` | `contactAnsi.msg` | 30208 | `79b82e21d032cca26d25cacb2092b36f25e0f463d3c78b7067cc2a10cca9dc9d` | The same, a subject alone |
| `msgreader-js-msgInMsg.msg` | `msgInMsg.msg` | 45056 | `239e199b7c617d97608ccd6fd4f44f86647695aebfe3c81596ea5b641eab2602` | Unicode strings, a message attached whole, in Japanese |

Files of projects under other licenses (GPL-3.0 among them) are not taken
here.
