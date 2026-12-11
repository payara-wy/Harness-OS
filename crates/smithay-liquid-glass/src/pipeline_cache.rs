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

#[cfg(unix)]
fn read_trusted_cache_file(path: &Path) -> Vec<u8> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    let self_uid = unsafe { libc::geteuid() };
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return Vec::new();
    };
    if meta.file_type().is_symlink() || !meta.is_file() || meta.uid() != self_uid {
        return Vec::new();
    }
    if meta.len() == 0 || (meta.len() as usize) > MAX_CACHE_READ_BYTES {
        return Vec::new();
    }
    // 使用跨架构精确的 libc::O_NOFOLLOW 防止打开瞬间符号链接替换（兼容 x86_64/aarch64/arm/powerpc/mips/sparc/riscv）
    let Ok(file) = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
    else {
        return Vec::new();
    };
    let Ok(fmeta) = file.metadata() else {
        return Vec::new();
    };
    if !fmeta.is_file()
        || fmeta.uid() != self_uid
        || fmeta.len() == 0
        || (fmeta.len() as usize) > MAX_CACHE_READ_BYTES
    {
        return Vec::new();
    }
    let mut buf = Vec::with_capacity(fmeta.len() as usize);
    if file.take((MAX_CACHE_READ_BYTES + 1) as u64).read_to_end(&mut buf).is_err()
        || buf.len() > MAX_CACHE_READ_BYTES
    {
        return Vec::new();
    }
    buf
}

#[cfg(not(unix))]
fn read_trusted_cache_file(path: &Path) -> Vec<u8> {
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() && meta.len() > 0 && (meta.len() as usize) <= MAX_CACHE_READ_BYTES => {
            std::fs::read(path).unwrap_or_default()
        }
        _ => Vec::new(),
    }
}

impl VulkanPipelineCache {
    /// 创建或从磁盘加载持久化 `VkPipelineCache`。
    /// 仅加载当前 UID 拥有且非符号链接的常规缓存文件；若损坏或来自旧驱动版本，Vulkan 驱动会自动忽略并重建。
    ///
    /// # Safety
    /// 调用方必须确保 `device` 在整个 `VulkanPipelineCache` 生命周期内有效。
    pub unsafe fn load_or_create(
        device: ash::Device,
        path: Option<PathBuf>,
    ) -> Result<Self, vk::Result> {
        let initial_data: Vec<u8> = match path.as_ref() {
            Some(p) => read_trusted_cache_file(p),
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

    /// 原子化将最新管线缓存落盘：
    /// 1. 落盘前通过 FD 级 `O_DIRECTORY | O_NOFOLLOW` + `fstat` 复核父目录非符号链接且归属当前 UID；
    /// 2. 使用 `create_new(true)` + `0o600` 创建同目录唯一临时文件后 `rename`，杜绝符号链接覆盖与多线程竞争；
    /// 3. 只读文件系统或不受信目录静默跳过，绝不 Panic。
    pub fn save(&self) -> usize {
        use std::io::Write;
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
            if !parent.as_os_str().is_empty() {
                #[cfg(unix)]
                {
                    if let Ok(meta) = std::fs::symlink_metadata(parent) {
                        if meta.file_type().is_symlink() || !meta.is_dir() {
                            return 0;
                        }
                    }
                }
                if std::fs::create_dir_all(parent).is_err() {
                    return 0;
                }
                let tighten = parent.starts_with("/tmp") || parent.starts_with("/var/tmp");
                if crate::runtime_config::verify_and_tighten_private_dir(parent, tighten).is_err() {
                    return 0;
                }
            }
        }
        let tmp = unique_tmp_cache_path(path);
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let write_ok = opts
            .open(&tmp)
            .and_then(|mut f| f.write_all(&bytes))
            .is_ok();
        if write_ok {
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

    #[cfg(unix)]
    #[test]
    fn pipeline_cache_rejects_symlink_and_loads_regular_owned_file() {
        let dir = std::env::temp_dir().join(format!(
            "lg-pcache-sec-test-{}-{}",
            std::process::id(),
            TMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).expect("create test dir");
        let real = dir.join("real.vkcache");
        let link = dir.join("link.vkcache");
        std::fs::write(&real, b"TESTCACHEBYTES").expect("write real cache");
        std::os::unix::fs::symlink(&real, &link).expect("create symlink");

        assert_eq!(
            read_trusted_cache_file(&real),
            b"TESTCACHEBYTES",
            "regular owner-owned cache file must load"
        );
        assert!(
            read_trusted_cache_file(&link).is_empty(),
            "symlink cache path must be rejected against poisoning"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn fd_pinned_private_dir_verification_rejects_symlinks_and_tightens_mode() {
        use std::os::unix::fs::PermissionsExt;

        let base = std::env::temp_dir().join(format!(
            "lg-dir-pin-test-{}-{}",
            std::process::id(),
            TMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let real_dir = base.join("real");
        let link_dir = base.join("link");
        std::fs::create_dir_all(&real_dir).expect("mkdir real");
        std::fs::set_permissions(&real_dir, std::fs::Permissions::from_mode(0o755))
            .expect("set 0755");
        std::os::unix::fs::symlink(&real_dir, &link_dir).expect("symlink");

        assert!(
            crate::runtime_config::verify_and_tighten_private_dir(&link_dir, true).is_err(),
            "symlink directory must be rejected by O_NOFOLLOW"
        );
        assert!(
            crate::runtime_config::verify_and_tighten_private_dir(&real_dir, true).is_ok(),
            "owner-owned real directory must pass verification"
        );
        let mode = std::fs::metadata(&real_dir)
            .expect("stat real_dir")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700, "FD-pinned fchmod must tighten directory to 0700");
        let _ = std::fs::remove_dir_all(&base);
    }
}
