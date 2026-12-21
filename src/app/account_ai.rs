//! Browser OAuth by default, with an explicit CLI alternative.
pub mod browser;
use anyhow::{ensure, Context, Result};

use std::{
    path::Path,
    process::Stdio,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Account {
    ChatGPT,
    ChatGptBrowser,
    GeminiBrowser,
}

impl Account {
    pub fn browser(self) -> bool {
        matches!(self, Self::ChatGptBrowser | Self::GeminiBrowser)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::ChatGptBrowser => "ChatGPT",
            Self::GeminiBrowser => "Gemini",
            Self::ChatGPT => "Codex CLI",
        }
    }
}

static CLI: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static CLIENT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub async fn run(account: Account, prompt: Option<&str>, cancel: &AtomicBool) -> Result<String> {
    run_with_profile(account, prompt, None, cancel).await
}

pub async fn run_with_profile(
    account: Account,
    prompt: Option<&str>,
    profile: Option<String>,
    cancel: &AtomicBool,
) -> Result<String> {
    ensure!(prompt.is_none_or(|s| s.len() <= 64000), "Prompt too large");
    let task = async {
        let _lock = if account.browser() { &CLIENT } else { &CLI }.lock().await;
        if account.browser() {
            return browser::run(account, prompt, profile).await;
        }
        let (home, workspace) = tokio::task::spawn_blocking(codex_paths).await??;
        let cmd = codex_command(&home, workspace.path())?;
        let output = codex(cmd, prompt).await?;
        if prompt.is_none() {
            check_status(codex_command(&home, workspace.path())?).await?;
        }
        Ok(output)
    };
    let cancelled = async {
        while !cancel.load(Ordering::Relaxed) {
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    };
    tokio::select! {
        biased;
        _ = cancelled => anyhow::bail!("Cancelled"),
        result = tokio::time::timeout(Duration::from_secs(180),task) => result?,
    }
}

fn codex_paths() -> Result<(std::path::PathBuf, tempfile::TempDir)> {
    let home = zalo_app::default_data_dir()
        .map_err(anyhow::Error::msg)?
        .join("ai-clients")
        .join("ChatGPT");
    std::fs::create_dir_all(&home)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Some(parent) = home.parent() {
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
        let _ = std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700));
    }
    Ok((home, tempfile::tempdir()?))
}

fn codex_command(home: &Path, workspace: &Path) -> Result<Command> {
    let mut cmd = Command::new("codex");
    cmd.current_dir(workspace)
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // Never inherit API keys, provider overrides or user CLI configuration.
    cmd.env_clear();
    for key in [
        "HOME",
        "USER",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "SystemRoot",
        "TMP",
        "TEMP",
        "TMPDIR",
        "PATH",
        "LANG",
        "DISPLAY",
        "WAYLAND_DISPLAY",
        "XDG_RUNTIME_DIR",
        "DBUS_SESSION_BUS_ADDRESS",
        "SystemDrive",
        "PATHEXT",
    ] {
        if let Some(v) = std::env::var_os(key) {
            cmd.env(key, v);
        }
    }
    #[cfg(target_os = "macos")]
    {
        let mut paths = vec![
            Path::new("/opt/homebrew/bin").to_owned(),
            "/usr/local/bin".into(),
        ];
        if let Some(h) = std::env::var_os("HOME") {
            paths.push(Path::new(&h).join(".local/bin"));
        }
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        cmd.env("PATH", std::env::join_paths(paths)?);
    }
    #[cfg(target_os = "windows")]
    cmd.creation_flags(0x08000000);

    cmd.env("CODEX_HOME", home);
    Ok(cmd)
}

pub async fn codex_signed_in() -> Result<()> {
    let (home, workspace) = tokio::task::spawn_blocking(codex_paths).await??;
    check_status(codex_command(&home, workspace.path())?).await
}

async fn check_status(mut cmd: Command) -> Result<()> {
    let status = tokio::time::timeout(
        Duration::from_secs(10),
        cmd.args(["login", "status", "-c", STORE])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status(),
    )
    .await??;
    ensure!(status.success(), "No active Codex session");
    Ok(())
}

const STORE: &str = "cli_auth_credentials_store=\"keyring\"";

async fn codex(mut cmd: Command, prompt: Option<&str>) -> Result<String> {
    let Some(prompt) = prompt else {
        let status = cmd
            .args(["login", "-c", STORE])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .status()
            .await?;
        ensure!(status.success(), "Login failed");
        return Ok(String::new());
    };
    let mut child = cmd
        .args([
            "exec",
            "--ephemeral",
            "--ignore-user-config",
            "--skip-git-repo-check",
            "--sandbox",
            "read-only",
            "--no-subagents",
            "--disable",
            "shell_tool",
            "--disable",
            "apps",
            "-c",
            STORE,
            "-c",
            "web_search=\"disabled\"",
            "-",
        ])
        .spawn()?;
    let mut stdin = child.stdin.take().context("stdin")?;
    stdin.write_all(prompt.as_bytes()).await?;
    drop(stdin);
    let mut buf = String::new();
    child
        .stdout
        .take()
        .context("stdout")?
        .take(180001)
        .read_to_string(&mut buf)
        .await?;
    ensure!(
        buf.len() <= 180000 && !buf.trim().is_empty() && child.wait().await?.success(),
        "No response"
    );
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::window_state::ShellSettings;
    use serde_json::json;

    #[test]
    fn account_opt_in_preserves_api_preferences() {
        let settings = ShellSettings::default().merged_with_patch(&json!({"ai_model":"local"}));
        assert_eq!(settings.ai_account, None);
        assert!(!settings.ai_codex_recent);
        assert!(
            settings
                .merged_with_patch(&json!({"ai_codex_recent":true}))
                .ai_codex_recent
        );
        for provider in [Account::ChatGPT, Account::ChatGptBrowser] {
            let active = settings.merged_with_patch(&json!({"ai_account":provider}));
            assert_eq!(active.ai_account, Some(provider));
            assert_eq!(
                active.merged_with_patch(&json!({"ai_account":null})),
                settings
            );
        }
    }

    #[tokio::test]
    async fn cancellation_and_limits_precede_launch() {
        let cancel = AtomicBool::new(true);
        assert_eq!(
            run(Account::ChatGPT, None, &cancel)
                .await
                .unwrap_err()
                .to_string(),
            "Cancelled"
        );
        assert!(
            run(Account::ChatGptBrowser, Some(&"a".repeat(64001)), &cancel)
                .await
                .is_err()
        );
    }

    #[cfg(unix)]
    fn fake(script: &str) -> Command {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", script])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true);
        cmd
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn codex_only_returns_successful_stdout() {
        let text = "--flag\nquoted text";
        assert_eq!(codex(fake("cat"), Some(text)).await.unwrap(), text);
        assert!(codex(fake("cat; exit 1"), Some(text)).await.is_err());
        assert!(
            codex(fake("cat >/dev/null; head -c 180001 /dev/zero"), Some(text))
                .await
                .is_err()
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn check_codex_session_without_running_a_prompt() {
        check_status(fake(r#"test "$0" = login && test "$1" = status && test "$2" = -c && test "$3" = 'cli_auth_credentials_store="keyring"'"#)).await.unwrap();
        assert!(check_status(fake("exit 1")).await.is_err());
    }
}
