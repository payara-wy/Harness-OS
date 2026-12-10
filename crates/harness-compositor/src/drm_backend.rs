//! Debian 裸机直入（DRM/KMS + Vulkan DMA-BUF 零拷贝）能力探测与校验模块
//!
//! 定位说明：本模块负责在运行期探测宿主机 Vulkan 物理设备与 DRM/DMA-BUF 扩展就绪状态（供 `--drm-probe`
//! 及 `GlassRuntimeConfig` 自动决策使用）；真实裸机 KMS 原子扫描输出由宿主机合成器框架（如 Smithay DRM 后端）承载。
//!
//! 对齐 `crates/smithay-liquid-glass/docs/REFERENCES.md` 所需的 Vulkan 设备/实例扩展：
//! - `VK_KHR_display` / `VK_EXT_acquire_drm_display`（无 X11/无桌面直通显示输出）
//! - `VK_EXT_image_drm_format_modifier`
//! - `VK_EXT_external_memory_dma_buf`
//! - `VK_KHR_external_memory_fd`
//! - Vulkan 1.3 Dynamic Rendering & Synchronization2

use std::collections::HashSet;
use std::ffi::CStr;

use ash::vk;

struct InstanceGuard {
    instance: ash::Instance,
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        unsafe {
            self.instance.destroy_instance(None);
        }
    }
}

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
        let has_khr_display = inst_exts.contains(ash::khr::display::NAME.to_str().unwrap_or_default());

        let app_name = c"Harness-OS-DRM-Probe";
        let app_info = vk::ApplicationInfo::default()
            .application_name(app_name)
            .api_version(vk::API_VERSION_1_3);
        let instance = entry
            .create_instance(&vk::InstanceCreateInfo::default().application_info(&app_info), None)
            .map_err(|e| e.to_string())?;
        // RAII 守卫：任意 `?` 提前返回路径均确保安全销毁 VkInstance，杜绝句柄泄漏
        let guard = InstanceGuard { instance };

        let devices = guard
            .instance
            .enumerate_physical_devices()
            .map_err(|e| e.to_string())?;
        let mut reports = Vec::new();
        for pd in devices {
            let props = guard.instance.get_physical_device_properties(pd);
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
            let dev_exts: HashSet<String> = guard
                .instance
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

            // 按 Vulkan 规范：仅当物理设备支持 Vulkan 1.1+ 才调用 vkGetPhysicalDeviceFeatures2，
            // 且仅在 Vulkan 1.3+ 设备上挂载 PhysicalDeviceVulkan13Features（或检查 KHR_dynamic_rendering 扩展）
            let has_dynamic_rendering = if v >= vk::API_VERSION_1_3 {
                let mut vk13 = vk::PhysicalDeviceVulkan13Features::default();
                let mut features2 = vk::PhysicalDeviceFeatures2::default().push_next(&mut vk13);
                guard.instance.get_physical_device_features2(pd, &mut features2);
                vk13.dynamic_rendering == vk::TRUE
            } else if v >= vk::API_VERSION_1_1
                && dev_exts.contains(ash::khr::dynamic_rendering::NAME.to_str().unwrap_or_default())
            {
                let mut dr = vk::PhysicalDeviceDynamicRenderingFeatures::default();
                let mut features2 = vk::PhysicalDeviceFeatures2::default().push_next(&mut dr);
                guard.instance.get_physical_device_features2(pd, &mut features2);
                dr.dynamic_rendering == vk::TRUE
            } else {
                false
            };

            reports.push(DrmReadinessReport {
                device_name: name,
                api_version,
                has_khr_display,
                has_drm_format_modifier: dev_exts.contains(
                    ash::ext::image_drm_format_modifier::NAME
                        .to_str()
                        .unwrap_or_default(),
                ),
                has_dmabuf_ext_memory: dev_exts.contains(
                    ash::ext::external_memory_dma_buf::NAME
                        .to_str()
                        .unwrap_or_default(),
                ),
                has_external_memory_fd: dev_exts.contains(
                    ash::khr::external_memory_fd::NAME
                        .to_str()
                        .unwrap_or_default(),
                ),
                has_dynamic_rendering,
            });
        }

        drop(guard);
        Ok(reports)
    }
}
