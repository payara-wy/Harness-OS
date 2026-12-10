//! 跨架构、多 GPU 安全隔离的持久化 `VkPipelineCache` 管理器。
//!
//! 解决真实显卡（AMD / Intel / NVIDIA / ARM Mali / Adreno / Apple Silicon）与软件驱动冷启动期间
//! SPIR-V → GPU ISA 编译卡顿（100–600ms → < 2ms），并在 Live ISO 只读根文件系统下优雅降级。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ash::vk;

const MAX_CACHE_READ_BYTES: usize = 64 * 1024 * 1024;
static TMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);

fn unique_tmp_cache_path(path: &Path) -> PathBuf {
    let seq = TMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    path.with_extension(format!("vkcache.tmp.{}.{seq}", std::process::id()))
}

/// 封装持久化 `VkPipelineCache`，所有 4 条 Vulkan 管线共享此实例。
pub struct VulkanPipelineCache {
    device: ash::Device,
    pub handle: vk::PipelineCache,
    path: Option<PathBuf>,
    pub loaded_bytes: usize,
}

impl VulkanPipelineCache {
    /// 创建或从磁盘加载持久化 `VkPipelineCache`。
    /// 若磁盘文件损坏或来自旧驱动版本，Vulkan 驱动会自动忽略并重新生成，绝不崩溃。
    ///
    /// # Safety
    /// 调用方必须确保 `device` 在整个 `VulkanPipelineCache` 生命周期内有效。
    pub unsafe fn load_or_create(
        device: ash::Device,
        path: Option<PathBuf>,
    ) -> Result<Self, vk::Result> {
        let initial_data: Vec<u8> = match path.as_ref() {
            Some(p) => match std::fs::metadata(p) {
                Ok(meta) if meta.len() > 0 && (meta.len() as usize) <= MAX_CACHE_READ_BYTES => {
                    std::fs::read(p).unwrap_or_default()
                }
                _ => Vec::new(),
            },
            None => Vec::new(),
        };
        let loaded_bytes = initial_data.len();

        let create_info = if initial_data.is_empty() {
            vk::PipelineCacheCreateInfo::default()
        } else {
            vk::PipelineCacheCreateInfo::default().initial_data(&initial_data)
        };
        let handle = device.create_pipeline_cache(&create_info, None)?;

        Ok(Self {
            device,
            handle,
            path,
            loaded_bytes,
        })
    }

    /// 原子化将最新管线缓存落盘（写入同目录唯一临时文件后 `rename`，防多线程/多进程竞争与掉电损坏；只读文件系统静默跳过）。
    pub fn save(&self) -> usize {
        let Some(ref path) = self.path else {
            return 0;
        };
        let Ok(bytes) = (unsafe { self.device.get_pipeline_cache_data(self.handle) }) else {
            return 0;
        };
        if bytes.is_empty() {
            return 0;
        }
        // 若内容大小与启动加载完全一致且已存在文件，跳过多余磁盘写操作
        if bytes.len() == self.loaded_bytes && path.exists() {
            return bytes.len();
        }
        if let Some(parent) = path.parent() {
            if std::fs::create_dir_all(parent).is_err() {
                return 0;
            }
        }
        let tmp = unique_tmp_cache_path(path);
        if std::fs::write(&tmp, &bytes).is_ok() {
            if std::fs::rename(&tmp, path).is_err() {
                let _ = std::fs::remove_file(&tmp);
                return 0;
            }
            return bytes.len();
        }
        let _ = std::fs::remove_file(&tmp);
        0
    }

    pub fn path(&self) -> Option<&PathBuf> {
        self.path.as_ref()
    }
}

impl Drop for VulkanPipelineCache {
    fn drop(&mut self) {
        let _ = self.save();
        unsafe {
            self.device.destroy_pipeline_cache(self.handle, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn pipeline_cache_tmp_paths_are_unique_across_concurrent_threads() {
        let base = PathBuf::from("/tmp/lg_test_pipeline.vkcache");
        let handles: Vec<_> = (0..16)
            .map(|_| {
                let b = base.clone();
                std::thread::spawn(move || {
                    (0..32)
                        .map(|_| unique_tmp_cache_path(&b))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let mut seen = HashSet::new();
        for h in handles {
            for p in h.join().expect("thread panicked") {
                assert!(seen.insert(p), "duplicate pipeline cache tmp path generated");
            }
        }
        assert_eq!(seen.len(), 16 * 32);
    }
}
