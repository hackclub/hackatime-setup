use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use color_eyre::{Result, eyre::eyre};
use which::which;

use super::EditorPlugin;
use super::utils::{download, latest_release_tag, parse_version, run_with_timeout};

const REPO: &str = "hackclub/neovim-hackatime";
const GUIDE: &str = "https://hackatime.hackclub.com/docs/editors/neovim";
const TIME_LIMIT: Duration = Duration::from_secs(60);
const PROBE: &str = r#"lua
local lazy = package.loaded["lazy.core.config"]
local plugins = type(lazy) == "table" and lazy.plugins or {}
local old = vim.g.loaded_wakatime ~= nil or package.loaded.wakatime ~= nil or plugins["vim-wakatime"] ~= nil
local new = vim.fn.exists(":HackatimeInfo") == 2 or plugins["neovim-hackatime"] ~= nil
local files = vim.api.nvim_get_runtime_file("lua/hackatime/init.lua", false)
io.stdout:write("\nhackatime-data=", vim.fn.stdpath("data"), "\nhackatime-old=", tostring(old))
io.stdout:write("\nhackatime-new=", tostring(new), "\nhackatime-file=", files[1] or "", "\n")"#;

pub struct Neovim;

struct Probe {
    data_dir: PathBuf,
    has_old_plugin: bool,
    has_plugin: bool,
    plugin_file: PathBuf,
}

impl Probe {
    fn parse(output: &str) -> Option<Self> {
        let value = |name: &str| {
            output
                .lines()
                .find_map(|line| line.trim_end().strip_prefix(name)?.strip_prefix('='))
        };
        Some(Self {
            data_dir: PathBuf::from(value("hackatime-data")?),
            has_old_plugin: value("hackatime-old")? == "true",
            has_plugin: value("hackatime-new")? == "true",
            plugin_file: PathBuf::from(value("hackatime-file")?),
        })
    }

    fn site_dir(&self) -> PathBuf {
        self.data_dir.join("site")
    }

    fn is_managed_elsewhere(&self) -> bool {
        self.has_plugin && !self.plugin_file.starts_with(self.site_dir().join("lua"))
    }
}

impl Neovim {
    fn probe(nvim: &Path) -> Result<Probe> {
        let mut command = Command::new(nvim);
        command.args(["--headless", "-c", &PROBE.replace('\n', " "), "-c", "qa!"]);
        let (_, output) = run_with_timeout(&mut command, TIME_LIMIT)?;
        Probe::parse(&output).ok_or_else(|| eyre!("Neovim did not start properly: {output}"))
    }

    fn unpack_latest(folder: &Path) -> Result<()> {
        let tag = latest_release_tag(REPO)?;
        let archive = download(&format!(
            "https://github.com/{REPO}/archive/refs/tags/{tag}.tar.gz"
        ))?;
        fs::write(folder.join("plugin.tar.gz"), archive)?;
        let mut command = Command::new("tar");
        command
            .current_dir(folder)
            .args(["-xzf", "plugin.tar.gz", "--strip-components=1"]);
        let (unpacked, output) = run_with_timeout(&mut command, TIME_LIMIT)?;
        if unpacked {
            Ok(())
        } else {
            Err(eyre!("Failed to unpack the plugin: {output}"))
        }
    }

    fn put_in_place(new: &Path, site: &Path) -> Result<()> {
        let parts = [("lua", "hackatime"), ("plugin", "hackatime.lua")];
        let old = new.join("old");
        let replace = || -> std::io::Result<()> {
            for (folder, name) in parts {
                let current = site.join(folder).join(name);
                fs::create_dir_all(site.join(folder))?;
                fs::create_dir_all(old.join(folder))?;
                if current.exists() {
                    fs::rename(&current, old.join(folder).join(name))?;
                }
                fs::rename(new.join(folder).join(name), &current)?;
            }
            Ok(())
        };

        replace().map_err(|e| {
            for (folder, name) in parts {
                let current = site.join(folder).join(name);
                let saved = old.join(folder).join(name);
                if saved.exists() {
                    let _ = fs::rename(&current, new.join(folder).join(name));
                    let _ = fs::rename(&saved, &current);
                }
            }
            eyre!("Failed to replace the plugin: {e}")
        })
    }

    fn install_with(nvim: &Path) -> Result<Option<String>> {
        let (_, output) = run_with_timeout(Command::new(nvim).args(["--version"]), TIME_LIMIT)?;
        let version =
            parse_version(&output).ok_or_else(|| eyre!("Could not read Neovim's version"))?;
        if version < (0, 10, 0) {
            let (major, minor, patch) = version;
            return Err(eyre!(
                "Neovim 0.10 or newer is needed, you have {major}.{minor}.{patch}"
            ));
        }

        let mut probe = Self::probe(nvim)?;
        if !probe.is_managed_elsewhere() {
            let site = probe.site_dir();
            fs::create_dir_all(&site)?;
            let folder = tempfile::tempdir_in(&site)?;
            Self::unpack_latest(folder.path())?;
            Self::put_in_place(folder.path(), &site)?;
            probe = Self::probe(nvim)?;
            if !probe.has_plugin {
                return Err(eyre!(
                    "Neovim did not load the plugin. Add it yourself: {GUIDE}"
                ));
            }
        }

        Ok(probe.has_old_plugin.then(|| {
            "Remove wakatime/vim-wakatime from your Neovim plugins. Hackatime won't record while it is installed."
                .to_string()
        }))
    }
}

impl EditorPlugin for Neovim {
    fn name(&self) -> String {
        "Neovim".to_string()
    }

    fn is_installed(&self) -> bool {
        which("nvim").is_ok()
    }

    fn install(&self) -> Result<Option<String>> {
        let nvim = which("nvim").map_err(|_| eyre!("Neovim not found in your PATH"))?;
        Self::install_with(&nvim)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe(new: &str, file: &str) -> Probe {
        Probe::parse(&format!(
            "a warning from init.lua\nhackatime-data=/data/nvim\r\nhackatime-old=false\nhackatime-new={new}\nhackatime-file={file}\n"
        ))
        .unwrap()
    }

    #[test]
    fn probe_reads_its_lines_among_other_output() {
        let found = probe("true", "/data/nvim/site/lua/hackatime/init.lua");
        assert_eq!(found.data_dir, PathBuf::from("/data/nvim"));
        assert!(found.has_plugin);
        assert!(!found.has_old_plugin);
        assert!(Probe::parse("E5113: Error while calling lua chunk").is_none());
    }

    #[test]
    fn only_a_plugin_from_a_plugin_manager_is_left_alone() {
        assert!(!probe("false", "").is_managed_elsewhere());
        assert!(!probe("true", "/data/nvim/site/lua/hackatime/init.lua").is_managed_elsewhere());
        assert!(
            probe(
                "true",
                "/data/nvim/lazy/neovim-hackatime/lua/hackatime/init.lua"
            )
            .is_managed_elsewhere()
        );
        assert!(
            probe(
                "true",
                "/data/nvim/site/pack/core/opt/neovim-hackatime/lua/hackatime/init.lua"
            )
            .is_managed_elsewhere()
        );
    }

    #[test]
    fn put_in_place_replaces_the_older_plugin() {
        let site = tempfile::tempdir().unwrap();
        for (version, file) in [("1", "gone.lua"), ("2", "init.lua")] {
            let new = tempfile::tempdir_in(site.path()).unwrap();
            fs::create_dir_all(new.path().join("lua/hackatime")).unwrap();
            fs::create_dir_all(new.path().join("plugin")).unwrap();
            fs::write(new.path().join("lua/hackatime").join(file), version).unwrap();
            fs::write(new.path().join("plugin/hackatime.lua"), version).unwrap();
            Neovim::put_in_place(new.path(), site.path()).unwrap();
        }
        let lua = site.path().join("lua/hackatime");
        assert!(!lua.join("gone.lua").exists());
        assert_eq!(fs::read_to_string(lua.join("init.lua")).unwrap(), "2");
        let start = site.path().join("plugin/hackatime.lua");
        assert_eq!(fs::read_to_string(start).unwrap(), "2");
    }

    #[test]
    fn put_in_place_brings_the_older_plugin_back_when_it_fails() {
        let site = tempfile::tempdir().unwrap();
        let lua = site.path().join("lua/hackatime");
        let start = site.path().join("plugin/hackatime.lua");
        fs::create_dir_all(&lua).unwrap();
        fs::create_dir_all(site.path().join("plugin")).unwrap();
        fs::write(lua.join("init.lua"), "1").unwrap();
        fs::write(&start, "1").unwrap();

        let new = tempfile::tempdir_in(site.path()).unwrap();
        fs::create_dir_all(new.path().join("lua/hackatime")).unwrap();
        fs::write(new.path().join("lua/hackatime/init.lua"), "2").unwrap();
        assert!(Neovim::put_in_place(new.path(), site.path()).is_err());
        drop(new);

        assert_eq!(fs::read_to_string(lua.join("init.lua")).unwrap(), "1");
        assert_eq!(fs::read_to_string(start).unwrap(), "1");
    }
}
