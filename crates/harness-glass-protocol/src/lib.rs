//! Wayland 自定义协议 `z_glass_shell_v1` 服务端与客户端原生绑定
//!
//! 直接由 `crates/smithay-liquid-glass/protocol/glass_shell_v1.xml` 通过 `wayland-scanner` 生成，
//! 用于 Harness Console Wayland 客户端与 Vulkan 1.3 合成器之间的零帧差原子玻璃几何提交。

/// 将浮点 RGBA [0.0..1.0] 打包为协议约定的 `0xRRGGBBAA` `u32`
pub fn pack_rgba8(rgba: [f32; 4]) -> u32 {
    let r = (rgba[0].clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (rgba[1].clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (rgba[2].clamp(0.0, 1.0) * 255.0).round() as u32;
    let a = (rgba[3].clamp(0.0, 1.0) * 255.0).round() as u32;
    (r << 24) | (g << 16) | (b << 8) | a
}

/// 将协议约定的 `0xRRGGBBAA` `u32` 解包为线性/sRGB 浮点 RGBA [0.0..1.0]
pub fn unpack_rgba8(packed: u32) -> [f32; 4] {
    let r = ((packed >> 24) & 0xFF) as f32 / 255.0;
    let g = ((packed >> 16) & 0xFF) as f32 / 255.0;
    let b = ((packed >> 8) & 0xFF) as f32 / 255.0;
    let a = (packed & 0xFF) as f32 / 255.0;
    [r, g, b, a]
}

pub mod server {
    use wayland_server;
    use wayland_server::protocol::*;

    pub mod __interfaces {
        use wayland_server::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!(
            "../smithay-liquid-glass/protocol/glass_shell_v1.xml"
        );
    }
    use self::__interfaces::*;

    wayland_scanner::generate_server_code!(
        "../smithay-liquid-glass/protocol/glass_shell_v1.xml"
    );
}

pub mod client {
    use wayland_client;
    use wayland_client::protocol::*;

    pub mod __interfaces {
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!(
            "../smithay-liquid-glass/protocol/glass_shell_v1.xml"
        );
    }
    use self::__interfaces::*;

    wayland_scanner::generate_client_code!(
        "../smithay-liquid-glass/protocol/glass_shell_v1.xml"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgba8_pack_unpack_roundtrip() {
        let orig = [0.5, 0.25, 1.0, 0.2];
        let packed = pack_rgba8(orig);
        let unpacked = unpack_rgba8(packed);
        for i in 0..4 {
            assert!((orig[i] - unpacked[i]).abs() < 0.01);
        }
    }
}
