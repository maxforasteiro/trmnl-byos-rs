//! Ruby `Screens::Faux`: a screen-like value that is not a DB row (served from the static assets dir).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Faux {
    pub id: i64,
    pub label: String,
    pub name: String,
    /// Asset file name under `/assets`.
    pub uri: String,
    pub width: i64,
    pub height: i64,
}

impl Default for Faux {
    fn default() -> Self {
        Self { id: 0, label: "Faux".into(), name: "faux".into(), uri: "setup.svg".into(), width: 800, height: 480 }
    }
}

impl Faux {
    pub fn image_uri(&self) -> String {
        format!("/assets/{}", self.uri)
    }

    /// Ruby `Interrupts::Wipe`: `faux.with(name: "screen_wiper.png")`.
    pub fn wiper() -> Self {
        Self { name: "screen_wiper.png".into(), uri: "screen_wiper.png".into(), ..Self::default() }
    }
}
