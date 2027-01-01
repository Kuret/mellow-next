//! Ladybird reads list text, not a compiled index. A fresh folder and the
//! shipped lists must be enough for it, without any download.
use mellow_blocking::{Flavor, Target};
use sha2::{Digest, Sha256};

#[test]
fn the_shipped_lists_give_ladybird_its_text() -> anyhow::Result<()> {
    let data = tempfile::tempdir()?;
    let shipped = mellow_filters::shipped()?;
    let manager = mellow_filters::Manager::open_on_thread(data.path(), &shipped.lists)?;
    manager.network(false, false);
    let (ready, _lease) = manager.ladybird(Target {
        flavor: Flavor::Ladybird,
        mobile: false,
    })?;
    let text = std::fs::read(&ready.path)?;
    let digest = Sha256::digest(&text)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    assert_eq!(digest, ready.sha256);
    assert_eq!(
        ready.path.file_name().unwrap().to_str(),
        Some(&*format!("{digest}.txt"))
    );
    // Less would mean that most of a list was left out.
    assert!(text.len() > 4_000_000, "{}", text.len());
    Ok(())
}
