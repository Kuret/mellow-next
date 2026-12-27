//! A four-module quiet zone and integer scaling keep the invitation
//! legible on a small display. Never write the image to a file.
use super::{LabError, Result, Session};
use qrcode::{Color, QrCode};
use zeroize::Zeroizing;

fn render(raw: &str) -> anyhow::Result<Vec<u8>> {
    const QUIET: usize = 4;
    const SCALE: usize = 6;
    let qr = QrCode::new(raw)?;
    let modules = qr.width();
    let side = (modules + 2 * QUIET) * SCALE;
    let mut buffer = Zeroizing::new(vec![255u8; side * side]);
    for (i, color) in qr.into_colors().into_iter().enumerate() {
        if color == Color::Light {
            continue;
        }
        let x = (i % modules + QUIET) * SCALE;
        let y = (i / modules + QUIET) * SCALE;
        for dy in 0..SCALE {
            let at = (y + dy) * side + x;
            buffer[at..at + SCALE].fill(0);
        }
    }
    let mut out = vec![];
    let mut encoder = png::Encoder::new(&mut out, side as u32, side as u32);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&buffer)?;
    writer.finish()?;
    Ok(out)
}

#[uniffi::export]
impl Session {
    pub fn device_link_qr(&self, id: String) -> Result<Vec<u8>> {
        if !self.paired {
            return Err(LabError::LinkChanged);
        }
        let raw = Zeroizing::new(self.device_link_text(id)?);
        render(&raw).map_err(|_| LabError::LinkInvalid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_sync::Key;
    use mellow_wire::{Id, Stream, link::LinkCode};
    use std::{
        io::Write,
        process::{Command, Stdio},
    };

    #[test]
    #[ignore = "requires zbarimg"]
    fn scan_real_invitations_without_saving_them() {
        for endpoint in [
            "wss://desk.example:9444/v1/live",
            "ws://127.0.0.1:9707/v1/live",
        ] {
            let code = LinkCode::new(
                endpoint,
                Stream {
                    server: Id::new_v4(),
                    scope: Id::new_v4(),
                    epoch: Id::new_v4(),
                },
                &Key::generate().encode(),
                Some(&Key::generate().encode()),
            )
            .unwrap();
            let raw = code.encode();
            let mut reader = Command::new("zbarimg")
                .args(["--quiet", "--raw", "--nodbus", "-"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            reader
                .stdin
                .take()
                .unwrap()
                .write_all(&render(&raw).unwrap())
                .unwrap();
            let data = reader.wait_with_output().unwrap();
            assert!(
                data.status.success() && data.stdout.strip_suffix(b"\n") == Some(raw.as_bytes())
            );
        }
    }
}
