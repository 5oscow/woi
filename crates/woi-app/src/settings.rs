//! User settings: which key opens which wheel, and where results are saved.
//! Stored in the app's preferences (NSUserDefaults). Launch at login is not
//! stored here: macOS owns that state (`woi_mac::login_item`).

use std::path::PathBuf;

use woi_mac::Modifier;

use crate::controller::WheelKind;

const KEY_CONVERT: &str = "wheelKeyConvert";
const KEY_TOOLS: &str = "wheelKeyTools";
const KEY_ACTIONS: &str = "wheelKeyActions";
const KEY_SAVE_FOLDER: &str = "saveFolder";

/// Every modifier a wheel can use, in the order Settings shows them.
pub const MODIFIERS: [Modifier; 4] = [
    Modifier::Shift,
    Modifier::Command,
    Modifier::Control,
    Modifier::Option,
];

/// Which modifier opens each wheel. The three are always distinct, so at
/// most one modifier is left without a wheel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WheelKeys {
    pub convert: Modifier,
    pub tools: Modifier,
    pub actions: Modifier,
}

impl Default for WheelKeys {
    fn default() -> Self {
        WheelKeys {
            convert: Modifier::Shift,
            tools: Modifier::Command,
            actions: Modifier::Control,
        }
    }
}

impl WheelKeys {
    pub fn modifier_for(&self, kind: WheelKind) -> Modifier {
        match kind {
            WheelKind::Convert => self.convert,
            WheelKind::Tools => self.tools,
            WheelKind::Actions => self.actions,
        }
    }

    pub fn kind_for(&self, modifier: Modifier) -> Option<WheelKind> {
        [WheelKind::Convert, WheelKind::Tools, WheelKind::Actions]
            .into_iter()
            .find(|kind| self.modifier_for(*kind) == modifier)
    }

    fn slot(&mut self, kind: WheelKind) -> &mut Modifier {
        match kind {
            WheelKind::Convert => &mut self.convert,
            WheelKind::Tools => &mut self.tools,
            WheelKind::Actions => &mut self.actions,
        }
    }

    /// Give `kind` the key `modifier`. A wheel that already had that key
    /// takes `kind`'s old key, so no two wheels ever share one.
    pub fn assign(&mut self, kind: WheelKind, modifier: Modifier) {
        let old = self.modifier_for(kind);
        if let Some(other) = self.kind_for(modifier) {
            *self.slot(other) = old;
        }
        *self.slot(kind) = modifier;
    }

    fn is_valid(&self) -> bool {
        self.convert != self.tools && self.convert != self.actions && self.tools != self.actions
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub keys: WheelKeys,
    /// `None`: save results next to the original (the default).
    pub save_folder: Option<PathBuf>,
}

pub fn modifier_id(modifier: Modifier) -> &'static str {
    match modifier {
        Modifier::Shift => "shift",
        Modifier::Command => "command",
        Modifier::Control => "control",
        Modifier::Option => "option",
    }
}

fn modifier_from_id(id: &str) -> Option<Modifier> {
    MODIFIERS.into_iter().find(|m| modifier_id(*m) == id)
}

/// The key's symbol, as macOS menus draw it.
pub fn modifier_symbol(modifier: Modifier) -> &'static str {
    match modifier {
        Modifier::Shift => "⇧",
        Modifier::Command => "⌘",
        Modifier::Control => "⌃",
        Modifier::Option => "⌥",
    }
}

pub fn modifier_name(modifier: Modifier) -> &'static str {
    match modifier {
        Modifier::Shift => "Shift",
        Modifier::Command => "Command",
        Modifier::Control => "Control",
        Modifier::Option => "Option",
    }
}

impl Settings {
    /// Build settings from stored strings; anything missing, unknown or
    /// conflicting falls back to the defaults.
    pub fn from_stored(get: impl Fn(&str) -> Option<String>) -> Settings {
        let defaults = WheelKeys::default();
        let key = |name: &str, fallback: Modifier| {
            get(name)
                .as_deref()
                .and_then(modifier_from_id)
                .unwrap_or(fallback)
        };
        let keys = WheelKeys {
            convert: key(KEY_CONVERT, defaults.convert),
            tools: key(KEY_TOOLS, defaults.tools),
            actions: key(KEY_ACTIONS, defaults.actions),
        };
        Settings {
            keys: if keys.is_valid() { keys } else { defaults },
            save_folder: get(KEY_SAVE_FOLDER)
                .filter(|path| !path.is_empty())
                .map(PathBuf::from),
        }
    }

    /// The (key, value) pairs to store; `None` removes the key.
    pub fn to_stored(&self) -> Vec<(&'static str, Option<String>)> {
        vec![
            (KEY_CONVERT, Some(modifier_id(self.keys.convert).into())),
            (KEY_TOOLS, Some(modifier_id(self.keys.tools).into())),
            (KEY_ACTIONS, Some(modifier_id(self.keys.actions).into())),
            (
                KEY_SAVE_FOLDER,
                self.save_folder
                    .as_ref()
                    .map(|path| path.to_string_lossy().into_owned()),
            ),
        ]
    }

    pub fn load() -> Settings {
        Settings::from_stored(woi_mac::pref_string)
    }

    pub fn save(&self) {
        for (key, value) in self.to_stored() {
            woi_mac::set_pref_string(key, value.as_deref());
        }
    }

    /// Where a job's result goes: the chosen folder if it still exists,
    /// otherwise next to the original.
    pub fn output_dir(&self) -> Option<PathBuf> {
        self.save_folder.clone().filter(|folder| folder.is_dir())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn default_keys_match_the_original_wheels() {
        let keys = WheelKeys::default();
        assert_eq!(keys.kind_for(Modifier::Shift), Some(WheelKind::Convert));
        assert_eq!(keys.kind_for(Modifier::Command), Some(WheelKind::Tools));
        assert_eq!(keys.kind_for(Modifier::Control), Some(WheelKind::Actions));
        assert_eq!(keys.kind_for(Modifier::Option), None);
    }

    #[test]
    fn assigning_a_free_key_frees_the_old_one() {
        let mut keys = WheelKeys::default();
        keys.assign(WheelKind::Convert, Modifier::Option);
        assert_eq!(keys.convert, Modifier::Option);
        assert_eq!(keys.kind_for(Modifier::Shift), None);
        assert!(keys.is_valid());
    }

    #[test]
    fn assigning_a_taken_key_swaps() {
        let mut keys = WheelKeys::default();
        keys.assign(WheelKind::Convert, Modifier::Command);
        assert_eq!(keys.convert, Modifier::Command);
        assert_eq!(keys.tools, Modifier::Shift);
        assert_eq!(keys.actions, Modifier::Control);
        keys.assign(WheelKind::Actions, Modifier::Control);
        assert_eq!(keys.actions, Modifier::Control);
        assert!(keys.is_valid());
    }

    #[test]
    fn stored_round_trip() {
        let mut settings = Settings::default();
        settings.keys.assign(WheelKind::Tools, Modifier::Option);
        settings.save_folder = Some(PathBuf::from("/Users/me/Downloads"));
        let stored: HashMap<_, _> = settings
            .to_stored()
            .into_iter()
            .filter_map(|(k, v)| v.map(|v| (k.to_string(), v)))
            .collect();
        let loaded = Settings::from_stored(|key| stored.get(key).cloned());
        assert_eq!(loaded, settings);
    }

    #[test]
    fn bad_stored_values_fall_back() {
        let loaded = Settings::from_stored(|key| match key {
            // two wheels on one key is invalid: back to the defaults
            KEY_CONVERT | KEY_TOOLS => Some("shift".into()),
            KEY_ACTIONS => Some("hyper".into()),
            KEY_SAVE_FOLDER => Some(String::new()),
            _ => None,
        });
        assert_eq!(loaded, Settings::default());
    }

    #[test]
    fn missing_save_folder_means_next_to_original() {
        let settings = Settings {
            save_folder: Some(PathBuf::from("/definitely/not/here/woi")),
            ..Settings::default()
        };
        assert_eq!(settings.output_dir(), None);
    }
}
