use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let shaders = [
        "shaders/surface_overlay.vert",
        "shaders/surface_overlay.frag",
    ];
    for shader in &shaders {
        println!("cargo:rerun-if-changed={shader}");
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let spv_dir = out_dir.join("spv");
    std::fs::create_dir_all(&spv_dir).expect("create OUT_DIR/spv");

    let has_glslc = Command::new("glslc").arg("--version").output().is_ok();
    let has_glslang = !has_glslc
        && Command::new("glslangValidator")
            .arg("--version")
            .output()
            .is_ok();
    assert!(
        has_glslc || has_glslang,
        "glslc or glslangValidator is required to compile harness-compositor SPIR-V shaders"
    );

    for shader in &shaders {
        let src = Path::new(shader);
        let name = src.file_name().unwrap().to_string_lossy();
        let dst = spv_dir.join(format!("{name}.spv"));
        let status = if has_glslc {
            Command::new("glslc")
                .arg("--target-env=vulkan1.3")
                .arg("-O")
                .arg(src)
                .arg("-o")
                .arg(&dst)
                .status()
                .expect("execute glslc")
        } else {
            Command::new("glslangValidator")
                .arg("--target-env")
                .arg("vulkan1.3")
                .arg("-V")
                .arg(src)
                .arg("-o")
                .arg(&dst)
                .status()
                .expect("execute glslangValidator")
        };
        assert!(status.success(), "failed compiling {shader}");
    }
}
