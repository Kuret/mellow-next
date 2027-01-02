//! Closed set of local pages served by the isolated TLS runner.
pub const LOGIN: &str = "https://login.example.test";
pub const SIBLING: &str = "https://sibling.example.test:8443";
pub const OTHER: &str = "https://unrelated.test:8443";

#[derive(Clone, Copy, Debug)]
pub enum Case {
    Basic,
    Menubar,
    Delayed,
    Shadow,
    Decoys,
    Selected,
    Selection,
    Copy,
    First,
    Second,
    Challenge,
    Split,
    Signup,
    Change,
    Mutation,
    Hidden,
    Covered,
    Readonly,
    Mixed,
    Frame,
    Sandbox,
    Spoof,
    Save,
    SaveSpa,
    SaveMoved,
    SaveShadow,
    SaveRejected,
    SaveScripted,
    SaveLeave,
}

impl Case {
    pub fn url(self, origin: &str) -> String {
        assert!(matches!(origin, LOGIN | SIBLING | OTHER));
        format!("{origin}/signin#{self:?}").to_ascii_lowercase()
    }
}
