#!/bin/sh
set -eu
[ "$(id -u)" = 0 ] || { echo '请使用 sudo sh install.sh'; exit 1; }
cd "$(dirname "$0")"
apt-get update
apt-get install -y nodejs lvm2 thin-provisioning-tools util-linux openssl
node -e "if (+process.versions.node.split('.')[0] < 18) process.exit(1)" || { echo '需要 Node.js 18 或以上'; exit 1; }
modprobe dm-raid
modprobe dm-cache
install -d -m 0755 /opt/raidweb
install -m 0644 server.js index.html /opt/raidweb/
if [ ! -e /etc/raidweb.env ]; then
  umask 077
  secret=$(openssl rand -hex 32)
  printf 'RAID_TOKEN=%s\n' "$secret" > /etc/raidweb.env
fi
chmod 600 /etc/raidweb.env
install -m 0644 raidweb.service /etc/systemd/system/
systemctl daemon-reload
systemctl enable raidweb.service
systemctl restart raidweb.service
systemctl is-active --quiet raidweb.service
echo '控制台 http://127.0.0.1:8787/  查看密钥 sudo cat /etc/raidweb.env'
