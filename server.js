'use strict';
const http = require('node:http');
const fs = require('node:fs');
const { execFile } = require('node:child_process');
const { promisify } = require('node:util');
const { timingSafeEqual } = require('node:crypto');
const exec = promisify(execFile);
const token = process.env.RAID_TOKEN;
if (!token || token.length < 32) throw Error('需要配置 RAID_TOKEN');
const env = { PATH: '/usr/sbin:/usr/bin:/sbin:/bin', LC_ALL: 'C', LVM_SUPPRESS_FD_WARNINGS: '1' };
async function run(cmd, args) {
  try { return (await exec(cmd, args, { env, maxBuffer: 4 * 1024 * 1024 })).stdout; }
  catch (e) { throw Error((e.stderr || e.message).trim().slice(-1200)); }
}
async function disks() {
  const fields = 'NAME,TYPE,SIZE,MODEL,SERIAL,WWN,ROTA,RO,RM,FSTYPE,PTTYPE,MOUNTPOINT';
  const rows = JSON.parse(await run('lsblk', ['-Jbp','-o',fields])).blockdevices;
  const ids = new Map();
  const directory = '/dev/disk/by-id';
  const names = fs.existsSync(directory) ? fs.readdirSync(directory) : [];
  for (const id of names.sort()) {
    if (!/^(ata-|wwn-|nvme-|scsi-|virtio-)[A-Za-z0-9._:+-]+$/.test(id)) continue;
    const path = '/dev/disk/by-id/' + id;
    try { ids.set(fs.realpathSync(path), path); } catch (e) { if (e.code !== 'ENOENT') throw e; }
  }
  return Promise.all(rows.filter(d => d.type === 'disk').map(async d => {
    const id = ids.get(d.name);
    let reason = '';
    if (!id) reason = '缺少稳定设备标识';
    else if (Number(d.rm) || Number(d.ro)) reason = '可移动或只读';
    else if (d.children?.length || d.fstype || d.pttype || d.mountpoint ||
      fs.readdirSync('/sys/class/block/' + d.name.split('/').pop() + '/holders').length) reason = '已有分区、签名或正在使用';
    else if (d.wwn && rows.filter(x => x.wwn === d.wwn).length > 1) reason = '多路径设备';
    else if ((await run('wipefs', ['--noheadings','--output','TYPE',id])).trim()) reason = '存在存储签名';
    return { id, name:d.name, size:Number(d.size), model:d.model?.trim(), serial:d.serial, ssd:Number(d.rota) === 0, reason };
  }));
}
async function arrays() {
  const fields = 'vg_name,lv_name,vg_tags,lv_size,segtype,raid_sync_action,copy_percent,lv_health_status,lv_attr';
  const data = JSON.parse(await run('lvs',['-a','--reportformat','json','--units','b','--nosuffix','-o',fields]));
  const rows = data.report[0].lv;
  return rows.filter(r => r.lv_name === 'data' && r.vg_tags.split(',').includes('raidweb') && /^rw_[a-z][a-z0-9_]{0,23}$/.test(r.vg_name)).map(r => {
    const origin = rows.find(x => x.vg_name === r.vg_name && x.lv_name.replace(/[\[\]]/g,'') === 'data_corig') || r;
    return { name:r.vg_name.slice(3), path:'/dev/'+r.vg_name+'/data', size:Number(r.lv_size), level:origin.segtype,
      cached:r.segtype === 'cache', action:origin.raid_sync_action, progress:origin.copy_percent,
      health:origin.lv_health_status || (origin.lv_attr[8] === 'p' ? 'partial' : '') };
  });
}
async function change(p) {
  if (typeof p.name !== 'string' || !/^[a-z][a-z0-9_]{0,23}$/.test(p.name) || p.confirm !== p.name) throw Error('阵列名称或确认文字有误');
  const vg = 'rw_'+p.name;
  const list = await arrays();
  const current = list.find(a => a.name === p.name);
  if (p.action === 'uncache' && current?.cached) {
    await run('lvconvert',['--uncache','--yes',vg+'/data']);
    return;
  }
  if (!Array.isArray(p.ids) || !p.ids.length || new Set(p.ids).size !== p.ids.length) throw Error('请选择不同的磁盘');
  const all = await disks();
  const selected = p.ids.map(id => all.find(d => d.id && d.id === id && !d.reason));
  if (selected.some(d => !d)) throw Error('设备状态已变化，请重新扫描');
  const n = selected.length;
  if (p.action === 'create') {
    const valid = {raid1:n === 2, raid5:n >= 3, raid6:n >= 4, raid10:n >= 4 && n%2 === 0};
    if (current || valid[p.level] !== true) throw Error('名称已存在或磁盘数量不符合 RAID 级别要求');
    const stripes = {raid5:n-1,raid6:n-2,raid10:n/2};
    const opts = p.level === 'raid1' ? ['-m','1'] : ['-i',String(stripes[p.level])];
    // Reserve extents for RAID metadata and alignment on every member.
    const extents = Math.floor(Math.min(...selected.map(d => d.size))/(4*1024*1024))-16;
    if (extents < 16) throw Error('成员盘容量过小');
    await run('vgcreate',['-s','4M','--addtag','raidweb',vg,...p.ids]);
    await run('lvcreate',['--type',p.level,...opts,'-l',String(extents*(stripes[p.level] || 1)),'-n','data',vg,...p.ids]);
  } else if (p.action === 'cache' && current && !current.cached && n === 1 && selected[0].ssd) {
    if (selected[0].size < 1024**3) throw Error('缓存盘至少需要 1 GiB');
    await run('vgextend',[vg,p.ids[0]]);
    await run('lvcreate',['--type','cache-pool','-l','90%PVS','-n','ssd_cache',vg,p.ids[0]]);
    await run('lvconvert',['--yes','--type','cache','--cachemode','writethrough','--cachepool',vg+'/ssd_cache',vg+'/data']);
  } else throw Error('当前阵列不支持此操作');
}
const page = fs.readFileSync(__dirname+'/index.html');
let busy = false;
http.createServer(async (req,res) => {
  res.setHeader('Cache-Control','no-store');
  res.setHeader('X-Frame-Options','DENY');
  const send = (code,data) => { res.writeHead(code,{'Content-Type':'application/json; charset=utf-8'}); res.end(JSON.stringify(data)); };
  try {
    if (req.url === '/' && req.method === 'GET') { res.writeHead(200,{'Content-Type':'text/html; charset=utf-8'}); return res.end(page); }
    const auth = Buffer.from(req.headers.authorization || '');
    const expected = Buffer.from('Bearer '+token);
    if (auth.length !== expected.length || !timingSafeEqual(auth,expected)) return send(401,{error:'管理密钥无效'});
    if (req.url === '/api/state' && req.method === 'GET') {
      const [devices,pools] = await Promise.all([disks(),arrays()]);
      return send(200,{devices,pools,busy});
    }
    if (req.url !== '/api/change' || req.method !== 'POST') return send(404,{error:'未知操作'});
    let body = '';
    for await (const chunk of req) { body += chunk; if (body.length > 8192) return send(413,{error:'请求过大'}); }
    if (busy) return send(409,{error:'其他存储操作正在执行'});
    busy = true;
    try { await change(JSON.parse(body)); } finally { busy = false; }
    send(200,{ok:true});
  } catch (e) { console.error(e.message); send(400,{error:e.message}); }
}).listen(8787,'127.0.0.1');
