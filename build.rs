use std::{env, fs, path::Path, process::Command};

#[path = "src/ladder.rs"]
mod ladder;

fn encode(dir: &Path, inputs: &[&str]) {
    fs::create_dir_all(dir).unwrap();
    let status = Command::new("ffmpeg")
        .current_dir(dir)
        .args(["-loglevel", "error", "-y", "-f", "lavfi", "-i"])
        .args(inputs)
        .args([
            "-t",
            if dir.ends_with("audio") {
                "59.97"
            } else {
                "60"
            },
            "-f",
            "hls",
            "-hls_time",
            "4",
            "-hls_playlist_type",
            "vod",
            "-hls_segment_type",
            "fmp4",
            "-hls_segment_filename",
            "%d.m4s",
            "index.m3u8",
        ])
        .status()
        .expect("ffmpeg");
    assert!(status.success(), "fixture generation failed");
}

fn fixture(out: &Path) {
    let font = env::var("WATCH_FONT").expect("run inside nix develop");
    let dir = out.join("fixture");
    if dir.exists() {
        fs::remove_dir_all(&dir).unwrap();
    }
    encode(
        &dir.join("audio"),
        &[
            "sine=frequency=660:sample_rate=48000",
            "-af",
            r"volume='if(lt(mod(t\,1)\,0.06)\,0.3\,0.005)':eval=frame",
            "-c:a",
            "aac",
            "-b:a",
            "48k",
        ],
    );
    for (w, h, rate) in ladder::VIDEO {
        // Render the same synthetic scene at native resolution, with a common 25 fps timeline.
        let filter = format!(
            r"color=c=0x14242e:s={w}x{h}:r=25,drawgrid=w=iw/14:h=ih/8:c=white@0.055:t=1,drawtext=fontfile={font}:text='%{{pts\:hms}}':fontsize=h*0.18:fontcolor=white:x=(w-tw)/2:y=h*0.375,drawtext=fontfile={font}:text='|':fontsize=h*0.12:fontcolor=0x77efc3:x=w*(0.1+0.8*mod(t\,1)):y=h*0.65"
        );
        if h == 144 {
            assert!(
                Command::new("ffmpeg")
                    .args([
                        "-loglevel",
                        "error",
                        "-f",
                        "lavfi",
                        "-i",
                        &filter,
                        "-frames:v",
                        "1",
                        "-update",
                        "1"
                    ])
                    .arg(out.join("fixture.jpg"))
                    .arg("-y")
                    .status()
                    .unwrap()
                    .success()
            );
        }
        encode(
            &dir.join(h.to_string()),
            &[
                &filter,
                "-c:v",
                "libx264",
                "-threads",
                "4",
                "-preset",
                "veryfast",
                "-pix_fmt",
                "yuv420p",
                "-profile:v",
                "main",
                "-level",
                "4.0",
                "-g",
                "100",
                "-sc_threshold",
                "0",
                "-bf",
                "0",
                "-b:v",
                &format!("{rate}k"),
                "-maxrate",
                &format!("{rate}k"),
                "-bufsize",
                &format!("{}k", 2 * rate),
            ],
        );
    }
}

fn main() {
    for input in ["web", "bun.lock", "src/ladder.rs", "build.rs"] {
        println!("cargo:rerun-if-changed={input}");
    }
    println!("cargo:rerun-if-env-changed=WATCH_FONT");
    let out = env::var("OUT_DIR").unwrap();
    let dir = Path::new(&out);
    let recipe = [
        include_str!("build.rs"),
        include_str!("src/ladder.rs"),
        &env::var("WATCH_FONT").unwrap(),
    ]
    .join("\n");
    let stamp = dir.join("fixture.recipe");
    if fs::read_to_string(&stamp).ok().as_ref() != Some(&recipe) {
        fixture(dir);
        fs::write(stamp, recipe).unwrap();
    }
    let invite = Command::new("bun")
        .args([
            "build",
            "web/invite.ts",
            "--minify",
            "--no-install",
            "--outfile",
        ])
        .arg(dir.join("invite.js"))
        .status()
        .expect("bun");
    assert!(invite.success(), "invitation build failed");
    let scripts = dir.join("scripts");
    if scripts.exists() {
        fs::remove_dir_all(&scripts).unwrap();
    }
    let status = Command::new("bun")
        .args([
            "build",
            "web/client.ts",
            "--outdir",
            scripts.to_str().unwrap(),
            "--splitting",
            "--minify",
            "--no-install",
        ])
        .status()
        .expect("bun");
    assert!(
        status.success(),
        "client build failed; run bun install --frozen-lockfile"
    );
}
