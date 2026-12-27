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
