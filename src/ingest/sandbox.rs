//! In private mode workers see a read-only tool closure, one input and one
//! staging directory. Never fall back to native execution on a sandbox error.
use crate::store::Result;
use std::{fs, os::unix::fs::MetadataExt, path::Path, process::Command, sync::OnceLock};

static PRIVATE: OnceLock<bool> = OnceLock::new();

pub fn init(private: bool, configured: bool) -> Result<()> {
    PRIVATE
        .set(private)
        .map_err(|_| "Worker mode already selected")?;
    if private && configured {
        let status = command("ffmpeg", None, None)?
            .arg("-version")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .status()?;
        if !status.success() {
            return Err(
                "Private worker sandbox unavailable; check user namespaces and service restrictions on /proc".into(),
            );
        }
    }
    Ok(())
}

fn tools() -> Result<(&'static str, &'static str)> {
    let missing = "Private ingestion requires the Linux Nix package with Bubblewrap";
    let sandbox = option_env!("WATCH_BWRAP").ok_or(missing)?;
    let path = option_env!("WATCH_WORKER_PATH").ok_or(missing)?;
    Ok((sandbox, path))
}

pub fn isolated() -> bool {
    PRIVATE.get().copied().unwrap_or(true)
}

pub fn output(dir: &Path) -> &Path {
    if isolated() { Path::new("/out") } else { dir }
}

pub fn input(path: &Path) -> &Path {
    if isolated() {
        Path::new("/input")
    } else {
        path
    }
}

pub fn command(program: &str, source: Option<&Path>, dest: Option<&Path>) -> Result<Command> {
    worker(program, source, dest, false)
}

pub const RENDER: &str = "/dev/dri/renderD128";

pub fn vaapi(source: Option<&Path>, dest: Option<&Path>) -> Result<Command> {
    worker("ffmpeg", source, dest, true)
}

fn worker(program: &str, source: Option<&Path>, dest: Option<&Path>, gpu: bool) -> Result<Command> {
    if !isolated() {
        let mut cmd = Command::new(program);
        if program == "yt-dlp" {
            cmd.current_dir(dest.unwrap());
        }
        return Ok(cmd);
    }
    let (bwrap, path) = tools()?;
    let mut cmd = Command::new(bwrap);
    cmd.env_clear().args([
        "--die-with-parent",
        "--new-session",
        "--unshare-user",
        "--disable-userns",
        "--unshare-pid",
        "--unshare-ipc",
        "--unshare-uts",
        "--cap-drop",
        "ALL",
        "--ro-bind",
        "/nix/store",
        "/nix/store",
        "--dev",
        "/dev",
        "--proc",
        "/proc",
        "--tmpfs",
        "/tmp",
        "--setenv",
        "HOME",
        "/tmp",
        "--setenv",
        "PATH",
        path,
    ]);
    if matches!(program, "yt-dlp" | "curl") {
        // Only downloaders need host DNS and TLS roots.
        cmd.args(["--ro-bind", "/etc/resolv.conf", "/etc/resolv.conf"]);
        let cert = "/etc/ssl/certs/ca-certificates.crt";
        cmd.args(["--ro-bind", cert, cert, "--setenv", "SSL_CERT_FILE", cert]);
    } else {
        cmd.arg("--unshare-net");
    }
    if gpu {
        // libdrm needs PCI identification for this render node, not all sysfs.
        let pci = "/sys/dev/char/226:128/device";
        cmd.args([
            "--dev-bind",
            RENDER,
            RENDER,
            "--ro-bind",
            pci,
            pci,
            "--setenv",
            "LIBVA_DRIVER_NAME",
            "iHD",
            "--setenv",
            "LIBVA_DRIVERS_PATH",
        ])
        .arg(std::env::var("WATCH_VAAPI_DRIVER")?);
    }
    if let Some(src) = source {
        cmd.arg("--ro-bind").arg(src.canonicalize()?).arg("/input");
    }
    if let Some(dir) = dest {
        cmd.arg("--bind")
            .arg(dir.canonicalize()?)
            .args(["/out", "--chdir", "/out"]);
    } else {
        cmd.args(["--chdir", "/tmp"]);
    }
    cmd.args(["--", program]);
    Ok(cmd)
}

// Treat the sandbox's output as untrusted even on a successful exit. In
// particular, never let a worker publish a symlink into the host filesystem.
pub fn validate(dir: &Path) -> Result<()> {
    for item in fs::read_dir(dir)? {
        let metadata = fs::symlink_metadata(item?.path())?;
        if !metadata.is_file() || metadata.nlink() != 1 {
            return Err("Worker produced a non-regular output".into());
        }
    }
    Ok(())
}

#[test]
fn refuses_links_and_subdirectories() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("video");
    fs::write(&file, b"file").unwrap();
    assert!(validate(tmp.path()).is_ok());
    let extra = tmp.path().join("extra");
    std::os::unix::fs::symlink(&file, &extra).unwrap();
    assert!(validate(tmp.path()).is_err());
    fs::remove_file(&extra).unwrap();
    fs::hard_link(&file, &extra).unwrap();
    assert!(validate(tmp.path()).is_err());
    fs::remove_file(&extra).unwrap();
    fs::create_dir(extra).unwrap();
    assert!(validate(tmp.path()).is_err());
}
