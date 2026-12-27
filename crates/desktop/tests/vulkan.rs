//! Compile the same WGSL modules as WgpuRenderer. The GL-only adapter uses
//! a texture-backed shader variant and never passes through SPIR-V.
#![cfg(target_os = "linux")]

use anyhow::{Context as _, Result, ensure};
use naga::{back::spv, valid};
use std::process::Command;

const CORE: &str = include_str!("../../../vendor/gpui_renderer_wgpu/src/shaders.wgsl");
const STORAGE: &str = include_str!("../../../vendor/gpui_renderer_wgpu/src/shaders_storage.wgsl");
const SUBPIXEL: &str = include_str!("../../../vendor/gpui_renderer_wgpu/src/shaders_subpixel.wgsl");

fn module(dual: bool) -> Result<(naga::Module, valid::ModuleInfo)> {
    let source = if dual {
        format!("enable dual_source_blending;\n{CORE}{STORAGE}{SUBPIXEL}")
    } else {
        format!("{CORE}{STORAGE}")
    };
    let flags = if dual {
        valid::Capabilities::DUAL_SOURCE_BLENDING
    } else {
        valid::Capabilities::empty()
    };
    let module = naga::front::wgsl::parse_str(&source)
        .map_err(|error| anyhow::anyhow!(error.emit_to_string(&source)))?;
    let info = valid::Validator::new(valid::ValidationFlags::all(), flags).validate(&module)?;
    Ok((module, info))
}

#[test]
fn validate_storage_shaders() -> Result<()> {
    for dual in [false, true] {
        let (shader, _) = module(dual)?;
        ensure!(
            shader
                .entry_points
                .iter()
                .any(|ep| ep.name == "fs_poly_sprite")
        );
        ensure!(
            shader
                .entry_points
                .iter()
                .any(|ep| ep.name == "fs_subpixel_sprite")
                == dual
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires spirv-val from SPIRV-Tools"]
fn validate_vulkan_13() -> Result<()> {
    let folder = tempfile::tempdir()?;
    // The vulkan backend of wgpu-hal 31 emits SPIR-V 1.6 on 1.3 devices.
    let options = spv::Options {
        lang_version: (1, 6),
        flags: spv::WriterFlags::LABEL_VARYINGS | spv::WriterFlags::FORCE_POINT_SIZE,
        ..Default::default()
    };
    for dual in [false, true] {
        let (shader, info) = module(dual)?;
        for entry in &shader.entry_points {
            let pipeline = spv::PipelineOptions {
                shader_stage: entry.stage,
                entry_point: entry.name.clone(),
            };
            let words = spv::write_vec(&shader, &info, &options, Some(&pipeline))?;
            let file = folder.path().join("shader.spv");
            std::fs::write(
                &file,
                words
                    .into_iter()
                    .flat_map(u32::to_le_bytes)
                    .collect::<Vec<_>>(),
            )?;
            let run = Command::new("spirv-val")
                .args(["--relax-block-layout", "--target-env", "vulkan1.3"])
                .arg(&file)
                .output()
                .context("Could not run spirv-val.")?;
            ensure!(
                run.status.success(),
                "{} failed validation. {}",
                entry.name,
                String::from_utf8_lossy(&run.stderr)
            );
        }
    }
    Ok(())
}
