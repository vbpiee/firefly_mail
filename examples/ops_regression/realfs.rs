//! macOS 真实有限容量 U 盘模拟：用 `hdiutil` 创建 FAT32 / ExFAT 稀疏磁盘镜像并挂载，
//! 使 `available_space` / `statfs` / 目录 fsync / flock 都落在真实文件系统驱动上。

use anyhow::{bail, Context, Result};
use std::{path::{Path, PathBuf}, process::Command};

pub struct Image {
    pub image: PathBuf,
    pub mount: PathBuf,
}

fn run(cmd: &mut Command) -> Result<String> {
    let out = cmd.output().with_context(|| format!("执行 {:?}", cmd))?;
    if !out.status.success() {
        bail!("{:?} 失败: {}", cmd, String::from_utf8_lossy(&out.stderr));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

impl Image {
    pub fn create(dir: &Path, label: &str, mib: u64, fs: &str) -> Result<Self> {
        if !cfg!(target_os = "macos") {
            bail!("--realfs 目前仅支持 macOS hdiutil（Linux 可改用 losetup + mkfs.vfat/mkfs.exfat）");
        }
        let vol: String = format!("FF{}", label.to_uppercase().replace('-', ""))
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(11)
            .collect();
        let base = dir.join(format!("{label}.img"));
        let image = dir.join(format!("{label}.img.sparseimage"));
        let mount = dir.join(format!("mnt_{label}"));
        std::fs::create_dir_all(&mount)?;
        run(Command::new("hdiutil").args(["create", "-quiet", "-size", &format!("{mib}m"), "-fs", fs, "-volname", &vol, "-type", "SPARSE", "-layout", "MBRSPUD"]).arg(&base))?;
        run(Command::new("hdiutil").args(["attach", "-quiet", "-nobrowse", "-noautoopen", "-mountpoint"]).arg(&mount).arg(&image))?;
        Ok(Self { image, mount })
    }

    pub fn detach(&self) {
        let _ = Command::new("hdiutil").args(["detach", "-quiet", "-force"]).arg(&self.mount).output();
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        self.detach();
    }
}
