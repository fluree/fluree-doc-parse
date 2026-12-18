# Speech fixtures

A sentence synthesised by FFmpeg 8.0's `flite` source (CMU Flite, the `slt`
voice): no recording of a person, nothing in the world. Dedicated to the
public domain (CC0 1.0).

> The harbour opens at nine in the morning, and the last ship leaves at noon.

4.48 seconds, 16 kHz mono. `speech.mp4` puts it beside FFmpeg's `testsrc`
colour bars. They are what `tests/whisper_engine.rs` hears with a real model.

```sh
T="The harbour opens at nine in the morning, and the last ship leaves at noon."
ffmpeg -f lavfi -i "flite=text='$T':voice=slt" -ar 16000 -ac 1 -c:a flac -sample_fmt s16 speech.flac
ffmpeg -i speech.flac -ac 1 -ar 16000 -c:a libmp3lame -b:a 16k speech.mp3
ffmpeg -f lavfi -i "testsrc=size=64x48:rate=5" -i speech.flac -ac 1 -ar 16000 \
    -c:v libx264 -preset ultrafast -crf 40 -c:a aac -b:a 16k -shortest speech.mp4
```

`speech-subtitled.mkv` is `speech.mp3` with two subtitle tracks, the first,
in French, the default, and no language on its sound: the language Whisper
hears is what chooses the second (`fluree-doc-cli`'s
`tests/media_subtitles.rs`).

```sh
printf '1\n00:00:00,100 --> 00:00:04,300\nLe port ouvre à neuf heures du matin.\n' >fr.srt
printf '1\n00:00:00,100 --> 00:00:04,300\nThe harbour opens at nine in the morning.\n' >en.srt
ffmpeg -i speech.mp3 -i fr.srt -i en.srt -map 0:a -map 1 -map 2 -c:a copy -c:s srt \
    -metadata:s:s:0 language=fre -metadata:s:s:1 language=eng -disposition:s:0 default \
    -fflags +bitexact speech-subtitled.mkv
```
