//! The bootstrap directory and instance socket never follow the mutable profile.
//! A pending move is processed before AppCore, logging and shell settings open files.
use super::window_state;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
const STATE: &str = "storage-location.json";
const MARKER: &str = ".zalux-profile";
#[derive(Default, Serialize, Deserialize)]
struct Location {
    active: Option<PathBuf>,
    identity: Option<String>,
    pending: Option<PathBuf>,
    previous: Option<PathBuf>,
}

fn atomic_json(path: &Path, data: &impl Serialize) -> Result<()> {
    let parent = path.parent().context("Missing parent")?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(&mut tmp, data)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    #[cfg(unix)]
    File::open(parent)?.sync_all()?;
    Ok(())
}

fn base() -> Result<PathBuf> {
    zalo_app::core::bootstrap_dir().map_err(anyhow::Error::msg)
}
fn load(base: &Path) -> Result<Location> {
    match fs::read(base.join(STATE)) {
        Ok(data) => Ok(serde_json::from_slice(&data)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Location::default()),
        Err(e) => Err(e.into()),
    }
}

pub fn schedule(dest: Option<PathBuf>) -> Result<()> {
    let b = base()?;
    let mut loc = load(&b)?;
    if let Some(target) = &dest {
        let root = zalo_app::root_data_dir().map_err(anyhow::Error::msg)?;
        preflight(&root, target)?;
    }
    loc.pending = dest;
    atomic_json(&b.join(STATE), &loc)
}

pub fn info() -> Result<(u64, Option<PathBuf>, Option<PathBuf>)> {
    let loc = load(&base()?)?;
    Ok((
        size(&zalo_app::root_data_dir().map_err(anyhow::Error::msg)?)?,
        loc.pending,
        loc.previous,
    ))
}

pub fn destination(parent: Option<PathBuf>) -> Result<PathBuf> {
    let p = parent.unwrap_or(base()?);
    let path = p.join("Zalux Data");
    if !path.try_exists()? {
        return Ok(path);
    }
    // Never reuse a previous profile, even on a return to the default drive.
    for i in 2..1000 {
        let alt = p.join(format!("Zalux Data {i}"));
        if !alt.try_exists()? {
            return Ok(alt);
        }
    }
    anyhow::bail!("Choose another folder")
}

fn preflight(src: &Path, target: &Path) -> Result<()> {
    ensure!(
        target.is_absolute() && !target.try_exists()?,
        "Destination already exists"
    );
    let parent = target.parent().context("Missing folder")?;
    let root = src.canonicalize()?;
    ensure!(
        !parent.canonicalize()?.starts_with(&root),
        "Choose a folder outside the current data directory"
    );
    for entry in zalo_app::profile::load_registry(src).profiles {
        let dir = zalo_app::profile::profile_data_dir(src, &entry.id);
        // Loading all settings would also apply this profile's microphone settings.
        let settings = window_state::shell_settings_path(&dir);
        let json = if settings.try_exists()? {
            serde_json::from_reader::<_, serde_json::Value>(File::open(settings)?)?
        } else {
            serde_json::Value::Null
        };
        let downloads = json["download_dir"].as_str().unwrap_or_default();
        let downloads = if downloads.trim().is_empty() {
            window_state::default_downloads_dir()
        } else {
            PathBuf::from(downloads)
        };
        ensure!(
            !downloads.starts_with(src)
                && !downloads.canonicalize().is_ok_and(|p| p.starts_with(&root)),
            "Choose a separate Downloads folder first"
        );
    }
    let _probe = tempfile::NamedTempFile::new_in(parent)?;
    ensure!(
        available_space(parent)? >= size(src)?.saturating_add(64 * 1024 * 1024),
        "Insufficient free space"
    );
    Ok(())
}

fn walk(root: &Path, dir: &Path, visit: &mut impl FnMut(&Path, bool) -> Result<()>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let e = entry?;
        let p = e.path();
        if dir == root
            && matches!(
                e.file_name().to_str(),
                Some(
                    STATE
                        | MARKER
                        | "zalux-r.sock"
                        | ".profile.lock"
                        | "runtime"
                        | "profiles.lock"
                        | "zalux-r-tray-host.lock"
                )
            )
        {
            continue;
        }
        let name = e.file_name();
        let name = name.to_string_lossy();
        if dir == root
            && (name == "zalux-r.sock.lock"
                || (name.starts_with("zalux-r-") && name.ends_with(".sock.lock")))
        {
            continue;
        }
        let ty = e.file_type()?;
        #[cfg(unix)]
        if dir == root
            && std::os::unix::fs::FileTypeExt::is_socket(&ty)
            && e.file_name().to_string_lossy().starts_with("zalux-r-")
            && p.extension().is_some_and(|ext| ext == "sock")
        {
            continue;
        }
        ensure!(
            ty.is_file() || ty.is_dir(),
            "Unsupported link or special file: {}",
            p.display()
        );
        visit(&p, ty.is_dir())?;
        if ty.is_dir() {
            walk(root, &p, visit)?;
        }
    }
    Ok(())
}

fn size(root: &Path) -> Result<u64> {
    let mut bytes = 0u64;
    walk(root, root, &mut |p, dir| {
        if !dir {
            bytes = bytes.saturating_add(p.metadata()?.len());
        }
        Ok(())
    })?;
    Ok(bytes)
}

fn profile_path(rel: &Path) -> (&str, &Path) {
    if let Ok(path) = rel.strip_prefix("profiles") {
        let mut parts = path.iter();
        if let Some(id) = parts.next().and_then(|p| p.to_str()) {
            return (id, parts.as_path());
        }
    }
    (zalo_app::profile::DEFAULT_PROFILE_ID, rel)
}

fn db_uid(relative: &Path) -> Option<&str> {
    let account = relative.strip_prefix("accounts").ok()?.parent()?;
    (account.components().count() == 1)
        .then(|| account.to_str())
        .flatten()
}

fn database(rel: &Path) -> bool {
    rel == Path::new("zalo-lite.db") || (db_uid(rel).is_some() && rel.ends_with("zalo-lite.db"))
}

fn digest(path: &Path) -> Result<[u8; 32]> {
    let mut hash = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hash)?;
    Ok(hash.finalize().into())
}

fn rebase(v: &mut serde_json::Value, old: &Path, new: &Path) {
    use serde_json::Value::*;
    match v {
        String(s) => {
            if let Ok(rest) = Path::new(s.as_str()).strip_prefix(old) {
                *s = new.join(rest).to_string_lossy().into_owned();
            }
        }
        Object(map) => {
            for (k, v) in map {
                if k != "download_dir" {
                    rebase(v, old, new)
                }
            }
        }
        Array(arr) => {
            for item in arr {
                rebase(item, old, new)
            }
        }
        _ => (),
    }
}

fn copy_and_verify(src: &Path, dst: &Path) -> Result<()> {
    let mut reader = File::open(src)?;
    let mut writer = File::create(dst)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        writer.write_all(&buf[..n])?;
    }
    writer.sync_all()?;
    drop(writer);
    let src_hash: [u8; 32] = hasher.finalize().into();
    ensure!(src_hash == digest(dst)?, "Copy verification failed");
    Ok(())
}

fn migrate(src: &Path, target: &Path, identity: &str) -> Result<()> {
    preflight(src, target)?;
    let parent = target.parent().context("Missing parent")?;
    let staging = tempfile::Builder::new()
        .prefix(".zalux-move-")
        .tempdir_in(parent)?;
    let stage = staging.path();
    let canonical = src.canonicalize()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(stage, fs::Permissions::from_mode(0o700))?;
    }
    walk(src, src, &mut |p, dir| {
        let (profile, rel) = profile_path(p.strip_prefix(src)?);
        if !dir && database(rel) {
            zalo_app::db::relocation_check(p, profile, db_uid(rel), None)
                .map_err(anyhow::Error::msg)?;
        }
        Ok(())
    })?;
    walk(src, src, &mut |p, dir| {
        let rel = p.strip_prefix(src)?;
        let out = stage.join(rel);
        if dir {
            fs::create_dir(&out)?;
            return Ok(());
        }
        copy_and_verify(p, &out)?;
        let (_, rel) = profile_path(rel);
        if rel == Path::new("shell-settings.json")
            || (db_uid(rel).is_some() && rel.ends_with("saved_files.json"))
        {
            let mut v: serde_json::Value = serde_json::from_reader(File::open(&out)?)?;
            rebase(&mut v, src, target);
            if src != canonical {
                rebase(&mut v, &canonical, target);
            }
            atomic_json(&out, &v)?;
        }
        Ok(())
    })?;
    walk(stage, stage, &mut |p, dir| {
        let (profile, rel) = profile_path(p.strip_prefix(stage)?);
        if !dir && database(rel) {
            zalo_app::db::relocation_check(
                p,
                profile,
                db_uid(rel),
                Some((src, &canonical, target)),
            )
            .map_err(anyhow::Error::msg)?;
            File::options().write(true).open(p)?.sync_all()?;
        }
        Ok(())
    })?;
    let mut marker = File::create(stage.join(MARKER))?;
    marker.write_all(identity.as_bytes())?;
    marker.sync_all()?;
    drop(marker);
    ensure!(!target.try_exists()?, "Destination changed");
    #[cfg(unix)]
    {
        walk(stage, stage, &mut |p, dir| {
            if dir {
                File::open(p)?.sync_all()?;
            }
            Ok(())
        })?;
        File::open(stage)?.sync_all()?;
    }
    fs::rename(stage, target)?;
    #[cfg(unix)]
    File::open(parent)?.sync_all()?;
    Ok(())
}

pub fn initialize(allow_move: bool) -> Result<File> {
    let b = base()?;
    fs::create_dir_all(&b)?;
    // CLI diagnostics and debug instances may share the profile, but they
    // cannot run while a cold migration is changing its location.
    let lock = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(b.join(".profile.lock"))?;
    lock.try_lock_shared()
        .context("Profile migration in progress")?;
    let mut moving = allow_move && load(&b)?.pending.is_some();
    if moving {
        lock.unlock()?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => {
                // A live profile still owns this root. Keep pending intact for
                // the next cold launch and allow activation/IPC in the meantime.
                lock.try_lock_shared()
                    .context("Profile migration in progress")?;
                moving = false;
            }
            Err(std::fs::TryLockError::Error(err)) => return Err(err.into()),
        }
    }
    let mut loc = load(&b)?;
    let mut root = loc.active.clone().unwrap_or_else(|| b.clone());
    if loc.active.is_some() {
        ensure!(
            loc.identity.is_some() && fs::read_to_string(root.join(MARKER)).ok() == loc.identity,
            "Reconnect the drive and reopen Zalux. Kết nối lại ổ đĩa rồi mở lại Zalux.\n{}",
            root.display()
        );
    }
    if let Some(target) = loc.pending.take().filter(|_| moving) {
        let id = uuid::Uuid::new_v4().to_string();
        match migrate(&root, &target, &id) {
            Ok(()) => {
                loc.previous = Some(root);
                root = target;
                loc.active = Some(root.clone());
                loc.identity = Some(id);
            }
            Err(e) => {
                rfd::MessageDialog::new()
                    .set_title("Zalux • Chuyển dữ liệu / Move data")
                    .set_description(format!(
                        "Vẫn sử dụng thư mục cũ. Using the original folder.\n{e:#}"
                    ))
                    .show();
            }
        }
        atomic_json(&b.join(STATE), &loc)?;
    }
    if moving {
        lock.unlock()?;
        lock.try_lock_shared()
            .context("Reacquire shared profile lock")?;
    }
    zalo_app::core::install_data_dir(root).map_err(anyhow::Error::msg)?;
    Ok(lock)
}

#[cfg(target_os = "macos")]
fn macos_app_bundle(exe: &Path) -> Option<PathBuf> {
    exe.ancestors()
        .find(|p| {
            p.extension().is_some_and(|ext| ext == "app") && p.join("Contents/MacOS").is_dir()
        })
        .map(Path::to_path_buf)
}

/// Spawn a detached helper that waits for the current PID to exit (releasing
/// single-instance and `.profile.lock` handles) before launching the new process.
pub fn spawn_relaunch_after_exit() -> Result<()> {
    use std::process::{Command, Stdio};
    let profile = zalo_app::profile::active_profile_id();
    let pid = std::process::id().to_string();
    let exe = std::env::current_exe()?;

    #[cfg(target_os = "macos")]
    {
        if let Some(app_bundle) = macos_app_bundle(&exe) {
            Command::new("/bin/sh")
                .args([
                    "-c",
                    r#"pid=$1; app=$2; i=0; while kill -0 "$pid" 2>/dev/null && [ $i -lt 150 ]; do sleep 0.1; i=$((i+1)); done; open -n "$app" --args --profile "$3""#,
                    "--",
                    &pid,
                ])
                .arg(app_bundle)
                .arg(profile)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;
        } else {
            Command::new("/bin/sh")
                .args([
                    "-c",
                    r#"pid=$1; exe=$2; i=0; while kill -0 "$pid" 2>/dev/null && [ $i -lt 150 ]; do sleep 0.1; i=$((i+1)); done; exec "$exe" --profile "$3""#,
                    "--",
                    &pid,
                ])
                .arg(exe)
                .arg(profile)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;
        }
        return Ok(());
    }

    #[cfg(target_os = "linux")]
    {
        let launch_path = std::env::var_os("APPIMAGE")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or(exe);
        Command::new("/bin/sh")
            .args([
                "-c",
                r#"pid=$1; exe=$2; i=0; while kill -0 "$pid" 2>/dev/null && [ $i -lt 150 ]; do sleep 0.1; i=$((i+1)); done; exec "$exe" --profile "$3""#,
                "--",
                &pid,
            ])
            .arg(launch_path)
                .arg(profile)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        return Ok(());
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        Command::new("powershell")
            .creation_flags(0x0800_0000)
            .env("ZALUX_RESTART_PID", &pid)
            .env("ZALUX_RESTART_EXE", &exe)
            .env("ZALUX_RESTART_PROFILE", profile)
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                "Wait-Process -Id ([int]$env:ZALUX_RESTART_PID) -ErrorAction SilentlyContinue; Start-Process -FilePath $env:ZALUX_RESTART_EXE -ArgumentList @('--profile', $env:ZALUX_RESTART_PROFILE)",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        return Ok(());
    }
}

#[cfg(unix)]
fn available_space(path: &Path) -> Result<u64> {
    let stats = rustix::fs::statvfs(path)?;
    Ok((stats.f_bavail as u64).saturating_mul(stats.f_frsize as u64))
}
#[cfg(windows)]
fn available_space(path: &Path) -> Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut bytes = 0;
    // SAFETY: NUL-terminated path and valid output buffer live through the call.
    if unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut bytes,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error().into());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn secondary_profile_paths_are_rebased() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("old");
        let target = tmp.path().join("new");
        let account = Path::new("profiles/work/accounts/11");
        let db = account.join("zalo-lite.db");
        let (id, rel) = profile_path(&db);
        assert_eq!(id, "work");
        assert_eq!(db_uid(rel), Some("11"));
        fs::create_dir_all(src.join(account)).unwrap();
        let saved = account.join("saved_files.json");
        atomic_json(
            &src.join(&saved),
            &serde_json::json!({"file": src.join(account)}),
        )
        .unwrap();
        migrate(&src, &target, "example").unwrap();
        let json: serde_json::Value =
            serde_json::from_reader(File::open(target.join(saved)).unwrap()).unwrap();
        assert_eq!(
            json["file"],
            target.join(account).to_string_lossy().as_ref()
        );
    }

    #[test]
    fn move_keeps_source_and_external_paths() {
        let temp = tempfile::tempdir().unwrap();
        let src = temp.path().join("old");
        let target = temp.path().join("new");
        let file = src.join("accounts/11/files/a.txt");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, b"test").unwrap();
        let other = temp.path().join("Downloads");
        atomic_json(
            &src.join("shell-settings.json"),
            &serde_json::json!({"download_dir":other}),
        )
        .unwrap();
        for uid in ["11", "22"] {
            let account = src.join("accounts").join(uid);
            fs::create_dir_all(&account).unwrap();
            let db = zalo_app::db::Db::open(&account).unwrap();
            db.set_setting("owner", uid);
            atomic_json(
                &account.join("saved_files.json"),
                &serde_json::json!({"managed":file,"external":other}),
            )
            .unwrap();
        }
        let db = zalo_app::db::Db::open(&src).unwrap();
        db.set_setting("example", "ok");
        db.upsert_local_file(&zalo_app::db::LocalFileRow {
            file_key: "a".into(),
            local_path: file.canonicalize().unwrap().display().to_string(),
            thread_id: "22".into(),
            msg_id: "33".into(),
            kind: "file".into(),
            file_name: "a.txt".into(),
            size_bytes: 4,
            downloaded_at: 1,
            last_accessed_at: 1,
        });
        drop(db);
        migrate(&src, &target, "example").unwrap();
        assert!(file.is_file());
        fs::rename(&src, temp.path().join("backup")).unwrap();
        for uid in ["11", "22"] {
            let account = target.join("accounts").join(uid);
            let db = zalo_app::db::Db::open(&account).unwrap();
            assert_eq!(db.setting("owner").as_deref(), Some(uid));
            let data: serde_json::Value =
                serde_json::from_reader(File::open(account.join("saved_files.json")).unwrap())
                    .unwrap();
            assert_eq!(data["external"], other.to_str().unwrap());
            assert_eq!(
                Path::new(data["managed"].as_str().unwrap()),
                target.join("accounts/11/files/a.txt")
            );
        }
        let db = zalo_app::db::Db::open(&target).unwrap();
        assert_eq!(db.setting("example").as_deref(), Some("ok"));
        let p = db.lookup_local_file("a").unwrap().local_path;
        assert_eq!(fs::read(p).unwrap(), b"test");
        assert_eq!(
            window_state::load_shell_settings(&target).download_dir,
            other.display().to_string()
        );
    }
    #[test]
    fn migrate_handles_read_only_files() {
        let temp = tempfile::tempdir().unwrap();
        let src = temp.path().join("old");
        let target = temp.path().join("new");
        let ro_file = src.join("accounts/11/files/readonly.txt");
        fs::create_dir_all(ro_file.parent().unwrap()).unwrap();
        fs::write(&ro_file, b"immutable").unwrap();
        let mut perms = fs::metadata(&ro_file).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&ro_file, perms).unwrap();

        migrate(&src, &target, "ro-test").unwrap();
        assert_eq!(
            fs::read(target.join("accounts/11/files/readonly.txt")).unwrap(),
            b"immutable"
        );

        let mut reset_perms = fs::metadata(&ro_file).unwrap().permissions();
        reset_perms.set_readonly(false);
        let _ = fs::set_permissions(&ro_file, reset_perms);
    }

    #[test]
    fn unsafe_destinations_and_corruption_leave_original() {
        let temp = tempfile::tempdir().unwrap();
        let src = temp.path().join("old");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("zalo-lite.db"), "invalid").unwrap();
        let out = temp.path().join("new");
        assert!(migrate(&src, &src.join("nested"), "bad").is_err());
        assert!(migrate(&src, temp.path(), "bad").is_err());
        assert!(migrate(&src, &out, "bad").is_err());
        assert!(!out.exists());
        assert!(src.join("zalo-lite.db").exists());
    }
}
