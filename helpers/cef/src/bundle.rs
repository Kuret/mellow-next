use std::path::Path;

/// CEF normally uses the first .app in the path. Packaged inside Mellow
/// Next.app, only mellowcef.app contains the framework and its resources.
pub fn containing(exe: &Path) -> Option<&Path> {
    let enclosing = exe.ancestors().nth(3)?;
    if enclosing.extension()? != "app" {
        return None;
    }
    // A renderer or cleanup child lives in its own .app in Frameworks.
    let bundle = match enclosing.parent()?.file_name()?.to_str()? {
        "Frameworks" => enclosing.ancestors().nth(3)?,
        _ => enclosing,
    };
    (bundle.extension()? == "app"
        && bundle
            .join("Contents/Frameworks/Chromium Embedded Framework.framework")
            .is_dir())
    .then_some(bundle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_processes_use_the_bundle_containing_chromium() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let app = dir
            .path()
            .join("Mellow Next.app/Contents/Helpers/mellowcef.app");
        let main = app.join("Contents/MacOS/mellowcef");
        let child =
            app.join("Contents/Frameworks/mellowcef Helper.app/Contents/MacOS/mellowcef Helper");
        assert_eq!(containing(&child), None);
        std::fs::create_dir_all(
            app.join("Contents/Frameworks/Chromium Embedded Framework.framework"),
        )?;
        assert_eq!(containing(&main), Some(app.as_path()));
        assert_eq!(containing(&child), Some(app.as_path()));
        assert_eq!(containing(&dir.path().join("mellowcef")), None);
        Ok(())
    }
}
