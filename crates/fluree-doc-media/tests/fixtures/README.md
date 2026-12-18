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
