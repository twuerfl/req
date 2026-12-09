//! Colours for the fulfilment states (LLR-0059), configurable per user and
//! stored outside the project.

use egui::Color32;
use req_engine::Fulfilment;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The colour of each fulfilment state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Colours {
    pub fulfilled: [u8; 3],
    pub partial: [u8; 3],
    pub missing: [u8; 3],
    pub retired: [u8; 3],
}

impl Default for Colours {
    fn default() -> Self {
        Self {
            fulfilled: [0x4c, 0xaf, 0x50],
            partial: [0xe6, 0xc2, 0x29],
            missing: [0xe5, 0x48, 0x48],
            retired: [0x8a, 0x8a, 0x8a],
        }
    }
}

impl Colours {
    /// The colour shown for `state`.
    // REQ: LLR-0059
    pub fn of(&self, state: Fulfilment) -> Color32 {
        let [r, g, b] = match state {
            Fulfilment::Fulfilled => self.fulfilled,
            Fulfilment::Partial => self.partial,
            Fulfilment::Missing => self.missing,
            Fulfilment::Retired => self.retired,
        };
        Color32::from_rgb(r, g, b)
    }

    /// The colour slot of `state`, for editing.
    pub fn slot(&mut self, state: Fulfilment) -> &mut [u8; 3] {
        match state {
            Fulfilment::Fulfilled => &mut self.fulfilled,
            Fulfilment::Partial => &mut self.partial,
            Fulfilment::Missing => &mut self.missing,
            Fulfilment::Retired => &mut self.retired,
        }
    }

    /// Read the colours from `path`; the defaults if there are none yet or
    /// the file cannot be read.
    // REQ: LLR-0059
    pub fn load(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// Store the colours in `path`.
    // REQ: LLR-0059
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(path, json)
    }

    /// Where the colours of this user are kept: the GUI's settings
    /// directory, never the project.
    pub fn default_path() -> Option<PathBuf> {
        let env = |k: &str| {
            std::env::var_os(k)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let dir = if cfg!(windows) {
            env("APPDATA")?
        } else if cfg!(target_os = "macos") {
            env("HOME")?.join("Library/Application Support")
        } else {
            env("XDG_CONFIG_HOME").or_else(|| env("HOME").map(|h| h.join(".config")))?
        };
        Some(dir.join("req-gui").join("colours.json"))
    }
}

/// The state as text, so the colour is never the only sign (LLR-0059).
pub fn label(state: Fulfilment) -> &'static str {
    match state {
        Fulfilment::Fulfilled => "fulfilled",
        Fulfilment::Partial => "partial",
        Fulfilment::Missing => "missing",
        Fulfilment::Retired => "retired",
    }
}
