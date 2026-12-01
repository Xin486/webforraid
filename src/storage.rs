use crate::runtime::run;
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::{BTreeMap, HashSet}, fs, path::Path};

#[derive(Serialize)]
pub struct Disk {
    id: String, name: String, size: u64, model: String, serial: String, ssd: bool, reason: String,
    #[serde(skip)] wwn: String,
}
fn attr(path: &Path, key: &str) -> String {
    fs::read_to_string(path.join(key)).unwrap_or_default().trim().to_owned()
}
pub fn disks() -> Result<Vec<Disk>> {
    let mut ids = BTreeMap::new();
    if let Ok(entries) = fs::read_dir("/dev/disk/by-id") {
        let mut paths = entries.collect::<std::io::Result<Vec<_>>>()?;
        paths.sort_by_key(|e|e.file_name());
        for entry in paths {
            let name=entry.file_name();
            if ["ata-","nvme-","virtio-","scsi-","wwn-"].iter().any(|p|name.to_string_lossy().starts_with(p)) {
                if let Ok(target)=fs::canonicalize(entry.path()) {ids.insert(target,entry.path());}
            }
        }
    }
    let mut result=Vec::new();
    for entry in fs::read_dir("/sys/class/block")? {
        let path=entry?.path();
        if path.join("partition").exists() || !path.join("device").exists() {continue}
        let kernel=path.file_name().context("设备名缺失")?.to_string_lossy();
        let dev=format!("/dev/{kernel}");
        let id=ids.get(Path::new(&dev)).map(|s|s.display().to_string()).unwrap_or_default();
        let partitions=fs::read_dir(&path)?.collect::<std::io::Result<Vec<_>>>()?.iter().any(|e|e.path().join("partition").exists());
        let size=attr(&path,"size").parse::<u64>()?.checked_mul(512).context("容量溢出")?;
        let reason=if id.is_empty() {"缺少稳定设备标识"}
            else if attr(&path,"ro")!="0" || attr(&path,"removable")!="0" {"只读或可移动设备"}
            else if partitions || fs::read_dir(path.join("holders"))?.next().is_some() {"已有分区或正在使用"}
            else if !run("/usr/sbin/wipefs",&["--noheadings","--output","TYPE",&id])?.trim().is_empty() {"存在存储签名"}
            else {""};
        let mut wwn=attr(&path,"wwid");
        if wwn.is_empty(){wwn=attr(&path,"device/wwid")}
        result.push(Disk{id,name:dev,size,model:attr(&path,"device/model"),serial:attr(&path,"device/serial"),ssd:attr(&path,"queue/rotational")=="0",reason:reason.into(),wwn});
    }
    let mut seen=HashSet::new();
    let mut duplicates=HashSet::new();
    for d in &result {if !d.wwn.is_empty() && !seen.insert(d.wwn.clone()) {duplicates.insert(d.wwn.clone());}}
    for d in &mut result {if duplicates.contains(&d.wwn){d.reason="多路径设备".into();}}
    result.sort_by(|a,b|a.name.cmp(&b.name));
    Ok(result)
}
fn lvm(args:&[&str])->Result<String>{run("/usr/sbin/lvm",args)}
fn valid_name(s:&str)->bool {
    !s.is_empty() && s.len()<=24 && s.as_bytes()[0].is_ascii_lowercase() && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b==b'_')
}
pub fn arrays()->Result<Vec<Value>>{
    let raw=lvm(&["lvs","-a","--reportformat","json","--units","b","--nosuffix","-o","vg_name,lv_name,vg_tags,lv_size,segtype,raid_sync_action,copy_percent,lv_health_status,lv_attr"])?;
    let data:Value=serde_json::from_str(&raw)?;
    let rows=data["report"][0]["lv"].as_array().context("无效的 LVM 报告")?;
    let mut pools=Vec::new();
    for row in rows {
        let vg=row["vg_name"].as_str().unwrap_or("");
        let Some(name)=vg.strip_prefix("rw_") else {continue};
        if !valid_name(name) || row["lv_name"]!="data" || !row["vg_tags"].as_str().unwrap_or("").split(',').any(|t|t=="raidweb"){continue}
        let origin=rows.iter().find(|r|r["vg_name"]==vg && matches!(r["lv_name"].as_str(),Some("[data_corig]"|"data_corig"))).unwrap_or(row);
        let size=row["lv_size"].as_str().context("缺少卷容量")?.parse::<f64>()?;
        pools.push(json!({"name":name,"path":format!("/dev/{vg}/data"),"level":origin["segtype"],"size":size,"cached":row["segtype"]=="cache","action":origin["raid_sync_action"],"progress":origin["copy_percent"],"health":origin["lv_health_status"]}));
    }
    Ok(pools)
}
pub fn activate()->Result<()> {
    lvm(&["vgchange","-ay","@raidweb"])?;
    Ok(())
}
#[derive(Deserialize)]
pub struct Change {action:String, name:String, confirm:String, level:String, ids:Vec<String>}
fn stripes(level:&str,n:usize)->Result<usize>{
    match level {
        "raid1" if n==2=>Ok(1), "raid5" if n>=3=>Ok(n-1),
        "raid6" if n>=4=>Ok(n-2), "raid10" if n>=4 && n%2==0=>Ok(n/2),
        _=>bail!("磁盘数量不符合 RAID 级别要求")
    }
}
pub fn targets()->Result<(bool,bool)> {
    let list=run("/usr/sbin/dmsetup",&["targets"])?;
    let has=|name|list.lines().any(|line|line.split_whitespace().next()==Some(name));
    Ok((has("raid"),has("cache")))
}
pub fn change(p:Change)->Result<()>{
    ensure!(valid_name(&p.name) && p.name==p.confirm,"名称或确认文字有误");
    let vg=format!("rw_{}",p.name);
    let data=format!("{vg}/data");
    let pools=arrays()?;
    let current=pools.iter().find(|a|a["name"]==p.name);
    if p.action=="uncache" {
        ensure!(current.is_some_and(|a|a["cached"]==true),"阵列没有缓存");
        lvm(&["lvconvert","--uncache","--yes",&data])?;
        return Ok(())
    }
    let (raid,cache)=targets()?;
    let devices=disks()?;
    let ids:Vec<&str>=p.ids.iter().map(String::as_str).collect();
    let n=ids.len();
    ensure!(n>0 && ids.iter().collect::<HashSet<_>>().len()==n,"请选择不同的空闲磁盘");
    let selected=ids.iter().map(|id|devices.iter().find(|d|!d.id.is_empty() && d.id==*id && d.reason.is_empty()).context("磁盘状态已变化")).collect::<Result<Vec<_>>>()?;
    if p.action=="create" {
        ensure!(raid && current.is_none(),"RAID 不可用或名称已存在");
        let width=stripes(&p.level,n)?;
        let per_disk=selected.iter().map(|d|d.size/(4<<20)).min().unwrap();
        ensure!(per_disk>=32,"成员盘过小");
        let extents=((per_disk-16)*width as u64).to_string();
        let width_arg=width.to_string();
        let mut create=vec!["vgcreate","-s","4M","--addtag","raidweb",&vg];
        create.extend(&ids);
        lvm(&create)?;
        let (flag,count)=if p.level=="raid1"{("-m","1")}else{("-i",width_arg.as_str())};
        let mut lv=vec!["lvcreate","--type",&p.level,flag,count,"-l",&extents,"-n","data",&vg];
        lv.extend(&ids);
        lvm(&lv)?;
    } else if p.action=="cache" {
        ensure!(cache && current.is_some_and(|a|a["cached"]==false) && n==1 && selected[0].ssd && selected[0].size>=1<<30,"需要未缓存的阵列和至少 1 GiB 的空闲 SSD");
        lvm(&["vgextend",&vg,ids[0]])?;
        lvm(&["lvcreate","--type","cache-pool","-l","90%PVS","-n","ssd_cache",&vg,ids[0]])?;
        lvm(&["lvconvert","--yes","--type","cache","--cachemode","writethrough","--cachepool",&format!("{vg}/ssd_cache"),&data])?;
    } else {bail!("未知操作")}
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn layout(){assert_eq!(stripes("raid10",6).unwrap(),3);assert!(stripes("raid10",5).is_err());assert!(stripes("raid1",3).is_err());}
    #[test] fn names(){assert!(valid_name("disk_1"));assert!(!valid_name("../data"));assert!(!valid_name(""));}
}
