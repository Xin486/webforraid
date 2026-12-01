use anyhow::{ensure, Context, Result};
use flate2::read::GzDecoder;
use std::{ffi::CString, fs, io, os::unix::{fs::{DirBuilderExt, MetadataExt}, process::CommandExt}, path::Path, process::{Command, Stdio}};

const ROOT: &str = "/run/raidweb-runtime";
pub const DATA: &str = "/var/lib/raidweb";
const ARCHIVE: &[u8] = include_bytes!(env!("RAIDWEB_ARCHIVE"));

fn private_dir(path: &str) -> Result<()> {
    fs::DirBuilder::new().mode(0o700).recursive(true).create(path)?;
    let meta = fs::symlink_metadata(path)?;
    ensure!(meta.is_dir() && meta.uid() == 0 && meta.mode() & 0o077 == 0, "目录必须属于 root 且权限为 0700: {path}");
    Ok(())
}

fn mount(source: &str, target: &str, kind: &str, flags: libc::c_ulong) -> Result<()> {
    let (src, dst, ty) = (CString::new(source)?, CString::new(target)?, CString::new(kind)?);
    let rc = unsafe {libc::mount(src.as_ptr(), dst.as_ptr(), ty.as_ptr(), flags, std::ptr::null())};
    if rc != 0 {return Err(io::Error::last_os_error()).context(format!("mount {target}"))}
    Ok(())
}

pub fn setup() -> Result<()> {
    ensure!(unsafe {libc::geteuid()} == 0, "请以 root 启动");
    private_dir(DATA)?;
    private_dir(ROOT)?;
    if unsafe {libc::unshare(libc::CLONE_NEWNS)} != 0 {return Err(io::Error::last_os_error()).context("创建私有挂载命名空间")}
    mount("", "/", "", libc::MS_REC | libc::MS_PRIVATE)?;
    mount("tmpfs", ROOT, "tmpfs", libc::MS_NOSUID | libc::MS_NODEV)?;
    fs::set_permissions(ROOT, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    tar::Archive::new(GzDecoder::new(ARCHIVE)).unpack(ROOT)?;
    for path in ["/dev","/proc","/sys","/run","/lib/modules"] {
        if path == "/lib/modules" && !Path::new(path).exists() {continue}
        let target=format!("{ROOT}{path}");
        fs::create_dir_all(&target)?;
        mount(path,&target,"",libc::MS_BIND)?;
    }
    for name in ["backup","archive"] {
        let source=format!("{DATA}/{name}");
        private_dir(&source)?;
        let target=format!("{ROOT}/etc/lvm/{name}");
        fs::create_dir_all(&target)?;
        mount(&source,&target,"",libc::MS_BIND)?;
    }
    // Let LVM create device nodes on hosts without distribution LVM udev rules.
    fs::write(format!("{ROOT}/etc/lvm/lvmlocal.conf"), "activation { udev_sync=0 udev_rules=0 monitoring=0 }\n")?;
    Ok(())
}

pub fn run(program: &str, args: &[&str]) -> Result<String> {
    let root=CString::new(ROOT)?;
    let mut cmd=Command::new(program);
    cmd.args(args).env_clear().env("PATH","/usr/sbin:/usr/bin:/sbin:/bin").env("LC_ALL","C").stdin(Stdio::null());
    unsafe {cmd.pre_exec(move || {
        if libc::chroot(root.as_ptr()) != 0 || libc::chdir(b"/\0".as_ptr().cast()) != 0 {return Err(io::Error::last_os_error())}
        Ok(())
    });}
    let out=cmd.output().with_context(||format!("启动 {program}"))?;
    ensure!(out.status.success(), "{} {:?}: {}",program,args,String::from_utf8_lossy(&out.stderr).trim());
    Ok(String::from_utf8(out.stdout)?)
}
