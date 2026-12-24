# Media fixtures

Short recordings made by FFmpeg 8.0 from its synthetic test sources: a sine
tone (`sine`) and a test pattern of colour bars with a counter (`testsrc`).
Nothing here is a recording of a person or of anything in the world; they
carry no copyright and are dedicated to the public domain (CC0 1.0).

Two seconds each, at the lowest rates the encoders take, so the whole set
stays under 200 KB. They are the regression net of the container readers:
`tests/fixtures.rs` checks each is recognised by its content and read as
`ffprobe` reads it. They also seed the `media` fuzz target
(`fuzz/make_seeds.py`).

Made with (`A`: the tone, `V`: the pattern):

```sh
A="-f lavfi -i sine=frequency=440:duration=2:sample_rate=8000"
A4="-f lavfi -i sine=frequency=440:duration=2:sample_rate=4000"
A48="-f lavfi -i sine=frequency=440:duration=2:sample_rate=48000"
V="-f lavfi -i testsrc=size=64x48:rate=5:duration=2"
ffmpeg $A4 -ac 1 -c:a pcm_u8 tone.wav
ffmpeg $A4 -ac 1 tone.aiff
ffmpeg $A4 -ac 1 -c:a flac -sample_fmt s16 tone.flac
ffmpeg $A -ac 1 -c:a libmp3lame -b:a 8k tone.mp3
ffmpeg $A -ac 1 -c:a aac -b:a 8k tone.aac
ffmpeg $A -ac 1 -c:a aac -b:a 8k tone.m4a
ffmpeg -itsoffset 6 -i tone.m4a -c copy late.m4a   # an edit list that starts it 6 s in
ffmpeg -copyts -itsoffset 7 -i tone.opus -c copy late.opus   # its first page timed 7 s in
ffmpeg $A -ac 1 -c:a libvorbis -q:a 0 tone.ogg
ffmpeg $A48 -ac 1 -c:a libopus -b:a 6k tone.opus
ffmpeg $A -ac 1 -c:a libopus -b:a 6k tone.webm
ffmpeg $A48 -ac 1 -c:a libopus -b:a 6k -live 1 -f webm live.webm
ffmpeg $V $A -ac 1 -c:v libx264 -preset ultrafast -crf 40 -c:a aac -b:a 8k -shortest bars.mp4
ffmpeg $V $A -ac 1 -c:v libx264 -preset ultrafast -crf 40 -c:a aac -b:a 8k -shortest -f mov bars.mov
ffmpeg $V $A -ac 1 -c:v mpeg4 -q:v 31 -c:a aac -b:a 8k -shortest bars.3gp
ffmpeg $V $A48 -ac 1 -c:v libvpx -b:v 20k -c:a libopus -b:a 6k -shortest bars.webm
ffmpeg $V $A -ac 1 -c:v mpeg4 -q:v 31 -c:a libmp3lame -b:a 8k -shortest bars.mkv
ffmpeg $V $A -ac 1 -c:v mpeg4 -q:v 31 -c:a libmp3lame -b:a 8k -shortest bars.avi
ffmpeg $V $A -ac 1 -c:v mpeg2video -q:v 31 -c:a mp2 -b:a 32k -shortest bars.ts
ffmpeg $V $A -ac 1 -c:v mpeg2video -q:v 31 -c:a mp2 -b:a 32k -shortest -f vob bars.mpg
ffmpeg $V $A -ac 1 -c:v flv -q:v 31 -c:a libmp3lame -b:a 8k -ar 11025 -shortest bars.flv
ffmpeg $V $A -ac 1 -c:v wmv2 -q:v 31 -c:a wmav2 -b:a 24k -shortest bars.wmv
ffmpeg -f lavfi -i testsrc=size=64x48:rate=5:duration=2 -c:v libx264 -preset ultrafast -crf 40 \
    -g 5 -movflags frag_keyframe+empty_moov -an fragmented.mp4
```

`tone-he.m4a` is `tone.m4a` with its `AudioSpecificConfig` signalling
HE-AAC: the last byte of `15 88 56 e5 00` made `c0` (spectral band
replication, 16 kHz). No encoder of HE-AAC is free to ship, so its packets
carry no replication data: it is decoded as HE-AAC, at twice its core's
rate, with nothing in the upper band.

`live.webm` is written as a browser's `MediaRecorder` writes one: the
segment's and the clusters' sizes unknown, no duration. `fragmented.mp4`
times its samples in movie fragments only.

## Cut into parts and frames

The fixtures of `tests/split.rs` and of the frame selection's unit tests,
made by the same FFmpeg from the same kind of synthetic sources, under the
same terms (CC0 1.0). The sound of each is one second or two:

```sh
A1="-f lavfi -i sine=frequency=440:duration=1:sample_rate=4000"
ffmpeg $A1 -ac 1 -c:a pcm_s16be pcm.mov
ffmpeg $A1 -ac 1 -c:a pcm_u8 pcm.avi
ffmpeg $A1 -ac 1 -c:a flac flac.mkv
ffmpeg $A1 -ac 1 -c:a flac flac.oga
ffmpeg -f lavfi -i sine=frequency=440:duration=2:sample_rate=8000 -ac 1 -c:a libvorbis -q:a 0 vorbis.mkv
ffmpeg -f lavfi -i sine=frequency=440:duration=1:sample_rate=32000 -ac 1 -c:a ac3 -b:a 32k ac3.mkv
```

`slides.mp4` is a hundred seconds of slides, 320 × 180 at two frames a
second: a title and a line of black text on one white ground, replaced at
10, 20, 30 and 33 s, the last left to the end. It is the change of picture
hardest to see, since most of the picture stays as it was. `sparse-h264.mp4` is 130
seconds of one moving test card with a single keyframe, at the start: no
place to cut it, and the frames at each minute are decoded from there.

```sh
T() { echo "drawtext=font=DejaVu Sans:fontsize=$4:x=20:y=$3:text='$1':enable='$2'"; }
L() { echo "$(T "$1" "$3" 20 22),$(T "$2" "$3" 70 12)"; }
ffmpeg -f lavfi -i "color=c=white:s=320x180:r=2:d=100,\
$(L 'Quarterly results' 'Revenue grew in every region' 'lt(t,10)'),\
$(L 'Outlook for next year' 'Two products are planned' 'between(t,10,19.9)'),\
$(L 'Hiring plan' 'Ten engineers and a designer' 'between(t,20,29.9)'),\
$(L Risks 'Supply and currency' 'between(t,30,32.9)'),\
$(L Questions 'Thank you for listening' 'gte(t,33)')" \
  -c:v libx264 -preset veryslow -crf 36 -g 20 -pix_fmt yuv420p slides.mp4
ffmpeg -f lavfi -i testsrc2=size=64x36:rate=1:duration=130 -c:v libx264 -preset ultrafast \
  -crf 51 -pix_fmt yuv420p -x264-params keyint=1000:min-keyint=1000:scenecut=0 sparse-h264.mp4
```

`seg*` are four seconds of a moving test card, 64 × 48 at ten frames a
second, a keyframe every second (`-g 10`), with a tone: one file per way a
video is cut into segments (`tests/segment.rs`). The H.264 ones have
B-frames (`-bf 2`), but for the AVI, which has none.

```sh
A="-f lavfi -i sine=frequency=440:duration=4:sample_rate=8000"
A48="-f lavfi -i sine=frequency=440:duration=4:sample_rate=48000"
V="-f lavfi -i testsrc=size=64x48:rate=10:duration=4"
X="-c:v libx264 -preset ultrafast -crf 40 -g 10 -bf 2 -pix_fmt yuv420p -profile:v main"
ffmpeg $V $A -ac 1 $X -c:a aac -b:a 8k -shortest seg.mp4
ffmpeg $V $A -ac 1 $X -c:a aac -b:a 8k -shortest seg-h264.mkv
ffmpeg $V $A -ac 1 $X -c:a aac -b:a 8k -ar 11025 -shortest seg.flv
ffmpeg $V $A -ac 1 $X -c:a aac -b:a 8k -shortest seg.ts
ffmpeg $V $A48 -ac 1 -c:v libvpx-vp9 -b:v 20k -g 10 -c:a libopus -b:a 6k -shortest seg-vp9.webm
ffmpeg $V $A -ac 1 -c:v mpeg4 -q:v 31 -g 10 -c:a libmp3lame -b:a 8k -shortest seg.avi
ffmpeg $V $A -ac 1 -c:v libx264 -preset ultrafast -crf 40 -g 10 -bf 0 -pix_fmt yuv420p \
  -c:a libmp3lame -b:a 8k -shortest seg-h264.avi
```

`late.*` are four seconds of a test card whose tone starts after the first;
`trimmed.mp4` is cut 1.4 s in, between two keyframes, by its edit list; and
`from-ten.mkv` keeps the times it had ten seconds into a longer recording:

```sh
V="-f lavfi -i testsrc=size=64x48:rate=5:duration=4"
A="-itsoffset 1 -f lavfi -i sine=frequency=440:duration=3:sample_rate=8000"
X="-c:v libx264 -preset ultrafast -crf 40 -g 5 -ac 1 -c:a aac -b:a 8k"
ffmpeg $V $A $X late.mp4
ffmpeg $V $A $X late.mkv
ffmpeg $V $A $X late.ts
ffmpeg $V $A $X -ar 11025 late.flv
ffmpeg $V $A -c:v mpeg2video -r 25 -q:v 31 -g 5 -ac 1 -c:a mp2 -b:a 32k -f vob late.mpg
ffmpeg -f lavfi -i testsrc=size=64x48:rate=5:duration=6 \
  -f lavfi -i sine=frequency=440:duration=6:sample_rate=8000 \
  -c:v libx264 -preset ultrafast -crf 40 -g 10 -ac 1 -c:a aac -b:a 8k whole.mp4
ffmpeg -ss 1.4 -i whole.mp4 -c copy trimmed.mp4
ffmpeg -itsoffset 10 -i whole.mp4 -c copy -avoid_negative_ts disabled from-ten.mkv
```

`rotated.mp4`, `.mov` and `.mkv` are `seg.mp4` marked as filmed by a phone
held upright, to be turned by 90° when shown: the track header's matrix in
the first two, the projection's roll in the third. `rotated-back.mkv` is
turned the other way, a roll below nought.

```sh
for x in mp4 mov mkv; do ffmpeg -display_rotation 90 -i seg.mp4 -c copy -fflags +bitexact rotated.$x; done
ffmpeg -display_rotation -90 -i seg.mp4 -c copy -fflags +bitexact rotated-back.mkv
```

`edits.mp4` is `seg.mp4` with an edit list that plays two stretches of it,
which FFmpeg reads and does not write (`edits/edits.py`):

```sh
python3 edits/edits.py seg.mp4 edits.mp4 0.5-1.5 2-3
```

`subs*` are two seconds of a test card and a tone with text subtitle
tracks, read without decoding (`src/subtitles/`); `subtitles/` holds the
cue files they are muxed from (`speech.srt`, its second cue two voices
marked by dashes; `speech.vtt`, its voices tagged `<v>`; `speech.ass`, its
speakers in the `Name` field, with style overrides and a drawing to drop).
`subs.mp4` holds two `tx3g` tracks: English, default and titled, and
French, flagged forced and for the hard of hearing. `subs.mkv` holds
SubRip (English, titled, not default), ASS (`en-GB`, default, for the hard
of hearing), WebVTT (German, forced) and SSA (French; FFmpeg writes it as
`S_TEXT/ASS`); its WebVTT track is `D_WEBVTT/SUBTITLES`, as FFmpeg writes
it in Matroska too. `subs.webm` holds one WebVTT track, its sound's
language not declared. Hostile tracks, and each codec ID and compression
again, are built byte by byte in the unit tests.

```sh
V="-f lavfi -i testsrc=size=64x48:rate=5:duration=2"
A="-f lavfi -i sine=frequency=440:duration=2:sample_rate=8000"
cd subtitles
ffmpeg $V $A -i speech.srt -i speech.vtt -map 0 -map 1 -map 2 -map 3 -ac 1 \
  -c:v libx264 -preset ultrafast -crf 40 -c:a aac -b:a 8k -c:s mov_text \
  -metadata:s:a:0 language=eng -metadata:s:s:0 language=eng -metadata:s:s:0 title=English \
  -metadata:s:s:1 language=fra -disposition:s:0 default \
  -disposition:s:1 forced+hearing_impaired -shortest ../subs.mp4
ffmpeg $V $A -i speech.srt -i speech.ass -i speech.vtt -i speech.ass \
  -map 0 -map 1 -map 2 -map 3 -map 4 -map 5 -ac 1 -c:v mpeg4 -q:v 31 \
  -c:a libmp3lame -b:a 8k -c:s:0 srt -c:s:1 ass -c:s:2 webvtt -c:s:3 ssa \
  -metadata:s:a:0 language=eng -metadata:s:s:0 language=eng -metadata:s:s:0 title=English \
  -metadata:s:s:1 language=en-GB -metadata:s:s:2 language=deu -metadata:s:s:3 language=fre \
  -disposition:s:0 0 -disposition:s:1 default+hearing_impaired -disposition:s:2 forced \
  -disposition:s:3 0 -shortest ../subs.mkv
ffmpeg $V -f lavfi -i sine=frequency=440:duration=2:sample_rate=48000 -i speech.vtt \
  -map 0 -map 1 -map 2 -ac 1 -c:v libvpx -b:v 20k -c:a libopus -b:a 6k -c:s webvtt \
  -metadata:s:s:0 language=eng -shortest ../subs.webm
```

`subs-wvtt.mp4` is one WebVTT track in MP4 (`wvtt`, ISO/IEC 14496-30), the
cues of `speech.vtt` with a third voice-less one and gaps between them
(`vtte`), and no sound or picture: FFmpeg reads `wvtt` but does not write
it, so `subtitles/wvtt.py` writes the file box by box (`python3
subtitles/wvtt.py subs-wvtt.mp4`); `ffprobe` reads it back as a `wvtt`
track in English.

`subs-chapters.mp4` holds chapters (`subtitles/chapters.txt`), which
FFmpeg writes as a QuickTime `text` track that the others name in a `tref`
`chap` box; its sample entry is renamed `tx3g`, as Apple's chapter tracks
are, so that only the reference tells it from subtitles:

```sh
ffmpeg $V $A -i subtitles/chapters.txt -map 0 -map 1 -map_chapters 2 -ac 1 \
  -c:v libx264 -preset ultrafast -crf 40 -c:a aac -b:a 8k \
  -metadata:s:a:0 language=eng -shortest chapters.mp4
python3 -c "d = bytearray(open('chapters.mp4', 'rb').read()); i = d.index(b'\0\0\0Otext'); \
d[i + 4:i + 8] = b'tx3g'; open('subs-chapters.mp4', 'wb').write(d)"
```

`subs-fragmented.mp4` is `speech.srt` as a `tx3g` track in a fragmented
MP4, its samples in movie fragments only. FFmpeg's fragmenting muxer moves
the cues by the sound's 128 ms of priming and drops the gap between them;
`ffprobe -show_packets` reads the same times.

```sh
ffmpeg $V $A -i subtitles/speech.srt -map 0 -map 1 -map 2 -ac 1 \
  -c:v libx264 -preset ultrafast -crf 40 -g 5 -c:a aac -b:a 8k -c:s mov_text \
  -metadata:s:a:0 language=eng -metadata:s:s:0 language=eng -disposition:s:0 default \
  -movflags frag_keyframe+empty_moov -shortest subs-fragmented.mp4
```

`subs-mkvmerge.mkv` is the codec IDs and compression FFmpeg does not write,
as mkvmerge (MKVToolNix 99.0, its AppImage) writes them: `S_TEXT/SSA`
(`speech.ssa`, a v4.00 script; French), `S_TEXT/WEBVTT` (`speech-ids.vtt`,
its cues with identifiers, settings and a `NOTE` between them, which
mkvmerge puts in each block's BlockAddition; English, default), SubRip
compressed by zlib (`italic.srt`, its lines stored CRLF; German) and ASS
compressed by zlib (`speech.ass`; English, not default), beside the
picture and a tone in Matroska. `subs-stripped.mkv` is `italic.srt` muxed
the same way and rewritten by `subtitles/strip.py` to store its blocks by
header stripping, which no muxer writes for text: each block's opening
`<i>` taken off and written once as the track's `ContentCompSettings`;
FFmpeg reads its cues back whole.

```sh
ffmpeg $V $A -ac 1 -c:v mpeg4 -q:v 31 -c:a libmp3lame -b:a 8k \
  -metadata:s:a:0 language=eng -shortest av.mkv
cd subtitles
mkvmerge -o ../subs-mkvmerge.mkv ../av.mkv \
  --language 0:fre --track-name 0:Français speech.ssa \
  --language 0:eng --default-track-flag 0:yes speech-ids.vtt \
  --language 0:deu --compression 0:zlib --default-track-flag 0:no italic.srt \
  --language 0:en --compression 0:zlib --default-track-flag 0:no speech.ass
mkvmerge -o srt.mkv ../av.mkv --language 0:deu italic.srt
python3 strip.py srt.mkv ../subs-stripped.mkv
```

`subs-apple.mov` tags its tracks as Apple's QuickTime File Format
specification does (`elng` over `mdhd`, `tagc` media characteristics, a
forced-only track paired by a `forc` reference, its cues marked `frcd`):
written box by box by `subtitles/apple.py` (`python3 subtitles/apple.py
subs-apple.mov`), from the specification, not by an Apple tool; `ffprobe`
reads its three tracks and their cues.

`tracks.*` hold two sound tracks, English silence then a French tone, so
that what was read tells which: the second flagged as the default in the MP4
and the Matroska, the first in `tracks.mka`, none flagged in the transport
stream, and neither language nor default in the AVI and the program stream.
The Matroska has English (default) and French subtitles beside them.

```sh
V="-f lavfi -i testsrc=size=64x48:rate=10:duration=3"
A="-f lavfi -i anullsrc=r=16000:cl=mono -f lavfi -i sine=frequency=440:sample_rate=16000"
M="-map 0 -map 1 -map 2 -t 3 -metadata:s:a:0 language=eng -metadata:s:a:1 language=fra \
  -metadata:s:a:1 title=Doublage -disposition:a:0 0 -disposition:a:1 default"
X="-c:v libx264 -preset ultrafast -crf 40 -g 10 -bf 0 -pix_fmt yuv420p"
ffmpeg $V $A $M $X -c:a aac -b:a 16k tracks.mp4
ffmpeg $V $A $M $X -c:a aac -b:a 16k tracks.ts
ffmpeg $V $A $M $X -c:a libmp3lame -b:a:0 8k -b:a:1 16k tracks.avi
ffmpeg $V $A -i subtitles/speech.srt -i subtitles/speech.srt $M -map 3 -map 4 $X -c:a libopus -c:s srt \
  -b:a 12k -metadata:s:s:0 language=eng -metadata:s:s:1 language=fra -disposition:s:0 default tracks.mkv
ffmpeg $A -map 0 -map 1 -t 3 -metadata:s:a:0 language=eng -metadata:s:a:1 language=fra \
  -disposition:a:0 default -disposition:a:1 0 -c:a flac tracks.mka
ffmpeg $V $A -map 0 -map 1 -map 2 -t 3 -c:v mpeg1video -r 25 -q:v 31 -c:a mp2 -b:a 32k tracks.mpg
```
