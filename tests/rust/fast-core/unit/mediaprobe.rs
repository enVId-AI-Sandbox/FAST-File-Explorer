    use super::*;

    #[test]
    fn parses_rich_ffprobe_json_with_hdr_audio_subtitles_and_chapters() {
        let sample = r#"{
            "streams": [
                {
                    "codec_type": "video",
                    "codec_name": "hevc",
                    "profile": "Main 10",
                    "width": 3840,
                    "height": 2160,
                    "pix_fmt": "yuv420p10le",
                    "color_space": "bt2020nc",
                    "color_transfer": "smpte2084",
                    "color_primaries": "bt2020",
                    "avg_frame_rate": "24000/1001",
                    "bit_rate": "25000000",
                    "side_data_list": [{ "side_data_type": "DOVI configuration record" }]
                },
                {
                    "codec_type": "audio",
                    "codec_name": "eac3",
                    "sample_rate": "48000",
                    "channels": 6,
                    "tags": { "language": "eng" }
                },
                {
                    "codec_type": "audio",
                    "codec_name": "aac",
                    "sample_rate": "48000",
                    "channels": 2,
                    "tags": { "language": "jpn" }
                },
                {
                    "codec_type": "subtitle",
                    "codec_name": "subrip",
                    "tags": { "language": "eng" }
                },
                {
                    "codec_type": "subtitle",
                    "codec_name": "subrip",
                    "tags": { "language": "spa" }
                }
            ],
            "chapters": [{ "id": 0 }, { "id": 1 }, { "id": 2 }],
            "format": {
                "format_name": "matroska,webm",
                "duration": "125.4",
                "bit_rate": "26500000",
                "tags": { "title": "Sample HDR", "encoder": "Lavf60" }
            }
        }"#;

        let res = parse_ffprobe_json(sample, "mkv").expect("valid ffprobe json");
        let get = |l: &str| res.facts.iter().find(|f| f.label == l).map(|f| f.value.as_str());
        assert_eq!(res.engine, "ffprobe");
        assert_eq!(get("Container"), Some("Matroska (MKV)"));
        assert_eq!(get("Length"), Some("2:05"));
        assert_eq!(get("Frame size"), Some("3840 × 2160"));
        assert_eq!(get("Frame rate"), Some("23.98 fps"));
        assert_eq!(get("Video codec"), Some("hevc"));
        assert_eq!(get("Video profile"), Some("Main 10"));
        assert_eq!(get("Pixel format"), Some("yuv420p10le"));
        assert_eq!(get("Bit depth"), Some("10-bit"));
        assert_eq!(get("Color / HDR"), Some("Dolby Vision / HDR10"));
        assert_eq!(get("Audio codec"), Some("eac3, aac"));
        assert_eq!(get("Audio languages"), Some("eng, jpn"));
        assert_eq!(get("Channels"), Some("5.1"));
        assert_eq!(get("Sample rate"), Some("48.0 kHz"));
        assert_eq!(get("Subtitles"), Some("2 (eng, spa)"));
        assert_eq!(get("Chapters"), Some("3 chapters"));
        assert_eq!(get("Bit rate"), Some("26.5 Mbps"));
        assert_eq!(get("Title"), Some("Sample HDR"));
        assert_eq!(get("Metadata engine"), Some("ffprobe"));
    }

    #[test]
    fn parses_mediainfo_json() {
        let sample = r#"{
            "media": {
                "track": [
                    { "@type": "General", "Format": "MPEG-4", "Duration": "75.2", "OverallBitRate": "4500000" },
                    { "@type": "Video", "Format": "AVC", "Format_Profile": "High@L4.1", "Width": "1920", "Height": "1080", "FrameRate": "60.000", "BitDepth": "8" },
                    { "@type": "Audio", "Format": "AAC", "SamplingRate": "48000", "Channels": "2" },
                    { "@type": "Text" }
                ]
            }
        }"#;
        let res = parse_mediainfo_json(sample).expect("valid mediainfo json");
        let get = |l: &str| res.facts.iter().find(|f| f.label == l).map(|f| f.value.as_str());
        assert_eq!(get("Container"), Some("MPEG-4"));
        assert_eq!(get("Length"), Some("1:15"));
        assert_eq!(get("Video codec"), Some("h264"));
        assert_eq!(get("Video profile"), Some("High@L4.1"));
        assert_eq!(get("Frame size"), Some("1920 × 1080"));
        assert_eq!(get("Frame rate"), Some("60.00 fps"));
        assert_eq!(get("Audio codec"), Some("aac"));
        assert_eq!(get("Subtitles"), Some("1 track"));
    }

    #[test]
    fn parses_ffmpeg_stderr_fallback() {
        let sample = "\
Input #0, matroska,webm, from 'clip.mkv':
  Duration: 00:01:30.50, start: 0.000000, bitrate: 3200 kb/s
  Stream #0:0: Video: vp9 (Profile 0), yuv420p(tv), 1280x720, 30 fps, 30 tbr
  Stream #0:1(eng): Audio: opus, 48000 Hz, stereo, fltp
";
        let res = parse_ffmpeg_stderr(sample).expect("valid ffmpeg stderr");
        let get = |l: &str| res.facts.iter().find(|f| f.label == l).map(|f| f.value.as_str());
        assert_eq!(get("Length"), Some("1:31"));
        assert_eq!(get("Video codec"), Some("vp9"));
        assert_eq!(get("Frame size"), Some("1280 × 720"));
        assert_eq!(get("Frame rate"), Some("30.00 fps"));
        assert_eq!(get("Audio codec"), Some("opus"));
        assert_eq!(get("Sample rate"), Some("48.0 kHz"));
        assert_eq!(get("Channels"), Some("Stereo"));
        assert_eq!(get("Metadata engine"), Some("ffmpeg"));
    }

    #[test]
    fn probe_and_extract_frame_work_when_ffmpeg_is_installed() {
        let tools = detect_tools();
        if !tools.ffmpeg {
            eprintln!("ffmpeg not installed; skipping");
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let mkv = tmp.path().join("sample.mkv");
        let mut make = Command::new("ffmpeg");
        make.args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc=size=320x240:rate=25:duration=2", "-f", "lavfi", "-i", "sine=frequency=440:duration=2", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"]).arg(&mkv);
        crate::proc::quiet(&mut make);
        if !make.status().is_ok_and(|s| s.success()) {
            return;
        }
        let res = probe_video(&mkv).expect("probe result");
        let get = |l: &str| res.facts.iter().find(|f| f.label == l).map(|f| f.value.as_str());
        assert_eq!(get("Frame size"), Some("320 × 240"));
        assert_eq!(get("Video codec"), Some("h264"));
        assert_eq!(get("Audio codec"), Some("aac"));
        assert!(res.duration_secs.is_some_and(|d| (d - 2.0).abs() < 0.3));

        let png = extract_frame(&mkv, None, 50).expect("extracted png");
        assert!(png.exists() && std::fs::metadata(&png).unwrap().len() > 0);
        clear_cache();
        assert!(PROBE_CACHE.lock().unwrap().is_none());
    }
