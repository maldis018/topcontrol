//! App-side scenes: a named set of setting values, stored in the config
//! and applied one setting at a time through the guarded writes. The DAC's
//! own scenes stay on the deny list (docs/gui-design.md).
//!
//! Loud settings (DAC mode, output level) and power are never part of a
//! scene. Volume goes through the same floor, ceiling and jump limit as
//! every other change the app makes.

use serde::{Deserialize, Serialize};
use topctl_proto::{Setting, Settings};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Field {
    Volume,
    Input,
    Output,
    Peq,
    PcmFilter,
    DsdFilter,
    Balance,
    Polarity,
    Brightness,
}

impl Field {
    pub const ALL: [Field; 9] = [
        Field::Volume,
        Field::Input,
        Field::Output,
        Field::Peq,
        Field::PcmFilter,
        Field::DsdFilter,
        Field::Balance,
        Field::Polarity,
        Field::Brightness,
    ];

    pub fn setting(self) -> Setting {
        match self {
            Field::Volume => Setting::Volume,
            Field::Input => Setting::Input,
            Field::Output => Setting::Output,
            Field::Peq => Setting::PeqPreset,
            Field::PcmFilter => Setting::PcmFilter,
            Field::DsdFilter => Setting::DsdFilter,
            Field::Balance => Setting::Balance,
            Field::Polarity => Setting::Polarity,
            Field::Brightness => Setting::Brightness,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub field: Field,
    /// Raw write value, as `Setting::current` reports it.
    pub value: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scene {
    pub name: String,
    pub entries: Vec<Entry>,
}

impl Scene {
    /// Store the current values of the chosen fields.
    pub fn capture(name: &str, fields: &[Field], s: &Settings) -> Self {
        Self {
            name: name.trim().to_owned(),
            entries: Field::ALL
                .into_iter()
                .filter(|f| fields.contains(f))
                .map(|field| Entry {
                    field,
                    value: field.setting().current(s),
                })
                .collect(),
        }
    }

    /// Writes in the order to send them, skipping values already set.
    /// Volume goes first when it makes things quieter and last otherwise,
    /// so a scene that also changes the output path never plays the new
    /// path at the old, louder level.
    pub fn plan(&self, s: &Settings) -> Vec<Entry> {
        let mut out: Vec<Entry> = self
            .entries
            .iter()
            .filter(|e| e.field.setting().current(s) != e.value)
            .cloned()
            .collect();
        if let Some(i) = out.iter().position(|e| e.field == Field::Volume) {
            let vol = out.remove(i);
            // Higher raw is quieter.
            if vol.value > i32::from(s.volume.raw()) {
                out.insert(0, vol);
            } else {
                out.push(vol);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(vol_raw: u8, input: u32) -> Settings {
        let mut words = [0u32; 49];
        words[9] = u32::from(vol_raw);
        words[11] = input;
        Settings::from_words(&words).unwrap()
    }

    #[test]
    fn capture_only_ticked() {
        let s = settings(40, 1);
        let sc = Scene::capture(" Desk ", &[Field::Input, Field::Volume], &s);
        assert_eq!(sc.name, "Desk");
        assert_eq!(
            sc.entries,
            vec![
                Entry {
                    field: Field::Volume,
                    value: 40
                },
                Entry {
                    field: Field::Input,
                    value: 1
                },
            ]
        );
    }

    #[test]
    fn volume_order_depends_on_direction() {
        let scene = |vol| Scene {
            name: "x".into(),
            entries: vec![
                Entry {
                    field: Field::Volume,
                    value: vol,
                },
                Entry {
                    field: Field::Input,
                    value: 2,
                },
            ],
        };
        let s = settings(40, 0);
        let quieter = scene(60).plan(&s);
        assert_eq!(quieter[0].field, Field::Volume);
        let louder = scene(30).plan(&s);
        assert_eq!(louder.last().unwrap().field, Field::Volume);
        // Already set: skipped.
        let same = scene(40).plan(&settings(40, 2));
        assert!(same.is_empty());
    }

    #[test]
    fn toml_round_trip() {
        let sc = Scene::capture("A", &Field::ALL, &settings(15, 0));
        let text = toml::to_string(&sc).unwrap();
        assert_eq!(toml::from_str::<Scene>(&text).unwrap(), sc);
    }
}
