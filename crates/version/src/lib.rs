//! For identifying a test build. Never use a source label to make an
//! update, compatibility or trust decision.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const SOURCE: &str = env!("MELLOW_SOURCE");
pub const LABEL: &str = concat!(env!("CARGO_PKG_VERSION"), " · ", env!("MELLOW_SOURCE"));

#[cfg(test)]
#[path = "../revision.rs"]
mod revision;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_full_revision_can_supply_the_label() {
        let id = "0123456789abcdef";
        assert_eq!(revision::short(&id.repeat(4)), Some("0123456789ab"));
        assert_eq!(revision::short(&id.repeat(3)[..40]), Some("0123456789ab"));
        for invalid in [
            id,
            "$Format:%H$",
            &"x".repeat(40),
            &"A".repeat(64),
            &"0".repeat(39),
            &format!("{}\n", "d".repeat(39)),
            &"á".repeat(20),
        ] {
            assert_eq!(revision::short(invalid), None);
        }
        assert_eq!(LABEL, format!("{VERSION} · {SOURCE}"));
        assert!(SOURCE == "local" || SOURCE.len() == 12);
    }
}
