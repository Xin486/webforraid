# 盘栈 · Linux RAID 控制台

Rust 单文件程序，内置中文网页、LVM2、dmsetup、wipefs、缓存元数据工具及配套动态库。目标主机可离线运行。发行构建分别面向 x86_64 和 aarch64。

## 启动

在 [构建记录](https://github.com/Xin486/webforraid/actions/workflows/build.yml) 中打开成功的构建，根据 `uname -m` 下载对应 artifact，解压得到可执行文件和 SHA256SUMS。在解压目录执行：

```sh
sha256sum -c SHA256SUMS
chmod +x "raidweb-$(uname -m)"
sudo "./raidweb-$(uname -m)"
```

保持进程运行，在另一个终端用 `sudo cat /var/lib/raidweb/token` 查看首次生成的管理密钥。默认可在服务器上打开 http://127.0.0.1:8787/ 。

自 0.2.1 起支持局域网直连。前台运行时执行 `sudo env RAID_LISTEN=管理网卡IP:8787 "./raidweb-$(uname -m)"`，将占位符换成服务器管理网卡的实际 IP。systemd 部署可编辑 `/etc/raidweb.env`，添加或更新 `RAID_LISTEN=管理网卡IP:8787`，然后执行 `sudo systemctl restart raidweb`。同一管理网络内的电脑即可打开 `http://管理网卡IP:8787/`。HTTP 会明文传输管理密钥，请将端口访问限制在可信管理网络。

程序需要 root、Linux 挂载命名空间、可用的 device-mapper 及 /dev、/proc、/sys、/run。启动时会在私有 tmpfs 解包工具，再尝试加载宿主机内核的 dm-raid、dm-cache 和 dm-cache-smq 模块。内核及对应模块由宿主机提供。udev 的 /dev/disk/by-id 稳定标识用于核对写操作的目标。完整镜像随文件分发，启动时需要为解包预留数百 MiB 内存。

## 安装为系统服务

在项目目录使用随项目提供的 systemd 单元，把第一行的源路径替换为下载文件的位置：

```sh
sudo install -m 0755 "/path/to/raidweb-$(uname -m)" /usr/local/sbin/raidweb
sudo install -m 0644 raidweb.service /etc/systemd/system/raidweb.service
sudo systemctl daemon-reload
sudo systemctl enable raidweb
sudo systemctl restart raidweb
```

升级旧 Node.js 服务可使用同一组命令。新服务读取已有 /etc/raidweb.env，并继续管理带 raidweb 标签的 rw_* 卷组。升级前核对备份，等待同步和缓存操作完成。启动时程序尝试激活带该标签的卷组，错误写入服务日志。对依赖这些卷的自动挂载应配置启动顺序。

## 管理磁盘

控制台读取 sysfs，列出硬件磁盘、容量和占用状态，通过内置 wipefs 检查签名。未识别的裸数据可能没有签名，请按序列号核对磁盘并独占所选设备。

- RAID 1 使用两块盘，RAID 5 至少三块，RAID 6 至少四块，RAID 10 使用至少四块且为偶数的磁盘。可用容量按最小成员计算。
- 新的数据卷位于 `/dev/rw_<名称>/data`。文件系统、挂载及网络共享由管理员配置。
- SSD 缓存使用直写模式，缓存盘至少为 1 GiB。分离缓存后，SSD 仍属于卷组。
- 刷新周期为 15 秒。写操作按请求顺序执行，每次重新核对候选盘。多步 LVM 操作中断可能留下部分完成的卷组或缓存池，先检查日志及磁盘状态再恢复。LVM 元数据备份位于 /var/lib/raidweb/backup 和 archive。

## 从源码构建

在与目标架构一致的 Linux Docker 构建机上执行：

```sh
docker buildx build --output type=local,dest=dist .
./dist/raidweb --version
sudo ./dist/raidweb --check-bundle
```

构建阶段使用网络下载 Rust 依赖和 Debian 工具。目标机器只需最终二进制文件。首次部署请使用空白测试盘验证创建、缓存和重启激活。
