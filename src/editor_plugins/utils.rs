use std::io::{Read, Seek};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use color_eyre::{Result, eyre::eyre};

pub fn is_process_running(process_name: &str) -> bool {
    #[cfg(target_os = "windows")]
    {
        if let Ok(output) = Command::new("tasklist")
            .args(["/FI", &format!("IMAGENAME eq {}.exe", process_name)])
            .output()
        {
            let stdout = String::from_utf8_lossy(&output.stdout);
            return stdout.contains(&format!("{}.exe", process_name));
        }
        false
    }

    #[cfg(not(target_os = "windows"))]
    {
        if let Ok(output) = Command::new("pgrep").arg("-i").arg(process_name).output() {
            return output.status.success();
        }
        false
    }
}

pub fn download(url: &str) -> Result<Vec<u8>> {
    let response = reqwest::blocking::get(url)
        .and_then(|r| r.error_for_status())
        .map_err(|e| eyre!("Failed to download {url}: {e}"))?;
    let bytes = response
        .bytes()
        .map_err(|e| eyre!("Failed to read {url}: {e}"))?;
    Ok(bytes.to_vec())
}

pub fn latest_release_tag(repo: &str) -> Result<String> {
    let url = format!("https://github.com/{repo}/releases/latest");
    let response = reqwest::blocking::get(&url)
        .and_then(|r| r.error_for_status())
        .map_err(|e| eyre!("Failed to find the latest release of {repo}: {e}"))?;
    response
        .url()
        .path()
        .rsplit_once("/tag/")
        .map(|(_, tag)| tag.to_string())
        .ok_or_else(|| eyre!("{repo} has no release"))
}

pub fn parse_version(text: &str) -> Option<(u32, u32, u32)> {
    text.split_whitespace().find_map(|word| {
        let mut parts = word
            .trim_start_matches('v')
            .split(|c: char| !c.is_ascii_digit())
            .map(|part| part.parse().ok());
        Some((parts.next()??, parts.next()??, parts.next()??))
    })
}

pub fn run_with_timeout(command: &mut Command, limit: Duration) -> Result<(bool, String)> {
    let program = command.get_program().to_string_lossy().into_owned();
    let mut output = tempfile::tempfile()?;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(output.try_clone()?)
        .stderr(output.try_clone()?)
        .spawn()
        .map_err(|e| eyre!("Failed to run {program}: {e}"))?;

    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if start.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            return Err(eyre!("{program} took too long to answer"));
        }
        std::thread::sleep(Duration::from_millis(50));
    };

    let mut bytes = Vec::new();
    output.rewind()?;
    output.read_to_end(&mut bytes)?;
    Ok((
        status.success(),
        String::from_utf8_lossy(&bytes).trim().to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_version_reads_what_editors_print() {
        assert_eq!(
            parse_version("Version: 2.0.15\nCommit hash: 6a62575b"),
            Some((2, 0, 15))
        );
        assert_eq!(
            parse_version("NVIM v0.12.0-dev-1234+g1a2b3c4\nBuild type: Release"),
            Some((0, 12, 0))
        );
        assert_eq!(parse_version("Blender 4.2.3 LTS"), Some((4, 2, 3)));
        assert_eq!(parse_version("command not found"), None);
    }
}
