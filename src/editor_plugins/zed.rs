use std::path::{Path, PathBuf};
use std::process::Command;

use color_eyre::{Result, eyre::eyre};
use jsonc_parser::json;

use super::EditorPlugin;
use super::utils::{edit_settings, is_process_running};

pub struct Zed;

const EXTENSION_ID: &str = "hackatime"; // by espcaa

impl Zed {
    fn has_url_handler() -> bool {
        #[cfg(target_os = "macos")]
        {
            Command::new("/usr/bin/open")
                .args(["-Ra", "zed"])
                .output()
                .is_ok_and(|o| o.status.success())
        }

        #[cfg(target_os = "linux")]
        {
            if let Ok(o) = Command::new("xdg-mime")
                .args(["query", "default", "x-scheme-handler/zed"])
                .output()
            {
                if o.status.success() && !o.stdout.is_empty() {
                    return true;
                }
            }
            [
                PathBuf::from("/usr/bin/zed"),
                PathBuf::from("/usr/bin/zeditor"),
                PathBuf::from("/usr/local/bin/zed"),
                dirs::home_dir()
                    .map(|h| h.join(".local/bin/zed"))
                    .unwrap_or_default(),
            ]
            .iter()
            .any(|p| p.exists())
        }

        #[cfg(target_os = "windows")]
        {
            Command::new("reg")
                .args(["query", r"HKEY_CLASSES_ROOT\zed"])
                .output()
                .is_ok_and(|o| o.status.success())
        }

        #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
        {
            false
        }
    }

    fn config_dir() -> Option<PathBuf> {
        #[cfg(target_os = "macos")]
        {
            dirs::home_dir().map(|h| h.join(".config/zed"))
        }

        #[cfg(target_os = "linux")]
        {
            std::env::var("FLATPAK_XDG_CONFIG_HOME")
                .map(|p| PathBuf::from(p).join("zed"))
                .ok()
                .or_else(|| dirs::config_dir().map(|c| c.join("zed")))
        }

        #[cfg(target_os = "windows")]
        {
            dirs::config_dir().map(|c| c.join("Zed"))
        }

        #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
        {
            None
        }
    }

    fn add_extension_to_settings(settings_path: &Path) -> Result<()> {
        edit_settings(settings_path, |object| {
            let extensions = object
                .object_value_or_create("auto_install_extensions")
                .ok_or_else(|| eyre!("auto_install_extensions must be an object"))?;
            match extensions.get(EXTENSION_ID) {
                None => {
                    extensions.append(EXTENSION_ID, json!(true));
                }
                Some(prop) => {
                    prop.set_value(json!(true));
                }
            }
            Ok(())
        })
    }
}

impl EditorPlugin for Zed {
    fn name(&self) -> String {
        "Zed".to_string()
    }

    fn is_installed(&self) -> bool {
        Self::has_url_handler()
    }

    fn install(&self) -> Result<Option<String>> {
        let warning = if is_process_running("zed") {
            Some("Zed appears to be running - you'll need to restart the editor to finalize installation.".to_string())
        } else {
            None
        };

        let settings_path = Self::config_dir()
            .ok_or_else(|| eyre!("Could not determine Zed config directory"))?
            .join("settings.json");

        Self::add_extension_to_settings(&settings_path)?;
        Ok(warning)
    }
}
