use super::*;

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

fn texts(t: &TextTrack) -> Vec<&str> {
    t.cues.iter().map(|c| c.text.as_str()).collect()
}

#[test]
fn every_text_track_of_the_fixtures_is_read_with_what_its_container_says() {
    // (file, the speech's language, each track: id, format, language,
    // default, forced, hearing-impaired, its cues' text)
    type Expected<'a> = (
        u64,
        Format,
        Option<&'a str>,
        bool,
        bool,
        bool,
        &'a [&'a str],
    );
    let cases: &[(&str, Option<&str>, &[Expected])] = &[
        (
            "subs.mp4",
            Some("eng"),
            &[
                (
                    3,
                    Format::TimedText,
                    Some("eng"),
                    true,
                    false,
                    false,
                    &["Good morning.", "- Morning.\n- Ready?"],
                ),
                (
                    4,
                    Format::TimedText,
                    Some("fra"),
                    false,
                    true,
                    true,
                    &["Good morning.", "Morning, ready?"],
                ),
            ],
        ),
        (
            "subs.mkv",
            Some("eng"),
            &[
                (
                    3,
                    Format::SubRip,
                    Some("eng"),
                    false,
                    false,
                    false,
                    &["Good morning.", "- Morning.\n- Ready?"],
                ),
                (
                    4,
                    Format::Ass,
                    Some("en-GB"),
                    true,
                    false,
                    true,
                    &["<v Ada Park>Good morning,\nall.", "<v Ben Ode>Morning."],
                ),
                (
                    5,
                    Format::WebVtt,
                    Some("deu"),
                    false,
                    true,
                    false,
                    &["Good morning.", "Morning, <i>ready</i>?"],
                ),
                (
                    6,
                    Format::Ass,
                    Some("fre"),
                    false,
                    false,
                    false,
                    &["<v Ada Park>Good morning,\nall.", "<v Ben Ode>Morning."],
                ),
            ],
        ),
        (
            "subs.webm",
            None,
            &[(
                3,
                Format::WebVtt,
                Some("eng"),
                false,
                false,
                false,
                &["Good morning.", "Morning, <i>ready</i>?"],
            )],
        ),
        (
            "subs-wvtt.mp4",
            None,
            &[(
                1,
                Format::WebVtt,
                Some("eng"),
                true,
                false,
                false,
                &["<v Ada Park>Good morning.", "<v Ben Ode>Morning.", "Ready?"],
            )],
        ),
        (
            "subs-fragmented.mp4",
            Some("eng"),
            &[(
                3,
                Format::TimedText,
                Some("eng"),
                true,
                false,
                false,
                &["Good morning.", "- Morning.\n- Ready?"],
            )],
        ),
        (
            "subs-mkvmerge.mkv",
            Some("en"),
            &[
                (
                    3,
                    Format::Ssa,
                    Some("fr"),
                    true,
                    false,
                    false,
                    &["<v Ada Park>Bonjour\nà tous.", "<v Ben Ode>Prêts ?"],
                ),
                (
                    4,
                    Format::WebVtt,
                    Some("en"),
                    true,
                    false,
                    false,
                    &[
                        "<v Ada Park>Good morning.",
                        "<v Ben Ode>Morning, <i>ready</i>?",
                    ],
                ),
                (
                    5,
                    Format::SubRip,
                    Some("de"),
                    false,
                    false,
                    false,
                    &["<i>Guten Morgen.</i>", "<i>Morgen.</i>\n- Bereit?"],
                ),
                (
                    6,
                    Format::Ass,
                    Some("en"),
                    false,
                    false,
                    false,
                    &["<v Ada Park>Good morning,\nall.", "<v Ben Ode>Morning."],
                ),
            ],
        ),
        (
            "subs-stripped.mkv",
            Some("en"),
            &[(
                3,
                Format::SubRip,
                Some("de"),
                true,
                false,
                false,
                &["<i>Guten Morgen.</i>", "<i>Morgen.</i>\n- Bereit?"],
            )],
        ),
        (
            "subs-apple.mov",
            Some("en-US"),
            &[
                (
                    2,
                    Format::TimedText,
                    Some("en-US"),
                    true,
                    false,
                    true,
                    &["Good morning.", "[door closes] Morning."],
                ),
                (
                    3,
                    Format::TimedText,
                    Some("en-US"),
                    false,
                    true,
                    false,
                    &["EXIT"],
                ),
            ],
        ),
    ];
    for (file, speech, expected) in cases {
        let s = subtitles(&fixture(file));
        assert_eq!(s.audio_language.as_deref(), *speech, "{file}");
        assert_eq!(s.tracks.len(), expected.len(), "{file}");
        for (t, (id, format, language, default, forced, hi, cues)) in s.tracks.iter().zip(*expected)
        {
            assert_eq!(
                (
                    t.id,
                    t.format,
                    t.language.as_deref(),
                    t.default,
                    t.forced,
                    t.hearing_impaired
                ),
                (*id, *format, *language, *default, *forced, *hi),
                "{file}: {}",
                t.describe()
            );
            assert_eq!(texts(t), *cues, "{file}: {}", t.describe());
            assert!(t.dropped.is_empty() && !t.truncated && t.unreadable.is_none());
        }
    }
    // Times as the files state them, in milliseconds.
    let s = subtitles(&fixture("subs.mkv"));
    let c = &s.tracks[0].cues;
    assert_eq!(
        (c[0].start_ms, c[0].end_ms, c[1].start_ms, c[1].end_ms),
        (200, 1000, 1100, 1900)
    );
}

#[test]
fn a_chapter_track_is_no_subtitles_whatever_its_sample_entry() {
    // Its titles last their chapters: taken as cues, they would cover the
    // whole recording and be chosen as its speech.
    let s = subtitles(&fixture("subs-chapters.mp4"));
    assert!(s.tracks.is_empty() && s.unread.is_empty(), "{s:?}");
    assert_eq!(s.audio_language.as_deref(), Some("eng"));
}

#[test]
fn the_track_in_the_speech_s_language_not_forced_is_chosen() {
    let s = subtitles(&fixture("subs.mp4"));
    assert_eq!(select(&s).verdicts, vec![Verdict::Chosen, Verdict::Forced]);
    // Two English tracks pass: the one for the hard of hearing, default or
    // not, comes after the other. German is forced; French is another
    // language.
    let s = subtitles(&fixture("subs.mkv"));
    assert_eq!(
        select(&s).verdicts,
        vec![
            Verdict::Chosen,
            Verdict::Passed,
            Verdict::Forced,
            Verdict::OtherLanguage
        ]
    );
    // The speech's language not declared: only a default track counts.
    let s = subtitles(&fixture("subs.webm"));
    assert_eq!(
        select(&s),
        Selection {
            chosen: None,
            verdicts: vec![Verdict::NotDefault]
        }
    );
    assert_eq!(select_any(&s), Some(0));
    let s = subtitles(&fixture("subs-wvtt.mp4"));
    assert_eq!(select(&s).chosen, Some(0));
}

/// A track of `cues` (start, end) in seconds, saying `words`.
fn track(id: u64, language: Option<&str>, cues: &[(u64, u64)]) -> TextTrack {
    let mut t = TextTrack::new(id, Format::SubRip, language.map(String::from), None);
    t.cues = cues
        .iter()
        .map(|&(a, b)| Cue {
            start_ms: a * 1000,
            end_ms: b * 1000,
            text: "words".into(),
        })
        .collect();
    t
}

fn recording(language: Option<&str>, secs: u64, tracks: Vec<TextTrack>) -> Subtitles {
    Subtitles {
        tracks,
        has_audio: true,
        audio_language: language.map(String::from),
        unread: Vec::new(),
        duration_ms: Some(secs * 1000),
    }
}

#[test]
fn a_track_covering_much_less_than_another_or_than_the_floor_is_partial() {
    // A full track, and one of the same language with three cues of it
    // (forced subtitles not flagged so): a third of the other's coverage
    // is the bar.
    let full: Vec<(u64, u64)> = (0..300).map(|k| (k * 10, k * 10 + 6)).collect();
    let s = recording(
        Some("eng"),
        3000,
        vec![
            track(1, Some("eng"), &[(10, 13), (500, 504), (2000, 2002)]),
            track(2, Some("eng"), &full),
        ],
    );
    let sel = select(&s);
    assert_eq!(sel.chosen, Some(1));
    assert_eq!(
        sel.verdicts[0],
        Verdict::Partial {
            covered_ms: 9_000,
            needed_ms: 600_000
        }
    );
    // A translation counts as the other track: it is timed to the same
    // speech.
    let s = recording(
        Some("eng"),
        3000,
        vec![
            track(1, Some("eng"), &[(10, 13), (500, 504)]),
            track(2, Some("fre"), &full),
        ],
    );
    assert!(matches!(select(&s).verdicts[0], Verdict::Partial { .. }));
    assert_eq!(select(&s).chosen, None);
    // Alone, a track is held to 2 % of the duration: a dialogue-light film
    // (8.6 % covered, as measured) passes, a few cues of a long one do not.
    let s = recording(Some("eng"), 1000, vec![track(1, Some("eng"), &[(0, 86)])]);
    assert_eq!(select(&s).chosen, Some(0));
    let s = recording(Some("eng"), 1000, vec![track(1, Some("eng"), &[(0, 19)])]);
    assert_eq!(
        select(&s).verdicts[0],
        Verdict::Partial {
            covered_ms: 19_000,
            needed_ms: 20_000
        }
    );
    // Overlapping cues count once.
    let t = track(1, None, &[(0, 10), (5, 12), (20, 21)]);
    assert_eq!(t.covered_ms(), 13_000);
}

#[test]
fn languages_unknown_take_the_default_track_and_flags_by_name_count() {
    let mut a = track(1, None, &[(0, 50)]);
    let mut b = track(2, Some("eng"), &[(0, 50)]);
    // Speech of no declared language: the default track, whatever its own.
    b.default = true;
    let s = recording(None, 100, vec![a.clone(), b.clone()]);
    assert_eq!(
        select(&s).verdicts,
        vec![Verdict::NotDefault, Verdict::Chosen]
    );
    // A track of no declared language under English speech: the default
    // one only.
    b.default = false;
    a.default = true;
    let s = recording(Some("en"), 100, vec![a, b]);
    assert_eq!(select(&s).verdicts, vec![Verdict::Passed, Verdict::Chosen]);
    // Named forced or SDH, as players read a name.
    let t = TextTrack::new(
        1,
        Format::SubRip,
        Some("eng".into()),
        Some("English (Forced)".into()),
    );
    assert!(t.forced && !t.hearing_impaired);
    let t = TextTrack::new(1, Format::SubRip, None, Some("English SDH".into()));
    assert!(t.hearing_impaired);
    let t = TextTrack::new(
        1,
        Format::SubRip,
        Some("und".into()),
        Some("Concert".into()),
    );
    assert!(!t.forced && !t.hearing_impaired && t.language.is_none());
}

#[test]
fn a_track_s_cues_become_turns_with_their_speakers_and_the_reading_names_it() {
    let s = subtitles(&fixture("subs-wvtt.mp4"));
    let r = read_track(&s, 0).unwrap();
    let said: Vec<(&str, Option<&str>)> = r
        .elements
        .iter()
        .map(|e| {
            (
                e.text.as_str(),
                e.turn.as_ref().and_then(|t| t.speaker.as_deref()),
            )
        })
        .collect();
    assert_eq!(
        said,
        vec![
            ("Ada Park: Good morning.", Some("Ada Park")),
            ("Ben Ode: Morning.", Some("Ben Ode")),
            ("Ready?", None)
        ]
    );
    assert!(r
        .elements
        .iter()
        .all(|e| e.provenance == PROVENANCE && e.kind == "doco:Paragraph"));
    assert_eq!(r.elements[0].id, "elem-00001");
    let reading = &r.notes.subtitles[0];
    assert_eq!(
        (
            reading.format.as_str(),
            reading.track,
            reading.language.as_deref(),
            reading.cues
        ),
        ("WebVTT", Some(1), Some("eng"), Some(3))
    );
    assert!(r.notes.transcriptions.is_empty());
    // SubRip's dash marks a change of voice, as in a caption file; ASS
    // names its speakers.
    let s = subtitles(&fixture("subs.mkv"));
    let texts = |r: Reading| r.elements.into_iter().map(|e| e.text).collect::<Vec<_>>();
    assert_eq!(
        texts(read_track(&s, 0).unwrap()),
        vec!["Good morning.", "Morning.", "Ready?"]
    );
    assert_eq!(
        texts(read_track(&s, 1).unwrap()),
        vec!["Ada Park: Good morning, all.", "Ben Ode: Morning."]
    );
}

#[test]
fn sounds_written_for_the_hard_of_hearing_are_kept_as_written() {
    let mut t = track(1, Some("eng"), &[]);
    t.hearing_impaired = true;
    for (k, text) in ["[music]", "(door slams) Who's there?", "♪ la la ♪"]
        .iter()
        .enumerate()
    {
        t.cues.push(Cue {
            start_ms: k as u64 * 5000,
            end_ms: k as u64 * 5000 + 1000,
            text: (*text).into(),
        });
    }
    let r = read_track(&recording(Some("eng"), 20, vec![t]), 0).unwrap();
    let texts: Vec<&str> = r.elements.iter().map(|e| e.text.as_str()).collect();
    assert_eq!(
        texts,
        vec!["[music]", "(door slams) Who's there?", "♪ la la ♪"]
    );
    assert!(r.notes.subtitles[0].hearing_impaired);
}

#[test]
fn a_subtitle_file_named_for_a_recording_says_its_language_and_kind() {
    let n = |file| sidecar_name("talk", file);
    let plain = SidecarName {
        language: None,
        forced: false,
        hearing_impaired: false,
    };
    assert_eq!(n("talk.vtt"), Some(plain.clone()));
    assert_eq!(n("talk.SRT"), Some(plain));
    assert_eq!(n("talk.en.srt").unwrap().language.as_deref(), Some("en"));
    let sdh = n("talk.en.sdh.srt").unwrap();
    assert!(sdh.hearing_impaired && !sdh.forced);
    assert!(n("talk.fr.forced.vtt").unwrap().forced);
    // Hindi alone, for the hard of hearing beside a language.
    let hindi = n("talk.hi.srt").unwrap();
    assert_eq!(hindi.language.as_deref(), Some("hi"));
    assert!(!hindi.hearing_impaired);
    let both = n("talk.hi.hi.srt").unwrap();
    assert_eq!(both.language.as_deref(), Some("hi"));
    assert!(both.hearing_impaired);
    for both in ["talk.en.hi.srt", "talk.hi.en.srt"] {
        let name = n(both).unwrap();
        assert_eq!(name.language.as_deref(), Some("en"), "{both}");
        assert!(name.hearing_impaired, "{both}");
    }
    for other in [
        "talk.txt",
        "talks.vtt",
        "talk.draft.vtt",
        "other.vtt",
        "talk.en.fr.vtt",
        "vtt",
    ] {
        assert_eq!(n(other), None, "{other}");
    }
}

#[test]
fn the_subtitle_file_beside_a_recording_is_the_one_its_speech_is_in() {
    let files = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
    let pick = |names: &[&str], lang: Option<&str>| {
        sidecar("talk", &files(names), lang).map(|(f, _)| f.to_string())
    };
    let all = [
        "talk.fr.srt",
        "talk.srt",
        "talk.vtt",
        "talk.en.srt",
        "other.vtt",
        "talk.mp4",
    ];
    assert_eq!(pick(&all, Some("fra")).as_deref(), Some("talk.vtt"));
    assert_eq!(
        pick(
            &["talk.fr.srt", "talk.en.sdh.srt", "talk.en.srt"],
            Some("eng")
        )
        .as_deref(),
        Some("talk.en.srt")
    );
    assert_eq!(
        pick(&["talk.fr.srt", "talk.en.sdh.srt"], Some("eng")).as_deref(),
        Some("talk.en.sdh.srt")
    );
    assert_eq!(pick(&["talk.fr.srt"], Some("eng")), None);
    // The speech's language not declared: a tagged file only if it is
    // the one.
    assert_eq!(pick(&["talk.fr.srt"], None).as_deref(), Some("talk.fr.srt"));
    assert_eq!(pick(&["talk.fr.srt", "talk.en.srt"], None), None);
    // Forced is never the speech.
    assert_eq!(
        pick(&["talk.forced.vtt", "talk.en.forced.srt"], Some("eng")),
        None
    );
}

/// A recording of `ms`, its speech declared English.
fn lasting(ms: u64) -> Subtitles {
    Subtitles {
        has_audio: true,
        audio_language: Some("eng".into()),
        duration_ms: Some(ms),
        ..Subtitles::default()
    }
}

/// A file is taken as it was put there, and said to be doubtful where a
/// track holding its cues would be turned down or cut.
#[test]
fn a_subtitle_file_is_held_to_its_recording_and_what_is_doubtful_noted() {
    let srt = |cues: &[(&str, &str)]| {
        let mut out = String::new();
        for (i, (span, text)) in cues.iter().enumerate() {
            out += &format!("{}\n{span}\n{text}\n\n", i + 1);
        }
        out.into_bytes()
    };
    let read = |cues: &[(&str, &str)], of: &Subtitles| {
        let r = read_subtitle_file(&srt(cues), "talk.srt", None, of).unwrap();
        let warned: Vec<(String, usize)> = r
            .notes
            .warnings
            .iter()
            .map(|w| (w.kind.clone(), w.count))
            .collect();
        let last = r.elements.last().unwrap().time_span().unwrap();
        (r.elements.len(), last.end_ms, warned)
    };
    let of = lasting(600_000);
    let full = ("00:00:01,000 --> 00:09:00,000", "It is all here.");
    assert_eq!(read(&[full], &of), (1, 540_000, vec![]));
    // One cue of two seconds in ten minutes.
    let one = [("00:00:01,000 --> 00:00:03,000", "Hello.")];
    let partial = (PARTIAL_SUBTITLES.to_string(), 1);
    assert_eq!(read(&one, &of), (1, 3_000, vec![partial]));
    // A cue as if from another film, and one running past the end.
    let past = [
        full,
        ("00:09:30,000 --> 00:12:00,000", "- The end."),
        ("01:40:00,000 --> 01:40:02,000", "- Elsewhere."),
    ];
    assert_eq!(
        read(&past, &of),
        (
            2,
            600_000,
            vec![
                (CLAMPED_TO_DURATION.to_string(), 1),
                (PAST_DURATION.to_string(), 1)
            ]
        )
    );
    // None of its cues within the recording: no subtitles of it.
    let elsewhere = srt(&past[2..]);
    let e = read_subtitle_file(&elsewhere, "talk.srt", None, &of).unwrap_err();
    assert!(e.to_string().contains("no cue within the recording"), "{e}");
    // The speech's language not declared, as of a track.
    let unknown = Subtitles {
        audio_language: None,
        ..of
    };
    let warned = vec![(SPEECH_LANGUAGE_UNKNOWN.to_string(), 1)];
    assert_eq!(read(&[full], &unknown), (1, 540_000, warned));
}

#[test]
fn a_subtitle_file_is_read_as_a_transcript_and_named_in_the_reading() {
    let vtt = fixture("subtitles/speech.vtt");
    let said = sidecar_name("talk", "talk.en.vtt");
    let r = read_subtitle_file(&vtt, "talk.en.vtt", said.as_ref(), &lasting(2000)).unwrap();
    assert_eq!(r.elements.len(), 2);
    assert_eq!(r.elements[0].text, "Ada Park: Good morning.");
    // Read by the transcript reader, its provenance its own.
    assert_eq!(r.elements[0].provenance, "vtt");
    let reading = &r.notes.subtitles[0];
    assert_eq!(
        (
            reading.file.as_deref(),
            reading.format.as_str(),
            reading.language.as_deref(),
            reading.track
        ),
        (Some("talk.en.vtt"), "WebVTT", Some("en"), None)
    );
    assert_eq!(reading.time, TimeSpan::new(0, 2000));
    assert_eq!(reading.cues, Some(2));
    // A file and a track of the same cues give the same turns: a dash
    // opening a line is another voice in both.
    let srt = fixture("subtitles/speech.srt");
    let from_file = read_subtitle_file(&srt, "talk.srt", None, &lasting(2000)).unwrap();
    let s = subtitles(&fixture("subs.mkv"));
    let from_track = read_track(&s, 0).unwrap();
    let said = |r: &Reading| {
        r.elements
            .iter()
            .map(|e| (e.text.clone(), e.turn.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(said(&from_file), said(&from_track));
    assert_eq!(said(&from_file).len(), 3);
    assert_eq!(from_file.elements[1].provenance, "srt");
    assert!(matches!(
        read_subtitle_file(b"not subtitles", "x.srt", None, &Subtitles::default()),
        Err(MediaError::Subtitles(_))
    ));
}

#[test]
fn turns_are_placed_among_what_the_picture_shows_by_their_time() {
    let at = |text: &str, start: u64, id: &str| Element {
        id: id.into(),
        time: Some(Box::new(TimeSpan::new(start, start + 500))),
        on_screen: true,
        ..Element::new("doco:Paragraph", text, "vlm", "model")
    };
    let untimed = Element {
        id: "elem-00002".into(),
        continues: Some("elem-00001".into()),
        ..Element::new("doco:Paragraph", "read on the frame", "ocr", "layout")
    };
    let turn = |text: &str, start: u64| Element {
        id: "elem-00001".into(),
        turn: Some(Turn::new(None, start, start + 900)),
        ..Element::new("doco:Paragraph", text, PROVENANCE, PROVENANCE)
    };
    let shown = vec![
        at("TITLE", 0, "elem-00001"),
        untimed,
        at("SLIDE", 2000, "elem-00003"),
    ];
    let out = with_turns(
        shown,
        vec![turn("hello", 0), turn("next", 1000), turn("last", 3000)],
    );
    let order: Vec<&str> = out.iter().map(|e| e.text.as_str()).collect();
    // At the same instant, what is shown first; an element with no time
    // stays after the one it follows.
    assert_eq!(
        order,
        vec![
            "TITLE",
            "read on the frame",
            "hello",
            "next",
            "SLIDE",
            "last"
        ]
    );
    let ids: Vec<&str> = out.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "elem-00001",
            "elem-00002",
            "elem-00003",
            "elem-00004",
            "elem-00005",
            "elem-00006"
        ]
    );
    // A reference follows the element it names, never a turn's old id.
    assert_eq!(out[1].continues.as_deref(), Some("elem-00001"));
}

// Hostile containers, built byte by byte.

/// An EBML element: its ID as written (its length marker in it), then its
/// size as an eight-byte variable-length integer.
fn el(id: u32, body: &[u8]) -> Vec<u8> {
    let id = id.to_be_bytes();
    let first = id.iter().position(|&b| b != 0).unwrap_or(3);
    let mut v = id[first..].to_vec();
    v.push(0x01);
    v.extend(&(body.len() as u64).to_be_bytes()[1..]);
    v.extend(body);
    v
}

fn uint_el(id: u32, n: u64) -> Vec<u8> {
    el(id, &n.to_be_bytes())
}

/// A Matroska file of a minute, of one subtitle track of `codec` (track
/// 1), `extra` in its entry, and a sound track; its clusters `clusters` (each a timestamp and its
/// blocks, as written).
fn mkv(codec: &str, extra: &[u8], clusters: &[(u64, Vec<Vec<u8>>)]) -> Vec<u8> {
    let header = el(0x1A45_DFA3, &el(0x4282, b"matroska"));
    let info = el(
        0x1549_A966,
        &[
            uint_el(0x2A_D7B1, 1_000_000),
            el(0x4489, &60_000.0f64.to_be_bytes()),
        ]
        .concat(),
    );
    // A sound track, so that the file is a recording of a duration.
    let audio = el(
        0xAE,
        &[uint_el(0xD7, 2), uint_el(0x83, 2), el(0x86, b"A_OPUS")].concat(),
    );
    let entry = [
        uint_el(0xD7, 1),
        uint_el(0x83, 17),
        el(0x86, codec.as_bytes()),
        el(0x22_B59C, b"eng"),
        extra.to_vec(),
    ]
    .concat();
    let tracks = el(0x1654_AE6B, &[audio, el(0xAE, &entry)].concat());
    let mut segment = [info, tracks].concat();
    for (time, blocks) in clusters {
        let mut c = uint_el(0xE7, *time);
        for b in blocks {
            c.extend(b);
        }
        segment.extend(el(0x1F43_B675, &c));
    }
    [header, el(0x1853_8067, &segment)].concat()
}

/// A block group of track 1 at `rel` from its cluster, lasting `duration`
/// (none where `None`), holding `payload`.
fn group(rel: i16, duration: Option<u64>, payload: &[u8]) -> Vec<u8> {
    let mut block = vec![0x81];
    block.extend(rel.to_be_bytes());
    block.push(0);
    block.extend(payload);
    let mut g = el(0xA1, &block);
    if let Some(d) = duration {
        g.extend(uint_el(0x9B, d));
    }
    el(0xA0, &g)
}

fn simple(rel: i16, flags: u8, payload: &[u8]) -> Vec<u8> {
    let mut block = vec![0x81];
    block.extend(rel.to_be_bytes());
    block.push(flags);
    block.extend(payload);
    el(0xA3, &block)
}

fn only(data: &[u8]) -> TextTrack {
    let mut s = subtitles(data);
    assert_eq!(s.tracks.len(), 1);
    s.tracks.remove(0)
}

#[test]
fn matroska_s_other_text_codecs_and_compressions_are_read() {
    // SSA, its event laid out as ASS's in Matroska.
    let t = only(&mkv(
        "S_TEXT/SSA",
        &[],
        &[(
            0,
            vec![group(
                100,
                Some(500),
                b"1,Marked=0,Default,Ada,0,0,0,,Hi {\\b1}there",
            )],
        )],
    ));
    assert_eq!(
        (t.format, texts(&t)),
        (Format::Ssa, vec!["<v Ada>Hi there"])
    );
    // Matroska's own WebVTT: the block is the cue's text alone.
    let t = only(&mkv(
        "S_TEXT/WEBVTT",
        &[],
        &[(0, vec![group(0, Some(500), b"<v Ben>Yes")])],
    ));
    assert_eq!((t.format, texts(&t)), (Format::WebVtt, vec!["<v Ben>Yes"]));
    // zlib-compressed blocks, the algorithm absent (zlib is the default).
    let packed = {
        use std::io::Write;
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(b"Inflated words.").unwrap();
        z.finish().unwrap()
    };
    let zlib = el(0x6D80, &el(0x6240, &el(0x5034, &[])));
    let t = only(&mkv(
        "S_TEXT/UTF8",
        &zlib,
        &[(
            0,
            vec![
                group(0, Some(500), &packed),
                group(600, Some(100), b"not zlib"),
            ],
        )],
    ));
    assert_eq!(texts(&t), vec!["Inflated words."]);
    assert_eq!(t.dropped.get(CUE_UNREADABLE), Some(&1));
    // Header stripping.
    let strip = el(
        0x6D80,
        &el(
            0x6240,
            &el(0x5034, &[uint_el(0x4254, 3), el(0x4255, b"Good ")].concat()),
        ),
    );
    let t = only(&mkv(
        "S_TEXT/UTF8",
        &strip,
        &[(0, vec![group(0, Some(500), b"morning.")])],
    ));
    assert_eq!(texts(&t), vec!["Good morning."]);
    // Encrypted, or compressed as nothing here reads: not read, said why.
    let lzo = el(0x6D80, &el(0x6240, &el(0x5034, &uint_el(0x4254, 2))));
    let t = only(&mkv(
        "S_TEXT/UTF8",
        &lzo,
        &[(0, vec![group(0, Some(500), b"x")])],
    ));
    assert!(t.cues.is_empty() && t.unreadable.as_deref().unwrap().contains("LZO"));
    let s = subtitles(&mkv("S_TEXT/UTF8", &lzo, &[]));
    assert!(matches!(select(&s).verdicts[0], Verdict::Unreadable(_)));
    // A bitmap track is listed as not read.
    let s = subtitles(&mkv("S_HDMV/PGS", &[], &[]));
    assert!(s.tracks.is_empty());
    assert_eq!(s.unread[0].codec, "S_HDMV/PGS");
}

#[test]
fn hostile_matroska_cues_are_bounded_and_kept_in_time() {
    // No duration: until the next cue, at most OPEN_CUE_MS; a time before
    // the segment's start is its start; a laced block is no cue; bytes
    // that are not UTF-8 are read as the replacement character.
    let t = only(&mkv(
        "S_TEXT/UTF8",
        &[],
        &[(
            0,
            vec![
                group(-500, None, b"early"),
                group(3000, None, b"open"),
                simple(30_000, 0x02, b"\x01laced"),
                simple(32_000, 0, b"bad \xFF\xFE bytes"),
            ],
        )],
    ));
    let spans: Vec<(u64, u64)> = t.cues.iter().map(|c| (c.start_ms, c.end_ms)).collect();
    assert_eq!(spans, vec![(0, 3000), (3000, 13_000), (32_000, 42_000)]);
    assert_eq!(t.cues[2].text, "bad \u{FFFD}\u{FFFD} bytes");
    // A ten-megabyte cue is dropped and counted, the rest read.
    let huge = vec![b'a'; 10 << 20];
    let t = only(&mkv(
        "S_TEXT/UTF8",
        &[],
        &[(
            0,
            vec![group(0, Some(10), &huge), group(100, Some(10), b"after")],
        )],
    ));
    assert_eq!(texts(&t), vec!["after"]);
    assert_eq!(t.dropped.get(CUE_TOO_LONG), Some(&1));
    // Cues starting past the recording's end are dropped, those running
    // past it cut.
    let t = only(&mkv(
        "S_TEXT/UTF8",
        &[],
        &[
            (59_000, vec![group(0, Some(5_000), b"cut")]),
            (70_000, vec![group(0, Some(5), b"past")]),
        ],
    ));
    assert_eq!(texts(&t), vec!["cut"]);
    assert_eq!(t.cues[0].end_ms, 60_000);
    assert_eq!(
        (
            t.dropped.get(PAST_DURATION),
            t.dropped.get(CLAMPED_TO_DURATION)
        ),
        (Some(&1), Some(&1))
    );
}

#[test]
fn no_more_tracks_are_read_than_a_recording_is_probed_for() {
    let entry = |n: u64| {
        let fields = [
            uint_el(0xD7, n),
            uint_el(0x83, 17),
            el(0x86, b"S_TEXT/UTF8"),
        ];
        el(0xAE, &fields.concat())
    };
    let entries: Vec<u8> = (1..=100).flat_map(entry).collect();
    let data = [
        el(0x1A45_DFA3, &el(0x4282, b"matroska")),
        el(0x1853_8067, &el(0x1654_AE6B, &entries)),
    ]
    .concat();
    let mut gather = super::Gather {
        cues: 0,
        bytes: 0,
        duration_ms: None,
    };
    let found = super::mkv::read(&data, &mut gather);
    assert_eq!(found.tracks.len(), crate::probe::MAX_TRACKS);
}

#[test]
fn a_file_of_more_cues_than_read_is_cut_at_the_limit_and_says_so() {
    let blocks: Vec<Vec<u8>> = (0..MAX_CUES + 10)
        .map(|_| group(0, Some(1), b"w"))
        .collect();
    let t = only(&mkv("S_TEXT/UTF8", &[], &[(0, blocks)]));
    assert_eq!(t.cues.len(), MAX_CUES);
    assert!(t.truncated && t.dropped.contains_key(PAST_CUE_LIMIT));
}

/// A box of `kind` holding `body`.
fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
    v.extend(kind);
    v.extend(body);
    v
}

/// A movie of one `tx3g` track: its sample tables `stts`, `stsc`, `stsz`,
/// `stco` as given, and `mdat` after the movie.
fn timed_text(tables: [Vec<u8>; 4], mdat: &[u8]) -> Vec<u8> {
    let mut mdhd = vec![0; 12];
    mdhd.extend(1000u32.to_be_bytes());
    mdhd.extend(10_000u32.to_be_bytes());
    mdhd.extend(0x15C7u16.to_be_bytes());
    mdhd.extend([0, 0]);
    let mut tkhd = vec![0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0];
    tkhd.extend(7u32.to_be_bytes());
    tkhd.resize(84, 0);
    let mut hdlr = vec![0; 8];
    hdlr.extend(b"sbtl");
    hdlr.resize(24, 0);
    let mut stsd = vec![0, 0, 0, 0, 0, 0, 0, 1];
    stsd.extend(bx(b"tx3g", &[0; 38]));
    let [stts, stsc, stsz, stco] = tables;
    let stbl = bx(
        b"stbl",
        &[
            bx(b"stsd", &stsd),
            bx(b"stts", &stts),
            bx(b"stsc", &stsc),
            bx(b"stsz", &stsz),
            bx(b"stco", &stco),
        ]
        .concat(),
    );
    let mdia = bx(
        b"mdia",
        &[bx(b"mdhd", &mdhd), bx(b"hdlr", &hdlr), bx(b"minf", &stbl)].concat(),
    );
    let moov = bx(b"moov", &bx(b"trak", &[bx(b"tkhd", &tkhd), mdia].concat()));
    let mut ftyp = b"isom".to_vec();
    ftyp.extend([0; 4]);
    ftyp.extend(b"isom");
    [bx(b"ftyp", &ftyp), moov, bx(b"mdat", mdat)].concat()
}

fn words(n: u32) -> Vec<u8> {
    n.to_be_bytes().to_vec()
}

#[test]
fn a_sample_table_that_lies_is_read_to_what_the_file_holds() {
    let sample = |t: &[u8]| [(t.len() as u16).to_be_bytes().to_vec(), t.to_vec()].concat();
    let body = [sample(b"One."), sample(b""), sample(b"Two.")].concat();
    // Where `mdat`'s body starts: after ftyp (16) and the movie.
    let at = |moov_and_ftyp: usize| (moov_and_ftyp + 8) as u32;
    let honest = |offset: u32| {
        [
            [
                words(0),
                words(3),
                words(1),
                words(1000),
                words(1),
                words(500),
                words(1),
                words(2000),
            ]
            .concat(),
            [words(0), words(1), words(1), words(3), words(1)].concat(),
            [words(0), words(0), words(3), words(6), words(2), words(6)].concat(),
            [words(0), words(1), words(offset)].concat(),
        ]
    };
    let probe = timed_text(honest(0), &body);
    let len = probe.len() - body.len() - 8;
    let file = timed_text(honest(at(len)), &body);
    let t = only(&file);
    let spans: Vec<(u64, u64, &str)> = t
        .cues
        .iter()
        .map(|c| (c.start_ms, c.end_ms, c.text.as_str()))
        .collect();
    // The empty sample is the gap between the two cues; the last lasts as
    // its table says.
    assert_eq!(spans, vec![(0, 1000, "One."), (1500, 3500, "Two.")]);
    assert_eq!(t.id, 7);
    // Four billion samples of one byte in one chunk, past the file: read
    // to the end of the file, never more than the cues it may hold.
    let lies = [
        [words(0), words(1), words(u32::MAX), words(1)].concat(),
        [words(0), words(1), words(1), words(u32::MAX), words(1)].concat(),
        [words(0), words(1), words(u32::MAX)].concat(),
        [words(0), words(2), words(at(len)), words(u32::MAX)].concat(),
    ];
    let t = only(&timed_text(lies, &body));
    assert!(t.cues.len() <= body.len() && t.truncated);
    // Overlapping and backwards times are kept in time order, never
    // before zero or ending before they start.
    let back = [
        [words(0), words(1), words(3), words(u32::MAX)].concat(),
        honest(at(len))[1].clone(),
        honest(at(len))[2].clone(),
        honest(at(len))[3].clone(),
    ];
    let t = only(&timed_text(back, &body));
    assert!(t.cues.windows(2).all(|w| w[0].start_ms <= w[1].start_ms));
    assert!(t.cues.iter().all(|c| c.start_ms <= c.end_ms));
}

#[test]
fn tracks_as_ffmpeg_fragments_and_mkvmerge_writes_them_are_read_as_ffprobe_reads_them() {
    // FFmpeg's fragmented MP4 (`frag_keyframe+empty_moov`): the cues in
    // the fragments' runs, timed as the file states them, which is as
    // `ffprobe -show_packets` reads them (FFmpeg's muxer moves them by the
    // sound's 128 ms of priming and drops the gap between them); the last
    // cut at the recording's end.
    let s = subtitles(&fixture("subs-fragmented.mp4"));
    let c: Vec<(u64, u64)> = s.tracks[0]
        .cues
        .iter()
        .map(|c| (c.start_ms, c.end_ms))
        .collect();
    assert_eq!(c, [(328, 1228), (1228, 1928)]);
    assert_eq!(select(&s).chosen, Some(0));
    // Apple's tagging: `elng` over `mdhd` (the sound's `und`, the
    // subtitles' `eng`), `tagc` for the hard of hearing, and the forced
    // track known by the `forc` reference its regular pair makes to it.
    let s = subtitles(&fixture("subs-apple.mov"));
    let v = select(&s);
    assert_eq!((v.chosen, &v.verdicts[1]), (Some(0), &Verdict::Forced));
    // mkvmerge's WebVTT puts each cue's settings, identifier and the
    // comments before it in a BlockAddition (ID 1): presentation and
    // names, no words, so the cue is its block alone.
    let s = subtitles(&fixture("subs-mkvmerge.mkv"));
    let words = |r: Reading| r.elements.into_iter().map(|e| e.text).collect::<Vec<_>>();
    assert_eq!(select(&s).chosen, Some(1));
    assert_eq!(
        words(read_track(&s, 1).unwrap()),
        ["Ada Park: Good morning.", "Ben Ode: Morning, ready?"]
    );
    for (i, c) in s.tracks.iter().flat_map(|t| &t.cues).enumerate() {
        assert!(
            !c.text.contains("align:") && !c.text.contains("intro") && !c.text.contains("NOTE"),
            "{i}: {c:?}"
        );
    }
    // SSA's `Marked` field, written empty by mkvmerge, is not the speaker;
    // its `Name` is. mkvmerge's SubRip lines end CRLF, read as one break,
    // so its dash still opens a voice; zlib undone.
    assert_eq!(
        words(read_track(&s, 0).unwrap()),
        ["Ada Park: Bonjour à tous.", "Ben Ode: Prêts ?"]
    );
    assert_eq!(
        words(read_track(&s, 2).unwrap()),
        ["Guten Morgen. Morgen.", "Bereit?"]
    );
    // Header stripping undone: each block lost the `<i>` it opens with.
    let s = subtitles(&fixture("subs-stripped.mkv"));
    let c = &s.tracks[0].cues;
    assert_eq!(
        (c[0].start_ms, c[0].end_ms, c[1].start_ms, c[1].end_ms),
        (200, 1000, 1100, 1900)
    );
}

#[test]
fn apple_s_forced_only_track_is_known_by_its_pair_s_reference_or_its_marked_cues() {
    let apple = fixture("subs-apple.mov");
    // The four bytes of every box of `kind` renamed, so that it is no
    // longer read: the file's sizes stand.
    let without = |data: &[u8], kind: &[u8; 4]| {
        let mut d = data.to_vec();
        for i in 0..d.len().saturating_sub(4) {
            if &d[i..i + 4] == kind {
                d[i..i + 4].copy_from_slice(b"free");
            }
        }
        d
    };
    let forced = |d: &[u8]| {
        subtitles(d)
            .tracks
            .iter()
            .map(|t| t.forced)
            .collect::<Vec<_>>()
    };
    assert_eq!(forced(&apple), [false, true]);
    assert_eq!(forced(&without(&apple, b"forc")), [false, true], "by frcd");
    assert_eq!(forced(&without(&apple, b"frcd")), [false, true], "by forc");
    let neither = without(&without(&apple, b"forc"), b"frcd");
    assert_eq!(forced(&neither), [false, false]);
    // Its tags gone, the regular track is no longer for the hard of
    // hearing; its `elng` gone, `mdhd` says its language.
    let s = subtitles(&without(&apple, b"tagc"));
    assert!(!s.tracks[0].hearing_impaired);
    let s = subtitles(&without(&apple, b"elng"));
    assert_eq!(s.tracks[0].language.as_deref(), Some("eng"));
    assert_eq!(s.audio_language, None);
}
