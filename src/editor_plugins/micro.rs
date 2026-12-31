use std::path::{Path, PathBuf};
use std::process::Command;

use color_eyre::{Result, eyre::eyre};
use jsonc_parser::json;
use which::which;

use super::EditorPlugin;
use super::utils::{edit_settings, require_version, run_with_timeout};

const PLUGIN_REPO: &str =
    "https://raw.githubusercontent.com/hackclub/micro-hackatime/main/repo.json";

pub struct Micro;

impl Micro {
    fn config_dir() -> Option<PathBuf> {
        let from_env = |name| std::env::var_os(name).filter(|value| !value.is_empty());
        if let Some(dir) = from_env("MICRO_CONFIG_HOME") {
            return Some(PathBuf::from(dir));
        }
        from_env("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| dirs::home_dir().map(|home| home.join(".config")))
            .map(|dir| dir.join("micro"))
    }

    fn add_plugin_repo(settings: &Path) -> Result<()> {
        edit_settings(settings, |object| {
            let repos = object
                .array_value_or_create("pluginrepos")
                .ok_or_else(|| eyre!("pluginrepos in settings.json must be a list"))?;
            let is_listed = repos.elements().iter().any(|repo| {
                repo.as_string_lit()
                    .and_then(|text| text.decoded_value().ok())
                    .is_some_and(|url| url == PLUGIN_REPO)
            });
            if !is_listed {
                repos.append(json!(PLUGIN_REPO));
            }
            Ok(())
        })
    }

    fn has_checked_for_update(output: &str) -> bool {
        output.contains("Nothing to install") || output.contains("plugins installed")
    }

    fn install_with(micro: &Path, config_dir: &Path) -> Result<Option<String>> {
        require_version("Micro", Command::new(micro).arg("-version"), (2, 0, 14))?;
        Self::add_plugin_repo(&config_dir.join("settings.json"))?;

        let run = |args: &[&str]| {
            let mut command = Command::new(micro);
            command.arg("-config-dir").arg(config_dir).args(args);
            run_with_timeout(&mut command).map(|(_, output)| output)
        };
        let plugins = config_dir.join("plug");
        let plugin = plugins.join("hackatime").join("hackatime.lua");
        let mut warnings = Vec::new();
        if plugin.exists() {
            let output = run(&["-plugin", "update", "hackatime"])?;
            if !Self::has_checked_for_update(&output) {
                warnings.push(
                    "Could not look for an update. Check your internet and run this setup again.",
                );
            }
        } else {
            let output = run(&["-plugin", "install", "hackatime"])?;
            if !plugin.exists() {
                return Err(eyre!("Micro could not install the plugin: {output}"));
            }
        }

        if plugins.join("wakatime").exists() {
            run(&["-plugin", "remove", "wakatime"])?;
            warnings.push(if plugins.join("wakatime").exists() {
                "Remove Micro's wakatime plugin. Hackatime won't record while it is installed."
            } else {
                "Removed Micro's wakatime plugin, because Hackatime replaces it."
            });
        }
        Ok(Some(warnings.join(" ")).filter(|text| !text.is_empty()))
    }
}

impl EditorPlugin for Micro {
    fn name(&self) -> String {
        "Micro".to_string()
    }

    fn is_installed(&self) -> bool {
        which("micro").is_ok()
    }

    fn install(&self) -> Result<Option<String>> {
        let micro = which("micro").map_err(|_| eyre!("Micro not found in your PATH"))?;
        let config_dir = Self::config_dir()
            .ok_or_else(|| eyre!("Could not determine Micro config directory"))?;
        Self::install_with(&micro, &config_dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add_to(before: &str) -> Result<String> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("settings.json");
        std::fs::write(&path, before)?;
        Micro::add_plugin_repo(&path)?;
        Ok(std::fs::read_to_string(path)?)
    }

    #[test]
    fn add_plugin_repo_starts_a_new_file() {
        let settings = add_to("").unwrap();
        assert!(settings.contains(&format!("\"pluginrepos\": [\"{PLUGIN_REPO}\"]")));
    }

    #[test]
    fn add_plugin_repo_keeps_everything_else() {
        let before = "{\n    // two spaces\n    \"tabsize\": 2,\n    \"pluginrepos\": [\"https://example.com/repo.json\"],\n}\n";
        let after = add_to(before).unwrap();
        let wanted = before.replace("repo.json\"]", &format!("repo.json\", \"{PLUGIN_REPO}\"]"));
        assert_eq!(after, wanted);
    }

    #[test]
    fn add_plugin_repo_changes_nothing_the_second_time() {
        let once = add_to("{\"tabsize\": 2}").unwrap();
        assert_eq!(add_to(&once).unwrap(), once);
    }

    #[test]
    fn has_checked_for_update_reads_what_micro_prints() {
        let checking = "Checking for plugin updates\n";
        for end in [
            "Nothing to install / update",
            "One or more plugins installed.",
        ] {
            assert!(Micro::has_checked_for_update(&format!("{checking}{end}")));
        }
        assert!(!Micro::has_checked_for_update(&format!(
            "{checking}Failed to query plugin repository:\nunable to find a matching version for \"hackatime\""
        )));
    }

    #[test]
    fn add_plugin_repo_refuses_broken_settings() {
        assert!(add_to("{\"tabsize\": ").is_err());
        assert!(add_to("{\"pluginrepos\": \"one\"}").is_err());
    }
}
