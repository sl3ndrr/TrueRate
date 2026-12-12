use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

fn main() {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let has = |key| args.iter().any(|arg| arg == key);
    let value = |key| {
        let n = args.iter().position(|v| v == key).unwrap();
        args[n + 1].to_string_lossy()
    };
    if has("-version") {
        println!("ffmpeg version 8.0 Testbuild");
    } else if has("-filters") {
        for filter in ["fps", "fsync"] {
            if available(filter) {
                println!("... {filter} V->V");
            }
        }
    } else if has("-bsfs") {
        println!("Bitstream filters:");
        if available("setts") {
            println!("setts");
        }
    } else if has("-encoders") {
        println!("V..... libx264");
    } else if has("-hwaccels") {
        println!("Hardware acceleration methods:");
    } else if has("-h") {
        println!(" -fps_mode\n -enc_time_base\n Supported pixel formats: yuv420p");
    } else if has("lavfi") {
        if value("-f") == "lavfi" && value("-i").starts_with("testsrc2=") {
            assert!(has("-n"));
            if !available("fps") {
                assert!(value("-i").contains("rate=60") && !has("-vf"));
            }
            let path = PathBuf::from(args.last().unwrap());
            write_new(&path, "profile");
            let tool = env::current_exe().unwrap();
            let marker = tool.with_file_name("profile-count");
            let mut file = fs::OpenOptions::new()
                .append(true)
                .create(true)
                .open(marker)
                .unwrap();
            file.write_all(b"1").unwrap();
        }
    } else {
        let input = PathBuf::from(value("-i").as_ref());
        let mode = fs::read_to_string(&input).unwrap();
        let profile = mode == "profile";
        let target = input.file_stem().unwrap() == "result.part";
        let count = if profile {
            if target { 60 } else { 120 }
        } else {
            3
        };
        let step = if profile {
            if target { 512 } else { 256 }
        } else {
            40
        };
        let base = if profile { 15360 } else { 1000 };
        let stream = if target { 0 } else { 3 };
        let color = if target && mode == "color" {
            "bt2020"
        } else {
            "bt709"
        };
        if has("-show_streams") {
            if target && mode == "gate" {
                let root = env::current_exe().unwrap().with_file_name("verifying");
                fs::write(&root, []).unwrap();
                while !root.with_extension("resume").exists() {
                    thread::sleep(Duration::from_millis(10));
                }
            }
            println!(
                "{}",
                metadata(count, step, base, stream, color, target, &mode)
            );
        } else if has("-show_packets") && value("-select_streams") == "a" {
            assert_eq!(value("-show_data_hash"), "sha256");
            audio_packets(&mode, target);
        } else if has("-show_packets") {
            assert_eq!(value("-select_streams"), stream.to_string());
            for i in 0..count {
                let duration = if target && mode == "tail" && i == count - 1 {
                    step - 1
                } else {
                    step
                };
                let pts = i * step;
                println!("pts={pts}|dts={pts}|duration={duration}|flags=K__");
            }
        } else if has("-show_frames") {
            assert_eq!(value("-select_streams"), stream.to_string());
            print!(r#"{{"frames":["#);
            for i in 0..count {
                if i != 0 {
                    print!(",");
                }
                let pts = step * i;
                print!(
                    r#"{{"pts":{pts},"width":320,"height":180,"pix_fmt":"yuv420p","sample_aspect_ratio":"1:1","interlaced_frame":0,"color_range":"tv","color_primaries":"{color}"}}"#
                );
            }
            println!("]}}");
        } else if has("-progress") {
            let path = PathBuf::from(args.last().unwrap());
            assert!(has("-n") && path.file_name().unwrap() == "result.part.mp4");
            assert_eq!(
                path.parent().unwrap().canonicalize().unwrap(),
                env::current_dir().unwrap().canonicalize().unwrap()
            );
            assert_eq!(value("-c:a"), "copy");
            if value("-vf").contains("fsync") {
                assert!(Path::new("keep.map").is_file());
            }
            write_new(&path, &mode);
            println!("frame=1\nout_time_us=40000\nprogress=continue");
            if mode == "exit" {
                eprintln!("Absichtlicher Exitfehler");
                std::process::exit(24);
            }
            println!("frame=3\nout_time_us=120000\nprogress=end");
        } else {
            assert_eq!(value("-map"), "0:3");
            fs::write("timing.txt", format!("0 0 1/{base} 0 1/{base}\n1 40 1/{base} 40 1/{base}\n2 80 1/{base} 80 1/{base}\n")).unwrap();
            for grey in [0, 127, 255] {
                io::stdout().write_all(&vec![grey; 57_600]).unwrap();
            }
        }
    }
}

fn available(filter: &str) -> bool {
    !env::current_exe()
        .unwrap()
        .with_file_name(format!("ohne-{filter}"))
        .is_file()
}

fn write_new(path: &Path, content: &str) {
    fs::File::create_new(path)
        .unwrap()
        .write_all(content.as_bytes())
        .unwrap();
}

fn metadata(
    count: usize,
    step: usize,
    base: usize,
    stream: usize,
    color: &str,
    target: bool,
    mode: &str,
) -> String {
    let duration = count * step;
    let format_duration = if mode == "profile" {
        "2.000000"
    } else {
        "0.120000"
    };
    let mut tracks = format!(
        r#"{{"index":{stream},"codec_type":"video","codec_name":"h264","start_pts":0,"time_base":"1/{base}","nb_frames":"{count}","duration_ts":{duration},"width":320,"height":180,"sample_aspect_ratio":"1:1","pix_fmt":"yuv420p","bits_per_raw_sample":"8","field_order":"progressive","color_range":"tv","color_space":"bt709","color_primaries":"{color}","color_transfer":"bt709"}}"#
    );
    if has_audio(mode, target) {
        for (i, start, duration) in [(0, 0, 120), (1, 10, 100)] {
            let index = audio_index(i, target);
            tracks.push_str(&format!(r#",{{"index":{index},"codec_type":"audio","codec_name":"aac","sample_rate":"48000","channels":2,"start_pts":{start},"time_base":"1/1000","duration_ts":{duration}}}"#));
        }
    }
    format!(r#"{{"streams":[{tracks}],"format":{{"duration":"{format_duration}"}}}}"#)
}

fn has_audio(mode: &str, target: bool) -> bool {
    mode != "profile" && mode != "silent" && !(target && mode == "lost_audio")
}

fn audio_index(i: usize, target: bool) -> usize {
    if target { i + 1 } else { [2, 5][i] }
}

fn audio_packets(mode: &str, target: bool) {
    print!(r#"{{"packets":["#);
    if has_audio(mode, target) {
        for (packet, (a, b)) in [
            ((-20, 20), (10, 30)),
            ((0, 40), (40, 30)),
            ((40, 40), (70, 40)),
            ((80, 40), (0, 0)),
        ]
        .into_iter()
        .enumerate()
        {
            for (i, (mut pts, duration)) in [a, b].into_iter().enumerate() {
                if duration == 0 {
                    continue;
                }
                if target && mode == "drift" && packet == 2 && i == 0 {
                    pts += 2;
                }
                let index = audio_index(i, target);
                let hash = format!("{:064x}", 4 * packet + i);
                let side_data = match (packet, i) {
                    (0, 0) => {
                        r#","side_data_list":[{"side_data_type":"Skip Samples","skip_samples":960,"discard_padding":0}]"#
                    }
                    (2, 1) => {
                        r#","side_data_list":[{"side_data_type":"Skip Samples","skip_samples":0,"discard_padding":480}]"#
                    }
                    _ => "",
                };
                if (packet, i) != (0, 0) {
                    print!(",");
                }
                print!(
                    r#"{{"stream_index":{index},"pts":{pts},"duration":{duration},"data_hash":"SHA256:{hash}"{side_data}}}"#
                );
            }
        }
    }
    println!("]}}");
}
