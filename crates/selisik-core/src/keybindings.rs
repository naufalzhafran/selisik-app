//! Shortcuts from the `[keybindings.*]` sections of the configuration.

use crate::config::Config;

/// A key combination, written in the configuration as `ctrlOrCmd+shift+t`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Shortcut {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Command on macOS, the Windows or Super key elsewhere.
    pub platform: bool,
    /// Lower case, with GPUI's names: `a`, `f5`, `escape`, `pageup`.
    pub key: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Os {
    Mac,
    Other,
}

impl Os {
    pub const CURRENT: Self = if cfg!(target_os = "macos") {
        Self::Mac
    } else {
        Self::Other
    };
}

impl Shortcut {
    /// Returns `None` if there is not exactly one key besides the modifiers.
    pub fn parse(text: &str, os: Os) -> Option<Self> {
        let mac = os == Os::Mac;
        let mut shortcut = Self::default();
        for part in text.split('+') {
            let part = part.trim().to_lowercase();
            match part.as_str() {
                "ctrl" | "control" => shortcut.ctrl = true,
                "cmd" | "command" | "super" | "meta" | "windows" => shortcut.platform = true,
                "ctrlorcmd" | "cmdorctrl" | "controlorcommand" | "commandorcontrol" => {
                    *(if mac {
                        &mut shortcut.platform
                    } else {
                        &mut shortcut.ctrl
                    }) = true
                }
                "altorcmd" | "cmdoralt" | "altorcommand" | "commandoralt" => {
                    *(if mac {
                        &mut shortcut.platform
                    } else {
                        &mut shortcut.alt
                    }) = true
                }
                "alt" | "option" => shortcut.alt = true,
                "shift" => shortcut.shift = true,
                "" => return None,
                _ if !shortcut.key.is_empty() => return None,
                "esc" => shortcut.key = "escape".into(),
                "return" => shortcut.key = "enter".into(),
                // The key labelled "delete" on a Mac is backspace.
                "delete" if mac => shortcut.key = "backspace".into(),
                key => shortcut.key = key.into(),
            }
        }
        (!shortcut.key.is_empty()).then_some(shortcut)
    }

    /// GPUI's notation, such as `cmd-shift-t`.
    pub fn to_gpui(&self) -> String {
        let mut text = String::new();
        for (held, name) in [
            (self.ctrl, "ctrl-"),
            (self.alt, "alt-"),
            (self.platform, "cmd-"),
            (self.shift, "shift-"),
        ] {
            if held {
                text.push_str(name);
            }
        }
        text + &self.key
    }

    /// The keys to show, such as `⌘`, `⇧` and `T`.
    pub fn labels(&self, os: Os) -> Vec<String> {
        let mac = os == Os::Mac;
        let mut labels: Vec<String> = [
            (self.ctrl, if mac { "⌃" } else { "Ctrl" }),
            (self.platform, if mac { "⌘" } else { "Super" }),
            (self.alt, if mac { "⌥" } else { "Alt" }),
            (self.shift, if mac { "⇧" } else { "Shift" }),
        ]
        .into_iter()
        .filter(|(held, _)| *held)
        .map(|(_, label)| label.into())
        .collect();
        labels.push(match self.key.as_str() {
            "pageup" => "PageUp".into(),
            "pagedown" => "PageDown".into(),
            "escape" => "Esc".into(),
            key => {
                let mut chars = key.chars();
                let first = chars.next().into_iter().flat_map(char::to_uppercase);
                first.chain(chars).collect()
            }
        });
        labels
    }
}

impl Config {
    /// The shortcuts for an action such as `tab.closeTab`. Empty if it has none.
    pub fn shortcuts(&self, action: &str, os: Os) -> Vec<Shortcut> {
        let mut shortcuts = Vec::new();
        for text in self.one_or_more(&format!("keybindings.{action}")) {
            match Shortcut::parse(text, os) {
                Some(shortcut) if !shortcuts.contains(&shortcut) => shortcuts.push(shortcut),
                Some(_) => {}
                None => tracing::warn!("Shortcut for {action} is not valid: {text}"),
            }
        }
        shortcuts
    }

    /// Every action that can have a shortcut, such as `tab.closeTab`.
    pub fn actions(&self) -> impl Iterator<Item = &str> {
        self.keys("keybindings")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gpui(config: &Config, action: &str, os: Os) -> Vec<String> {
        let shortcuts = config.shortcuts(action, os);
        shortcuts.iter().map(Shortcut::to_gpui).collect()
    }

    #[test]
    fn default_shortcuts_follow_the_system() {
        let config = Config::parse("", "");
        let refresh = "general.refresh";
        assert_eq!(gpui(&config, refresh, Os::Mac), ["f5", "cmd-r"]);
        assert_eq!(gpui(&config, refresh, Os::Other), ["f5", "ctrl-r"]);
        assert_eq!(gpui(&config, "tab.switchTab1", Os::Mac), ["cmd-1"]);
        assert_eq!(gpui(&config, "tab.switchTab1", Os::Other), ["alt-1"]);
        assert_eq!(
            gpui(&config, "general.deleteSelection", Os::Mac),
            ["alt-cmd--"]
        );
        // On a Mac, "backspace" and "delete" are the same key.
        let null = "tableTable.nullSelection";
        assert_eq!(gpui(&config, null, Os::Mac), ["backspace"]);
        assert_eq!(gpui(&config, null, Os::Other), ["backspace", "delete"]);
    }

    #[test]
    fn every_default_shortcut_is_valid() {
        let config = Config::parse("", "");
        assert_eq!(config.actions().count(), 55);
        for action in config.actions() {
            let written = config.one_or_more(&format!("keybindings.{action}")).len();
            assert_eq!(
                config.shortcuts(action, Os::Other).len(),
                written,
                "{action}"
            );
        }
    }

    #[test]
    fn users_replace_or_remove_shortcuts() {
        let config = Config::parse(
            "",
            "[keybindings.general]\nrefresh = ctrl+shift+f12\naddRow[] = f2\naddRow[] = f3\nsave =\nundo = ctrl+a+b",
        );
        let get = |action| gpui(&config, action, Os::Mac);
        assert_eq!(get("general.refresh"), ["ctrl-shift-f12"]);
        assert_eq!(get("general.addRow"), ["f2", "f3"]);
        assert!(get("general.save").is_empty());
        assert!(get("general.undo").is_empty());
        assert!(config.warnings.is_empty());
    }

    #[test]
    fn labels_match_the_system() {
        let shortcut = |os| Shortcut::parse("ctrlOrCmd+shift+pagedown", os).unwrap();
        assert_eq!(shortcut(Os::Mac).labels(Os::Mac), ["⌘", "⇧", "PageDown"]);
        assert_eq!(
            shortcut(Os::Other).labels(Os::Other),
            ["Ctrl", "Shift", "PageDown"]
        );
    }
}
