//! Run one LibreOffice conversion inside an already-created job workspace.
//!
//! Everything here is about containing a hostile document: a pinned import filter,
//! a fresh per-job profile, a process GROUP that is killed on timeout and again
//! afterwards, rlimits on the child, and checks on what comes out.

use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use tokio::process::Command;

use crate::config::Config;
use crate::errors::ConvertError;
use crate::sheets::build_artifact;
use crate::spec::{Artifact, Spec};
use crate::validate::{check_magic, check_zip};

/// A per-job workspace: `<jobs_root>/<32 hex>/{in,out,profile}`, mode 0700.
///
/// Dropping it removes the tree (best effort), so a panic or a cancelled request
/// cannot leave a hostile document behind; the server still removes it explicitly,
/// and awaits that, BEFORE any response is written.
pub struct JobDir {
    path: PathBuf,
    removed: bool,
}

impl JobDir {
    pub fn create(root: &Path) -> std::io::Result<Self> {
        let path = root.join(uuid::Uuid::new_v4().simple().to_string());
        let mut b = std::fs::DirBuilder::new();
        b.recursive(true).mode(0o700);
        b.create(path.join("in"))?;
        Ok(Self {
            path,
            removed: false,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn input_path(&self, spec: &Spec) -> PathBuf {
        self.path.join("in").join(format!("in.{}", spec.kind))
    }

    /// Remove the workspace and everything in it, waiting for it to finish.
    pub async fn remove(mut self) {
        let path = self.path.clone();
        self.removed = true;
        let _ = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(path)).await;
    }
}

impl Drop for JobDir {
    fn drop(&mut self) {
        if !self.removed {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

/// Remove anything a previous run (crash, kill, OOM) left behind.
pub fn sweep_jobs(root: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true).mode(0o700);
    b.create(root)?;
    for entry in std::fs::read_dir(root)? {
        let p = entry?.path();
        let _ = if p.is_dir() {
            std::fs::remove_dir_all(&p)
        } else {
            std::fs::remove_file(&p)
        };
    }
    Ok(())
}

/// The full argv: `prlimit <limits> -- soffice <flags> <in>`.
pub fn command_line(
    cfg: &Config,
    spec: &Spec,
    profile: &Path,
    in_path: &Path,
    out_dir: &Path,
) -> Vec<String> {
    let mut v = vec![
        "prlimit".to_owned(),
        format!("--cpu={}", cfg.timeout_seconds + 10),
        format!("--nofile={}", cfg.rlimit_nofile),
        format!("--fsize={}", cfg.rlimit_fsize),
    ];
    if cfg.rlimit_nproc != 0 {
        v.push(format!("--nproc={}", cfg.rlimit_nproc));
    }
    if cfg.rlimit_as != 0 {
        v.push(format!("--as={}", cfg.rlimit_as));
    }
    v.extend(["--".to_owned(), cfg.soffice.clone()]);
    v.extend(
        [
            "--headless",
            "--norestore",
            "--nolockcheck",
            "--nologo",
            "--nodefault",
        ]
        .map(String::from),
    );
    v.push(format!(
        "-env:UserInstallation=file://{}",
        profile.display()
    ));
    v.push(format!("--infilter={}", spec.infilter));
    v.extend([
        "--convert-to".to_owned(),
        spec.convert_to.to_owned(),
        "--outdir".to_owned(),
        out_dir.display().to_string(),
        in_path.display().to_string(),
    ]);
    v
}

fn kill_group(pid: Option<u32>) {
    if let Some(pid) = pid.and_then(|p| i32::try_from(p).ok()) {
        // ESRCH (group already gone) and EPERM are expected and ignored.
        let _ = killpg(Pid::from_raw(pid), Signal::SIGKILL);
    }
}

async fn run_soffice(
    argv: &[String],
    job_dir: &Path,
    timeout: Duration,
) -> Result<(), ConvertError> {
    // A minimal environment: nothing from the converter's own is inherited.
    let path = std::env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into());
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..])
        .env_clear()
        .env("PATH", path)
        .env("HOME", job_dir)
        .env("LANG", "C.UTF-8")
        .current_dir(job_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0) // own group, so the whole tree can be killed
        .kill_on_drop(true);
    let mut child = cmd.spawn().map_err(|e| {
        // An OS error (missing prlimit/soffice, EAGAIN, ...) is never document-controlled,
        // so it is safe - and necessary - to log: otherwise it is an unexplained 500.
        crate::server::log_line(&format!(
            "{{\"event\":\"spawn_failed\",\"error\":{:?}}}",
            e.to_string()
        ));
        ConvertError::Internal
    })?;
    let pid = child.id();

    let status = match tokio::time::timeout(timeout, child.wait()).await {
        Err(_) => {
            kill_group(pid);
            let _ = child.wait().await;
            return Err(ConvertError::Timeout);
        }
        Ok(r) => {
            kill_group(pid); // reap soffice.bin stragglers even after a clean exit
            r.map_err(|e| {
                crate::server::log_line(&format!(
                    "{{\"event\":\"wait_failed\",\"error\":{:?}}}",
                    e.to_string()
                ));
                ConvertError::Internal
            })?
        }
    };
    match status.code() {
        Some(0) => Ok(()),
        // No exit code = killed by a signal (OOM, CPU limit, ...): a limit was hit.
        None => Err(ConvertError::Limit),
        Some(_) => Err(ConvertError::Unconvertible),
    }
}

/// `[(display name, path)]` for the per-sheet CSVs LibreOffice wrote, in workbook
/// order. Files are named `in-<SheetName>.csv`; LibreOffice writes sheets
/// sequentially, so (mtime, inode number, name) recovers the order (tmpfs inode
/// numbers only ever increase).
fn sheet_files(out_dir: &Path) -> std::io::Result<Vec<(String, PathBuf)>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(out_dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".csv") {
            let st = entry.metadata()?;
            let key = (
                st.mtime() as i128 * 1_000_000_000 + st.mtime_nsec() as i128,
                st.ino(),
                name.clone(),
            );
            files.push((key, name, entry.path()));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files
        .into_iter()
        .map(|(_, name, path)| {
            let stem = &name[..name.len() - ".csv".len()];
            (stem.strip_prefix("in-").unwrap_or(stem).to_owned(), path)
        })
        .collect())
}

fn copy_tree(src: &Path, dst: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true).mode(0o700);
    b.create(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let (from, to) = (entry.path(), dst.join(entry.file_name()));
        let ty = entry.file_type()?;
        if ty.is_dir() {
            copy_tree(&from, &to)?;
        } else if ty.is_file() {
            std::fs::copy(&from, &to)?;
            std::fs::set_permissions(&to, std::fs::Permissions::from_mode(0o600))?;
        }
        // Symlinks and special files in the template are deliberately not followed.
    }
    Ok(())
}

/// Return the artifact kind and its bytes. `in_path` must already exist.
pub async fn convert(
    cfg: &Config,
    spec: &'static Spec,
    job_dir: &Path,
    in_path: &Path,
) -> Result<(Artifact, Vec<u8>), ConvertError> {
    {
        let (in_path, cfg_zip, is_zip) = (in_path.to_owned(), cfg.clone(), spec.is_zip());
        tokio::task::spawn_blocking(move || {
            check_magic(&in_path, spec)?;
            if is_zip {
                check_zip(&in_path, &cfg_zip)?;
            }
            Ok::<(), ConvertError>(())
        })
        .await
        .map_err(|_| ConvertError::Internal)??;
    }

    let profile = job_dir.join("profile");
    let out_dir = job_dir.join("out");
    {
        let (out_dir, profile, template) = (
            out_dir.clone(),
            profile.clone(),
            cfg.profile_template.clone(),
        );
        tokio::task::spawn_blocking(move || {
            let mut b = std::fs::DirBuilder::new();
            b.mode(0o700);
            b.create(&out_dir)?;
            copy_tree(&template, &profile)
        })
        .await
        .map_err(|_| ConvertError::Internal)?
        .map_err(|_| ConvertError::Internal)?;
    }

    let argv = command_line(cfg, spec, &profile, in_path, &out_dir);
    run_soffice(&argv, job_dir, Duration::from_secs(cfg.timeout_seconds)).await?;

    if spec.artifact == Artifact::Pdf {
        let out_path = out_dir.join("in.pdf");
        let max = cfg.max_output_bytes;
        return tokio::task::spawn_blocking(move || {
            let meta = std::fs::metadata(&out_path).map_err(|_| ConvertError::Unconvertible)?;
            if !meta.is_file() {
                return Err(ConvertError::Unconvertible);
            }
            if meta.len() > max {
                return Err(ConvertError::Limit);
            }
            let data = std::fs::read(&out_path).map_err(|_| ConvertError::Internal)?;
            if !data.starts_with(b"%PDF-") {
                return Err(ConvertError::Unconvertible);
            }
            Ok((Artifact::Pdf, data))
        })
        .await
        .map_err(|_| ConvertError::Internal)?;
    }

    let cfg = cfg.clone();
    tokio::task::spawn_blocking(move || {
        let sheets = sheet_files(&out_dir).map_err(|_| ConvertError::Internal)?;
        let data = build_artifact(&sheets, &cfg)?;
        if data.len() as u64 > cfg.max_output_bytes {
            return Err(ConvertError::Limit);
        }
        Ok((Artifact::Sheets, data))
    })
    .await
    .map_err(|_| ConvertError::Internal)?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::lookup;

    fn cfg() -> Config {
        Config::from_lookup(|_| None).unwrap()
    }

    #[test]
    fn command_line_is_the_legacy_argv() {
        let spec = lookup("docx").unwrap();
        let argv = command_line(
            &cfg(),
            spec,
            Path::new("/tmp/jobs/J/profile"),
            Path::new("/tmp/jobs/J/in/in.docx"),
            Path::new("/tmp/jobs/J/out"),
        );
        assert_eq!(
            argv,
            [
                "prlimit",
                "--cpu=100",
                "--nofile=2048",
                "--fsize=536870912",
                "--",
                "soffice",
                "--headless",
                "--norestore",
                "--nolockcheck",
                "--nologo",
                "--nodefault",
                "-env:UserInstallation=file:///tmp/jobs/J/profile",
                "--infilter=MS Word 2007 XML",
                "--convert-to",
                "pdf:writer_pdf_Export",
                "--outdir",
                "/tmp/jobs/J/out",
                "/tmp/jobs/J/in/in.docx",
            ]
        );
    }

    #[test]
    fn optional_rlimits_are_only_passed_when_enabled() {
        let mut c = cfg();
        c.rlimit_nproc = 64;
        c.rlimit_as = 1 << 30;
        let argv = command_line(
            &c,
            lookup("xls").unwrap(),
            Path::new("/p"),
            Path::new("/i"),
            Path::new("/o"),
        );
        assert!(
            argv.contains(&"--nproc=64".to_owned()) && argv.contains(&"--as=1073741824".to_owned())
        );
        let argv = command_line(
            &cfg(),
            lookup("xls").unwrap(),
            Path::new("/p"),
            Path::new("/i"),
            Path::new("/o"),
        );
        assert!(
            !argv
                .iter()
                .any(|a| a.starts_with("--nproc") || a.starts_with("--as"))
        );
        assert!(argv.contains(&"--infilter=MS Excel 97".to_owned()));
    }

    #[tokio::test]
    async fn job_dir_is_private_removed_on_demand_and_on_drop() {
        let root = tempfile::tempdir().unwrap();
        let job = JobDir::create(root.path()).unwrap();
        let p = job.path().to_owned();
        assert_eq!(
            std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert!(p.join("in").is_dir());
        std::fs::write(p.join("in/in.docx"), b"hostile").unwrap();
        job.remove().await;
        assert!(!p.exists());

        let job = JobDir::create(root.path()).unwrap();
        let p = job.path().to_owned();
        drop(job); // e.g. a panic or a cancelled request
        assert!(!p.exists());
    }

    #[test]
    fn profile_copy_is_byte_identical_private_and_ignores_symlinks() {
        // The hardened LibreOffice profile (macros/Java/link updates off) must arrive
        // in the per-job profile EXACTLY as shipped, or LibreOffice would silently run
        // with its permissive defaults.
        let d = tempfile::tempdir().unwrap();
        let (src, dst) = (d.path().join("template"), d.path().join("job/profile"));
        std::fs::create_dir_all(src.join("user/nested")).unwrap();
        let xcu = b"<?xml version=\"1.0\"?><oor:items><item oor:path=\"/x\"/></oor:items>\n";
        std::fs::write(src.join("user/registrymodifications.xcu"), xcu).unwrap();
        std::fs::write(
            src.join("user/nested/blob.bin"),
            (0u8..=255).collect::<Vec<_>>(),
        )
        .unwrap();
        std::os::unix::fs::symlink("/etc/passwd", src.join("user/escape")).unwrap();
        std::fs::create_dir_all(d.path().join("job")).unwrap();

        copy_tree(&src, &dst).unwrap();

        assert_eq!(
            std::fs::read(dst.join("user/registrymodifications.xcu")).unwrap(),
            xcu
        );
        assert_eq!(
            std::fs::read(dst.join("user/nested/blob.bin")).unwrap(),
            (0u8..=255).collect::<Vec<_>>()
        );
        assert!(
            !dst.join("user/escape").exists(),
            "symlinks in the template are not followed"
        );
        for p in ["user", "user/nested"] {
            assert_eq!(
                std::fs::metadata(dst.join(p)).unwrap().permissions().mode() & 0o777,
                0o700,
                "{p}"
            );
        }
        assert_eq!(
            std::fs::metadata(dst.join("user/registrymodifications.xcu"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }

    #[test]
    fn sweep_removes_leftovers_and_creates_the_root() {
        let root = tempfile::tempdir().unwrap();
        let jobs = root.path().join("jobs");
        std::fs::create_dir_all(jobs.join("old/in")).unwrap();
        std::fs::write(jobs.join("old/in/x"), b"x").unwrap();
        std::fs::write(jobs.join("stray-file"), b"x").unwrap();
        sweep_jobs(&jobs).unwrap();
        assert_eq!(std::fs::read_dir(&jobs).unwrap().count(), 0);
        sweep_jobs(&root.path().join("fresh/jobs")).unwrap();
        assert!(root.path().join("fresh/jobs").is_dir());
    }

    #[test]
    fn sheets_come_back_in_write_order_with_the_prefix_stripped() {
        let d = tempfile::tempdir().unwrap();
        for (i, name) in [
            "in-Zulu.csv",
            "in-Beta ünï.csv",
            "in-Hidden.csv",
            "other.txt",
            "bare.csv",
        ]
        .iter()
        .enumerate()
        {
            std::fs::write(d.path().join(name), b"x").unwrap();
            // Strictly increasing mtimes even on coarse filesystems.
            let t = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000 + i as u64);
            std::fs::File::options()
                .write(true)
                .open(d.path().join(name))
                .unwrap()
                .set_modified(t)
                .unwrap();
        }
        let names: Vec<String> = sheet_files(d.path())
            .unwrap()
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        assert_eq!(names, ["Zulu", "Beta ünï", "Hidden", "bare"]);
    }

    // NOTE: scripts below are run as `/bin/sh <script>`, never exec'd directly. Executing a
    // freshly written file races with fork() in the other test threads (ETXTBSY).
    #[tokio::test]
    async fn a_hung_child_is_killed_with_its_whole_group_and_reported_as_timeout() {
        let d = tempfile::tempdir().unwrap();
        // A shell that forks a long-lived grandchild, like soffice -> soffice.bin.
        let script = d.path().join("hang.sh");
        std::fs::write(
            &script,
            "#!/bin/sh\nsleep 300 &\necho $! > grandchild.pid\nwait\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let argv = vec!["/bin/sh".to_owned(), script.display().to_string()];
        let t = std::time::Instant::now();
        let r = run_soffice(&argv, d.path(), Duration::from_millis(400)).await;
        assert_eq!(r, Err(ConvertError::Timeout));
        assert!(t.elapsed() < Duration::from_secs(10));
        let pid: i32 = std::fs::read_to_string(d.path().join("grandchild.pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        // The grandchild must be gone (signal 0 probes existence). It may linger as a
        // zombie awaiting reaping by init; a zombie has no cmdline.
        let alive = std::fs::read_to_string(format!("/proc/{pid}/cmdline"))
            .map(|c| !c.is_empty())
            .unwrap_or(false);
        assert!(!alive, "grandchild {pid} survived the group kill");
    }

    #[tokio::test]
    async fn exit_codes_and_signals_map_to_closed_codes() {
        let d = tempfile::tempdir().unwrap();
        let run = |script: &str| {
            let p = d.path().join("s.sh");
            std::fs::write(&p, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            let argv = vec!["/bin/sh".to_owned(), p.display().to_string()];
            let dir = d.path().to_owned();
            async move { run_soffice(&argv, &dir, Duration::from_secs(10)).await }
        };
        assert_eq!(run("exit 0").await, Ok(()));
        assert_eq!(run("exit 3").await, Err(ConvertError::Unconvertible));
        assert_eq!(run("kill -9 $$").await, Err(ConvertError::Limit));
        // A missing executable is an internal fault, not a conversion verdict.
        let r = run_soffice(
            &["/nonexistent/prlimit".to_owned()],
            d.path(),
            Duration::from_secs(1),
        )
        .await;
        assert_eq!(r, Err(ConvertError::Internal));
    }

    #[tokio::test]
    async fn the_child_environment_is_scrubbed() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("env.sh");
        std::fs::write(&p, "#!/bin/sh\nenv | sort > env.out\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        // SAFETY-equivalent note: set_var is avoided (unsafe in edition 2024); the
        // parent's own environment is whatever the test runner has, and must not leak.
        run_soffice(
            &["/bin/sh".to_owned(), p.display().to_string()],
            d.path(),
            Duration::from_secs(10),
        )
        .await
        .unwrap();
        let env = std::fs::read_to_string(d.path().join("env.out")).unwrap();
        let keys: Vec<&str> = env
            .lines()
            .filter_map(|l| l.split('=').next())
            .filter(|k| *k != "PWD" && *k != "SHLVL" && *k != "_" && *k != "OLDPWD")
            .collect();
        assert_eq!(
            keys,
            ["HOME", "LANG", "PATH"],
            "unexpected variables leaked: {env}"
        );
        assert!(
            env.contains(&format!("HOME={}", d.path().display())) && env.contains("LANG=C.UTF-8")
        );
    }
}
