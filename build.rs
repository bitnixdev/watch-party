use std::{env, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=web");
    println!("cargo:rerun-if-env-changed=WATCH_FONT");
    let out = env::var("OUT_DIR").unwrap();
    let font = env::var("WATCH_FONT").expect("run inside nix develop");
    let filter = format!(
        r"color=c=0x14242e:s=426x240:r=25,drawgrid=w=30:h=30:c=white@0.055:t=1,drawtext=fontfile={font}:text='%{{pts\:hms}}':fontsize=43:fontcolor=white:x=(w-tw)/2:y=90,drawtext=fontfile={font}:text='|':fontsize=28:fontcolor=0x77efc3:x=40+340*mod(t\,1):y=156"
    );
    let status = Command::new("ffmpeg")
        .args([
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            &filter,
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=660:sample_rate=48000",
            "-af",
            r"volume='if(lt(mod(t\,1)\,0.06)\,0.3\,0)':eval=frame",
            "-t",
            "60",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-g",
            "25",
            "-b:v",
            "160k",
            "-maxrate",
            "180k",
            "-bufsize",
            "320k",
            "-c:a",
            "aac",
            "-b:a",
            "48k",
            "-movflags",
            "+faststart",
        ])
        .arg(format!("{out}/fixture.mp4"))
        .status()
        .expect("ffmpeg");
    assert!(status.success(), "fixture generation failed");
    let status = Command::new("bun")
        .args(["build", "web/client.ts", "--outdir", &out])
        .status()
        .expect("bun");
    assert!(status.success(), "client build failed");
}
