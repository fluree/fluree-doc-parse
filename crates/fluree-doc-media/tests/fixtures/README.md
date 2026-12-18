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
ffmpeg -f lavfi -i sine=frequency=440:duration=2:sample_rate=8000 -ac 1 -c:a libvorbis -q:a 0 vorbis.mkv
ffmpeg -f lavfi -i sine=frequency=440:duration=1:sample_rate=32000 -ac 1 -c:a ac3 -b:a 32k ac3.mkv
```

`cuts*` are four shots of ten seconds, one frame a second, 128 × 72: a
moving test card (`testsrc2`), colour bars (`smptebars`), a fractal zoom
(`mandelbrot`) and a colour test card (`rgbtestsrc`), so the cuts are at 10,
20 and 30 s; a keyframe every four seconds and one at each cut. `sparse-*`
are 130 seconds of one moving test card with a single keyframe, at the
start, so the frames at each minute are decoded from it.

```sh
S="size=128x72:rate=1"
CUTS="-f lavfi -i testsrc2=$S:duration=10 -f lavfi -i smptebars=$S:duration=10 \
  -t 10 -f lavfi -i mandelbrot=$S -f lavfi -i rgbtestsrc=$S:duration=10 \
  -filter_complex [0:v][1:v][2:v][3:v]concat=n=4:v=1:a=0[v] -map [v]"
K="-g 4 -force_key_frames 0,10,20,30"
ffmpeg $CUTS -c:v libvpx -b:v 10k -crf 50 -qmax 63 $K cuts.webm
ffmpeg $CUTS -c:v libaom-av1 -cpu-used 8 -crf 60 $K cuts-av1.mp4
ffmpeg $CUTS -c:v libx264 -preset ultrafast -crf 45 $K -pix_fmt yuv420p cuts-h264.mp4
T="-f lavfi -i testsrc2=size=64x36:rate=1:duration=130"
ffmpeg $T -c:v libx264 -preset ultrafast -crf 51 -pix_fmt yuv420p \
  -x264-params keyint=1000:min-keyint=1000:scenecut=0 sparse-h264.mp4
ffmpeg $T -c:v libaom-av1 -cpu-used 8 -crf 63 -g 1000 -keyint_min 1000 sparse-av1.mkv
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
