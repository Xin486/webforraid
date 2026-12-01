mod runtime;
mod storage;
use anyhow::{ensure, Context, Result};
use serde_json::{json,Value};
use std::{fs,io::{Read,Write},os::unix::fs::OpenOptionsExt};
use subtle::ConstantTimeEq;
use tiny_http::{Header,Method,Request,Response,Server};

fn key()->Result<String>{
    if let Ok(value)=std::env::var("RAID_TOKEN"){ensure!(value.len()>=32,"RAID_TOKEN 太短");return Ok(value)}
    let path=format!("{}/token",runtime::DATA);
    if let Ok(value)=fs::read_to_string(&path){ensure!(value.trim().len()>=32,"密钥文件无效");return Ok(value.trim().into())}
    let mut bytes=[0u8;32];
    fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let value=bytes.iter().map(|b|format!("{b:02x}")).collect::<String>();
    let mut f=fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
    writeln!(f,"{value}")?;
    f.sync_all()?;
    Ok(value)
}
fn handle(req:&mut Request, auth:&str)->Result<(u16,&'static str,String)>{
    if req.method()==&Method::Get && req.url()=="/" {
        return Ok((200,"text/html; charset=utf-8",include_str!("../index.html").into()))
    }
    let credential=req.headers().iter().find(|h|h.field.equiv("Authorization")).map(|h|h.value.as_str()).unwrap_or("");
    let json_type="application/json; charset=utf-8";
    if !bool::from(credential.as_bytes().ct_eq(auth.as_bytes())) {return Ok((401,json_type,json!({"error":"管理密钥无效"}).to_string()))}
    let result:Value=match (req.method(),req.url()) {
        (&Method::Get,"/api/state")=>{
            let (raid,cache)=storage::targets()?;
            json!({"devices":storage::disks()?,"pools":storage::arrays()?,"busy":false,"raid":raid,"cache":cache})
        }
        (&Method::Post,"/api/change")=>{
            let mut data=Vec::new();
            req.as_reader().take(8193).read_to_end(&mut data)?;
            ensure!(data.len()<=8192,"请求过大");
            storage::change(serde_json::from_slice(&data)?)?;
            json!({"ok":true})
        }
        _=>return Ok((404,json_type,json!({"error":"未知操作"}).to_string()))
    };
    Ok((200,json_type,result.to_string()))
}
fn main()->Result<()>{
    match std::env::args().nth(1).as_deref() {
        Some("--version")=>{println!("raidweb {}",env!("CARGO_PKG_VERSION"));return Ok(())}
        Some("--check-bundle")=>{
            runtime::setup()?;
            for (program,args) in [("/usr/sbin/lvm",vec!["help"]),("/usr/sbin/wipefs",vec!["--version"]),("/usr/sbin/cache_check",vec!["-V"]),("/usr/sbin/dmsetup",vec!["--help"])]{runtime::run(program,&args)?;}
            println!("工具包通过自检");return Ok(())
        }
        None=>(), _=>anyhow::bail!("用法: raidweb [--version | --check-bundle]")
    }
    let listen = match std::env::var("RAID_LISTEN") {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => "127.0.0.1:8787".to_owned(),
        Err(e) => return Err(e).context("读取 RAID_LISTEN"),
    };
    let address: std::net::SocketAddr = listen.parse().context("RAID_LISTEN 需要 IP 地址和端口")?;
    ensure!(address.port() != 0, "监听端口必须大于零");
    let server = Server::http(address)
        .map_err(|e| anyhow::anyhow!("{e}"))
        .with_context(|| format!("绑定 {address}"))?;
    // Set up the mount namespace on the serving thread before executing any helpers.
    runtime::setup()?;
    let auth=format!("Bearer {}",key()?);
    for module in ["dm_raid","dm_cache","dm_cache_smq"] {let _=runtime::run("/usr/sbin/modprobe",&[module]);}
    if let Err(e)=storage::activate(){eprintln!("激活已有卷组: {e:#}");}
    println!("正在监听 {address}，密钥见 RAID_TOKEN 或 /var/lib/raidweb/token");
    for mut req in server.incoming_requests(){
        let (status,kind,body)=handle(&mut req,&auth).unwrap_or_else(|e|{
            eprintln!("{e:#}");(400,"application/json; charset=utf-8",json!({"error":format!("{e:#}")}).to_string())
        });
        let mut resp=Response::from_string(body).with_status_code(status);
        for (k,v) in [("Content-Type",kind),("Cache-Control","no-store"),("X-Frame-Options","DENY")]{resp.add_header(Header::from_bytes(k,v).unwrap());}
        let _=req.respond(resp);
    }
    Ok(())
}
