//! Debian 裸机直入（DRM/KMS + Vulkan DMA-BUF 零拷贝）能力探测与校验模块
//!
//! 对齐 `crates/smithay-liquid-glass/docs/REFERENCES.md` 所需的 Vulkan 设备/实例扩展：
//! - `VK_KHR_display` / `VK_EXT_acquire_drm_display`（无 X11/无桌面直通显示输出）
//! - `VK_EXT_image_drm_format_modifier`
//! - `VK_EXT_external_memory_dmabuf`
//! - `VK_KHR_external_memory_fd`
//! - Vulkan 1.3 Dynamic Rendering & Synchronization2

use std::collections::HashSet;
use std::ffi::CStr;

use ash::vk;

pub struct DrmReadinessReport {
    pub device_name: String,
    pub api_version: String,
    pub has_khr_display: bool,
    pub has_drm_format_modifier: bool,
    pub has_dmabuf_ext_memory: bool,
    pub has_external_memory_fd: bool,
    pub has_dynamic_rendering: bool,
}

pub fn probe_vulkan_drm_readiness() -> Result<Vec<DrmReadinessReport>, String> {
    unsafe {
        let entry = ash::Entry::load().map_err(|e| format!("无法加载 libvulkan.so.1: {e}"))?;
        let inst_exts: HashSet<String> = entry
            .enumerate_instance_extension_properties(None)
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter_map(|p| {
                CStr::from_ptr(p.extension_name.as_ptr())
                    .to_str()
                    .ok()
                    .map(String::from)
            })
            .collect();
        let has_khr_display = inst_exts.contains(ash::khr::display::NAME.to_str().unwrap());

        let app_name = c"Harness-OS-DRM-Probe";
        let app_info = vk::ApplicationInfo::default()
            .application_name(app_name)
            .api_version(vk::API_VERSION_1_3);
        let instance = entry
            .create_instance(&vk::InstanceCreateInfo::default().application_info(&app_info), None)
            .map_err(|e| e.to_string())?;

        let devices = instance
            .enumerate_physical_devices()
            .map_err(|e| e.to_string())?;
        let mut reports = Vec::new();
        for pd in devices {
            let props = instance.get_physical_device_properties(pd);
            let name = CStr::from_ptr(props.device_name.as_ptr())
                .to_string_lossy()
                .into_owned();
            let v = props.api_version;
            let api_version = format!(
                "{}.{}.{}",
                vk::api_version_major(v),
                vk::api_version_minor(v),
                vk::api_version_patch(v)
            );
            let dev_exts: HashSet<String> = instance
                .enumerate_device_extension_properties(pd)
                .map_err(|e| e.to_string())?
                .into_iter()
                .filter_map(|p| {
                    CStr::from_ptr(p.extension_name.as_ptr())
                        .to_str()
                        .ok()
                        .map(String::from)
                })
                .collect();

            let mut vk13 = vk::PhysicalDeviceVulkan13Features::default();
            let mut features2 = vk::PhysicalDeviceFeatures2::default().push_next(&mut vk13);
            instance.get_physical_device_features2(pd, &mut features2);

            reports.push(DrmReadinessReport {
                device_name: name,
                api_version,
                has_khr_display,
                has_drm_format_modifier: dev_exts
                    .contains(ash::ext::image_drm_format_modifier::NAME.to_str().unwrap()),
                has_dmabuf_ext_memory: dev_exts
                    .contains(ash::ext::external_memory_dma_buf::NAME.to_str().unwrap()),
                has_external_memory_fd: dev_exts
                    .contains(ash::khr::external_memory_fd::NAME.to_str().unwrap()),
                has_dynamic_rendering: vk13.dynamic_rendering == vk::TRUE,
            });
        }

        instance.destroy_instance(None);
        Ok(reports)
    }
}
