use super::*;

fn layout() -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC {
        Width: 323,
        Height: 225,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        ..Default::default()
    }
}

fn pattern(layout: &D3D11_TEXTURE2D_DESC) -> Vec<u8> {
    (0..layout.Height)
        .flat_map(|y| {
            (0..layout.Width).flat_map(move |x| [x as u8, 41, y as u8, (131 + x + y) as u8])
        })
        .collect()
}

fn upload(gpu: &Device, desc: &D3D11_TEXTURE2D_DESC, pixels: &[u8]) -> ID3D11Texture2D {
    let source = texture(&gpu.device, desc).unwrap();
    assert_eq!(pixels.len(), (desc.Width * desc.Height * 4) as usize);
    // SAFETY: tightly packed, exactly the full extent of the one mip.
    unsafe {
        gpu.commands
            .UpdateSubresource(&source, 0, None, pixels.as_ptr().cast(), desc.Width * 4, 0)
    };
    source
}

#[test]
fn rejects_stale_extents_unexpected_formats_or_additional_subresources() {
    let valid = layout();
    assert_eq!(validate(&valid, 323, 225).unwrap(), Channels::Bgra);
    assert!(validate(&valid, 322, 225).is_err());
    for bad in [
        D3D11_TEXTURE2D_DESC {
            ArraySize: 2,
            ..valid
        },
        D3D11_TEXTURE2D_DESC {
            MipLevels: 2,
            ..valid
        },
        D3D11_TEXTURE2D_DESC {
            Format: DXGI_FORMAT_R8_UNORM,
            ..valid
        },
        D3D11_TEXTURE2D_DESC { Width: 0, ..valid },
        D3D11_TEXTURE2D_DESC {
            Height: 2561,
            ..valid
        },
        D3D11_TEXTURE2D_DESC {
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 2,
                Quality: 0,
            },
            ..valid
        },
    ] {
        assert!(validate(&bad, bad.Width, bad.Height).is_err());
    }
}

#[test]
fn popups_keep_top_left_origin_and_ignore_pitch_padding() {
    let mut red_blue = [255u8, 0, 0, 245, 9, 9, 9, 9, 0, 0, 255, 91];
    let mut map = D3D11_MAPPED_SUBRESOURCE {
        pData: red_blue.as_mut_ptr().cast(),
        RowPitch: 8,
        DepthPitch: 0,
    };
    // SAFETY: both rows contain an initialized pixel.
    let actual = unsafe { packed(&map, 1, 2, Channels::Rgba) }.unwrap();
    assert_eq!(actual, [0, 0, 255, 245, 255, 0, 0, 91]);
    map.RowPitch = 2;
    // SAFETY: the invalid pitch must be rejected before the first read.
    assert!(unsafe { packed(&map, 1, 2, Channels::Rgba) }.is_err());
}

#[test]
#[ignore = "requires a Windows graphics device"]
fn copies_real_d3d11_textures_with_odd_pixel_widths() {
    let gpu = Device::new(None).unwrap();
    for format in [DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM] {
        let desc = D3D11_TEXTURE2D_DESC {
            Format: format,
            ..layout()
        };
        let mut pixels = pattern(&desc);
        let source = upload(&gpu, &desc, &pixels);
        let channels = validate(&describe(&source), desc.Width, desc.Height).unwrap();
        let actual = gpu.read(&source, channels).unwrap();
        if format == DXGI_FORMAT_R8G8B8A8_UNORM {
            for pixel in pixels.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
        }
        assert_eq!(actual.len(), pixels.len());
        assert_eq!(pixels.iter().zip(actual).position(|(&a, b)| a != b), None);
    }
}
#[test]
#[ignore = "requires a Windows graphics device"]
fn copy_event_finishes_before_the_source_is_reused() {
    let gpu = Device::new(None).unwrap();
    let desc = layout();
    let dest = texture(&gpu.device, &desc).unwrap();
    let pixels = pattern(&desc);
    let source = upload(&gpu, &desc, &pixels);
    gpu.finish_copy(&dest, &source).unwrap();
    let black = vec![0u8; pixels.len()];
    // SAFETY: black is the same size as the original input.
    unsafe {
        gpu.commands
            .UpdateSubresource(&source, 0, None, black.as_ptr().cast(), desc.Width * 4, 0)
    };
    assert!(gpu.read(&dest, Channels::Bgra).unwrap() == pixels);
}

#[test]
#[ignore = "requires keyed NT texture sharing on Windows"]
fn round_trip_between_d3d11_devices() {
    probe().unwrap();
}
#[test]
fn rejects_truncated_frames_out_of_bounds_dimensions_and_pseudo_handles() {
    let mut record = Vec::new();
    record.extend_from_slice(&5_u64.to_le_bytes());
    record.extend_from_slice(&323_u32.to_le_bytes());
    record.extend_from_slice(&225_u32.to_le_bytes());
    record.extend_from_slice(&8_u64.to_le_bytes());
    assert!(Offer::read(&mut record.as_slice()).is_ok());
    for end in 0..record.len() {
        assert!(Offer::read(&mut &record[..end]).is_err());
    }
    for (offset, bad) in [
        (0, 0),
        (8, 159),
        (12, 2561),
        (16, 0),
        (16, u32::MAX),
        (20, 1),
    ] {
        let mut bytes = record.clone();
        bytes[offset..offset + 4].copy_from_slice(&bad.to_le_bytes());
        assert!(Offer::read(&mut bytes.as_slice()).is_err());
    }
}

fn synthetic_handle() -> SharedImage {
    let (reader, _writer) = std::io::pipe().unwrap();
    SharedImage {
        handle: reader.into(),
        fallback: None,
        size: crate::Size::new(323, 225),
    }
}

#[test]
fn queued_handles_have_a_fixed_upper_bound_and_acks_only_release_their_own_prefix() {
    let mut exports = Exports::default();
    let index = |n| std::num::NonZeroU64::new(n).unwrap();
    for _ in 0..3 {
        assert!(exports.offer(synthetic_handle()).is_ok());
    }
    assert!(exports.offer(synthetic_handle()).is_err());
    assert!(!exports.acknowledge(index(4)));
    assert!(exports.acknowledge(index(2)));
    assert!(!exports.acknowledge(index(1)));
    assert!(!exports.acknowledge(index(2)));
    assert!(exports.offer(synthetic_handle()).is_ok());
    assert!(exports.offer(synthetic_handle()).is_ok());
    assert!(exports.offer(synthetic_handle()).is_err());
    assert!(exports.acknowledge(index(5)));
    assert!(!exports.acknowledge(index(5)));
}

#[test]
#[ignore = "child of transfers_real_surfaces_from_a_supervised_process"]
fn produce_test_textures() {
    use std::io::Write;
    if std::env::var("MELLOW_TEST_DIRECT3D_CHILD").as_deref() != Ok("1") {
        return;
    }
    let gpu = Device::new(None).unwrap();
    let mut output = std::io::stdout().lock();
    let mut exports = Exports::default();
    output.write_all(b"\ntextures-ready\n").unwrap();
    for format in [DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM] {
        let layout = D3D11_TEXTURE2D_DESC {
            Format: format,
            ..layout()
        };
        let source = upload(&gpu, &layout, &pattern(&layout));
        let channels = validate(&layout, layout.Width, layout.Height).unwrap();
        let size = crate::Size::new(layout.Width, layout.Height);
        let outgoing = gpu.export(&source, channels, size).unwrap();
        let offer = exports.offer(outgoing).ok().unwrap();
        let id = match channels {
            Channels::Bgra => crate::ViewId::MIN,
            Channels::Rgba => crate::ViewId::MAX,
        };
        crate::ProfileReply {
            id,
            packet: Some(crate::Packet::Direct3D(offer)),
        }
        .write(&mut output)
        .unwrap();
    }
    output.flush().unwrap();
    let crate::ProfileCommand::Received(through) =
        crate::ProfileCommand::read(&mut std::io::stdin().lock()).unwrap()
    else {
        panic!("Missing texture receipt.")
    };
    assert!(exports.acknowledge(through));
    assert_eq!(through.get(), 2);
}

#[test]
#[ignore = "requires keyed NT texture sharing on Windows"]
fn transfers_real_surfaces_from_a_supervised_process() {
    use std::{
        io::{BufRead, BufReader},
        process::{Command, Stdio},
    };
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "direct3d::tests::produce_test_textures",
            "--nocapture",
        ])
        .env("MELLOW_TEST_DIRECT3D_CHILD", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut importer = Imports::new(&child).unwrap();
    let mut stream = BufReader::new(child.stdout.take().unwrap());
    loop {
        let mut line = String::new();
        assert_ne!(stream.read_line(&mut line).unwrap(), 0);
        if line.trim() == "textures-ready" {
            break;
        }
    }
    let mut next = |id| {
        let reply = crate::ProfileReply::read(&mut stream).unwrap().unwrap();
        assert_eq!(reply.id, id);
        let Some(crate::Packet::Direct3D(frame)) = reply.packet else {
            panic!("Missing texture.")
        };
        frame
    };
    let one = next(crate::ViewId::MIN);
    let mut first = Vec::new();
    one.write(&mut first).unwrap();
    let two = next(crate::ViewId::MAX);
    let mut later = Vec::new();
    two.write(&mut later).unwrap();
    assert!(
        importer
            .receive(Offer::read(&mut later.as_slice()).unwrap())
            .is_err()
    );
    let a = importer.receive(one).unwrap();
    assert!(
        importer
            .receive(Offer::read(&mut first.as_slice()).unwrap())
            .is_err()
    );
    let b = importer.receive(two).unwrap();
    let index = importer.take_receipt().unwrap();
    assert_eq!(index.get(), 2);
    assert!(importer.take_receipt().is_none());
    crate::ProfileCommand::Received(index)
        .write(&mut child.stdin.take().unwrap())
        .unwrap();
    assert!(child.wait().unwrap().success());
    drop(importer);
    // The writer is gone, including every sender-side texture and handle.
    let mut original = pattern(&layout());
    assert!(a.readback().unwrap().pixels == original);
    for pixel in original.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    assert!(b.readback().unwrap().pixels == original);
}
