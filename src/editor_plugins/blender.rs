use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use color_eyre::{Result, eyre::eyre};
use which::which_all;

use super::EditorPlugin;
use super::utils::{download, is_process_running, parse_version, run_with_timeout};

const DOWNLOAD_URL: &str =
    "https://github.com/hackclub/blender-hackatime/releases/latest/download/blender-hackatime.zip";
const CHECK_SCRIPT: &str = "import addon_utils, bpy, pathlib, sys, zipfile; \
    name = 'bl_ext.user_default.blender_hackatime'; \
    manifest = pathlib.Path(sys.modules[name].__file__).with_name('blender_manifest.toml'); \
    wanted = zipfile.ZipFile(sys.argv[-1]).read(manifest.name); \
    print('\\nhackatime is on' if all(addon_utils.check(name)) and manifest.read_bytes() == wanted else ''); \
    print('' if bpy.app.online_access else 'blender is offline')";
const CHECK_PASSED: &str = "hackatime is on";
const CHECK_OFFLINE: &str = "blender is offline";

pub struct Blender;

impl Blender {
    fn possible_paths() -> Vec<PathBuf> {
        let mut paths: Vec<PathBuf> = which_all("blender").into_iter().flatten().collect();

        #[cfg(target_os = "windows")]
        {
            if let Some(programs) = std::env::var_os("ProgramFiles") {
                let folder = PathBuf::from(programs).join("Blender Foundation");
                let versions = fs::read_dir(folder).into_iter().flatten().flatten();
                paths.extend(versions.map(|version| version.path().join("blender.exe")));
            }
            if let Some(programs) = std::env::var_os("ProgramFiles(x86)") {
                paths.push(
                    PathBuf::from(programs).join(r"Steam\steamapps\common\Blender\blender.exe"),
                );
            }
        }

        #[cfg(target_os = "macos")]
        {
            let mut folders = vec![PathBuf::from("/Applications")];
            if let Some(home) = dirs::home_dir() {
                folders.push(home.join("Applications"));
                folders
                    .push(home.join("Library/Application Support/Steam/steamapps/common/Blender"));
            }
            for folder in folders {
                let apps = fs::read_dir(folder).into_iter().flatten().flatten();
                paths.extend(apps.map(|app| app.path().join("Contents/MacOS/Blender")));
            }
        }

        #[cfg(target_os = "linux")]
        {
            let flatpak = "flatpak/exports/bin/org.blender.Blender";
            paths.push(PathBuf::from("/snap/bin/blender"));
            paths.push(Path::new("/var/lib").join(flatpak));
            if let Some(home) = dirs::home_dir() {
                paths.push(home.join(".local/share").join(flatpak));
                paths.push(home.join(".steam/steam/steamapps/common/Blender/blender"));
            }
        }

        paths
    }

    fn without_duplicates(paths: Vec<PathBuf>) -> Vec<PathBuf> {
        let mut seen = HashSet::new();
        paths
            .into_iter()
            .filter(|path| path.is_file())
            .filter(|path| seen.insert(path.canonicalize().unwrap_or_else(|_| path.clone())))
            .collect()
    }

    fn find_all() -> Vec<PathBuf> {
        Self::without_duplicates(Self::possible_paths())
    }

    fn read_version(output: &str) -> Option<(u32, u32, u32)> {
        // startup scripts can print numbers of their own first
        parse_version(output.lines().find(|line| line.starts_with("Blender "))?)
    }

    /// Returns whether Blender lets add-ons use the internet.
    fn install_into(blender: &Path, version: &str, zip: &Path) -> Result<bool> {
        let mut command = Command::new(blender);
        command
            .args(["--command", "extension", "install-file"])
            .args(["-r", "user_default", "-e"])
            .arg(zip);
        let (_, output) = run_with_timeout(&mut command)?;

        let mut command = Command::new(blender);
        command
            .args(["--background", "--python-expr", CHECK_SCRIPT, "--"])
            .arg(zip);
        let (_, check) = run_with_timeout(&mut command)?;
        if check.lines().any(|line| line == CHECK_PASSED) {
            return Ok(!check.lines().any(|line| line == CHECK_OFFLINE));
        }

        let reason = output
            .lines()
            .find_map(|line| line.strip_prefix("ERROR "))
            .map(|reason| format!(": {reason}"))
            .unwrap_or_default();
        Err(eyre!(
            "Blender {version} could not install the add-on{reason}"
        ))
    }

    fn install_with(
        blenders: &[PathBuf],
        get_zip: impl FnOnce() -> Result<Vec<u8>>,
    ) -> Result<Option<String>> {
        let mut supported = Vec::new();
        let mut too_old = Vec::new();
        let mut problems = Vec::new();
        for blender in blenders {
            match run_with_timeout(Command::new(blender).arg("--version")) {
                Ok((_, output)) => match Self::read_version(&output) {
                    Some(version) => {
                        let (major, minor, patch) = version;
                        let text = format!("{major}.{minor}.{patch}");
                        if version >= (4, 2, 0) {
                            supported.push((blender, text));
                        } else {
                            too_old.push(text);
                        }
                    }
                    None => problems.push(format!("{} did not start", blender.display())),
                },
                Err(e) => problems.push(e.to_string()),
            }
        }
        if supported.is_empty() && !too_old.is_empty() {
            problems.push(format!(
                "Blender 4.2 or newer is needed, you have {}",
                too_old.join(" and ")
            ));
        }

        let mut is_installed = false;
        let mut is_online = true;
        if !supported.is_empty() {
            let cache = dirs::cache_dir().ok_or_else(|| eyre!("Could not find a folder to use"))?;
            fs::create_dir_all(&cache)?;
            let folder = tempfile::tempdir_in(cache)?;
            let zip = folder.path().join("blender-hackatime.zip");
            fs::write(&zip, get_zip()?)?;

            for (blender, version) in &supported {
                match Self::install_into(blender, version, &zip) {
                    Ok(online) => {
                        is_installed = true;
                        is_online &= online;
                    }
                    Err(e) => problems.push(e.to_string()),
                }
            }
        }

        if is_installed && !is_online {
            problems.push(
                "Open Blender and click \"Allow Online Access\" at the bottom of the window. Hackatime can't send your time until then"
                    .to_string(),
            );
        }
        let problems = problems.join(". ");
        if !is_installed {
            return Err(eyre!(problems));
        }
        Ok(Some(problems).filter(|text| !text.is_empty()))
    }
}

impl EditorPlugin for Blender {
    fn name(&self) -> String {
        "Blender".to_string()
    }

    fn is_installed(&self) -> bool {
        !Self::find_all().is_empty()
    }

    fn install(&self) -> Result<Option<String>> {
        let process = if cfg!(windows) {
            "blender"
        } else {
            "^blender$"
        };
        let is_open = is_process_running(process);
        let problems = Self::install_with(&Self::find_all(), || download(DOWNLOAD_URL))?;

        let open_warning = is_open.then(|| {
            "Blender is open. Close it and run this setup again, or Hackatime may stay off."
                .to_string()
        });
        let warnings: Vec<String> = open_warning.into_iter().chain(problems).collect();
        Ok(Some(warnings.join(" ")).filter(|text| !text.is_empty()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_version_finds_the_version_between_other_lines() {
        let output = "a script says hello 1.2.3\nBlender 4.2.3 LTS\n\tbuild date: 2024-10-14";
        assert_eq!(Blender::read_version(output), Some((4, 2, 3)));
        assert_eq!(Blender::read_version("cannot open display"), None);
    }

    #[test]
    fn without_duplicates_skips_missing_files() {
        let folder = tempfile::tempdir().unwrap();
        let one = folder.path().join("one");
        let two = folder.path().join("two");
        fs::write(&one, "").unwrap();
        fs::write(&two, "").unwrap();
        let paths = vec![
            one.clone(),
            folder.path().join("missing"),
            two.clone(),
            one.clone(),
        ];
        assert_eq!(Blender::without_duplicates(paths), [one, two]);
    }

    #[cfg(unix)]
    #[test]
    fn without_duplicates_keeps_one_of_a_link_and_its_file() {
        let folder = tempfile::tempdir().unwrap();
        let real = folder.path().join("real");
        let link = folder.path().join("link");
        fs::write(&real, "").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert_eq!(
            Blender::without_duplicates(vec![link.clone(), real]),
            [link]
        );
    }

    #[cfg(unix)]
    #[test]
    fn install_refuses_an_old_blender_without_downloading() {
        let folder = tempfile::tempdir().unwrap();
        let blender = folder.path().join("blender");
        let script = r#"printf '#!/bin/sh\necho Blender 4.1.1\n' > "$0" && chmod +x "$0""#;
        let made = Command::new("sh")
            .args(["-c", script])
            .arg(&blender)
            .status();
        assert!(made.unwrap().success());
        let error = Blender::install_with(&[blender], || panic!("downloaded")).unwrap_err();
        assert_eq!(
            error.to_string(),
            "Blender 4.2 or newer is needed, you have 4.1.1"
        );
    }
}
