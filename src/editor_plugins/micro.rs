use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use color_eyre::{Result, eyre::eyre};
use jsonc_parser::{ParseOptions, cst::CstRootNode, json};
use which::which;

use super::EditorPlugin;
use super::utils::{parse_version, run_with_timeout};

const PLUGIN_REPO: &str =
    "https://raw.githubusercontent.com/hackclub/micro-hackatime/main/repo.json";
const TIME_LIMIT: Duration = Duration::from_secs(120);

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

    fn add_plugin_repo(settings: &str) -> Result<String> {
        let settings = if settings.trim().is_empty() {
            "{}"
        } else {
            settings
        };
        let root = CstRootNode::parse(settings, &ParseOptions::default())
            .map_err(|e| eyre!("Invalid settings.json: {e}"))?;
        let repos = root
            .object_value_or_create()
            .ok_or_else(|| eyre!("settings.json must be an object"))?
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
        Ok(root.to_string())
    }

    fn has_checked_for_update(output: &str) -> bool {
        output.contains("Nothing to install") || output.contains("plugins installed")
    }

    fn install_with(micro: &Path, config_dir: &Path) -> Result<Option<String>> {
        let run = |args: &[&str]| {
            let mut command = Command::new(micro);
            command.arg("-config-dir").arg(config_dir).args(args);
            run_with_timeout(&mut command, TIME_LIMIT).map(|(_, output)| output)
        };

        let output = run(&["-version"])?;
        let version =
            parse_version(&output).ok_or_else(|| eyre!("Could not read Micro's version"))?;
        if version < (2, 0, 14) {
            let (major, minor, patch) = version;
            return Err(eyre!(
                "Micro 2.0.14 or newer is needed, you have {major}.{minor}.{patch}"
            ));
        }

        let settings_path = config_dir.join("settings.json");
        let settings = if settings_path.exists() {
            fs::read_to_string(&settings_path)
                .map_err(|e| eyre!("Failed to read {}: {e}", settings_path.display()))?
        } else {
            String::new()
        };
        let new_settings = Self::add_plugin_repo(&settings)?;
        if new_settings != settings {
            fs::create_dir_all(config_dir)?;
            fs::write(&settings_path, new_settings)
                .map_err(|e| eyre!("Failed to write {}: {e}", settings_path.display()))?;
        }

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

    #[test]
    fn add_plugin_repo_starts_a_new_file() {
        let settings = Micro::add_plugin_repo("").unwrap();
        assert!(settings.contains(&format!("\"pluginrepos\": [\"{PLUGIN_REPO}\"]")));
    }

    #[test]
    fn add_plugin_repo_keeps_everything_else() {
        let before = "{\n    // two spaces\n    \"tabsize\": 2,\n    \"pluginrepos\": [\"https://example.com/repo.json\"],\n}\n";
        let after = Micro::add_plugin_repo(before).unwrap();
        let wanted = before.replace("repo.json\"]", &format!("repo.json\", \"{PLUGIN_REPO}\"]"));
        assert_eq!(after, wanted);
    }

    #[test]
    fn add_plugin_repo_changes_nothing_the_second_time() {
        let once = Micro::add_plugin_repo("{\"tabsize\": 2}").unwrap();
        assert_eq!(Micro::add_plugin_repo(&once).unwrap(), once);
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
        assert!(Micro::add_plugin_repo("{\"tabsize\": ").is_err());
        assert!(Micro::add_plugin_repo("{\"pluginrepos\": \"one\"}").is_err());
    }
}
