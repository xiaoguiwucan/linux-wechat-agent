//! Desktop policy shared with the upstream Selkies launcher. Only the five
//! validated values below may enter the launcher environment from disk.
use super::R;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Serialize, Deserialize, PartialEq, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub(super) struct Schedule {
    auto_login: bool,
    nightly_restart: bool,
    stop_time: String,
    start_time: String,
    delay_seconds: u8,
}
fn minutes(time: &str) -> R<i32> {
    match time.as_bytes() {
        [a, b, b':', c, d]
            if a.is_ascii_digit()
                && b.is_ascii_digit()
                && c.is_ascii_digit()
                && d.is_ascii_digit() =>
        {
            let hours = (a - b'0') * 10 + b - b'0';
            let mins = (c - b'0') * 10 + d - b'0';
            if hours < 24 && mins < 60 {
                return Ok(i32::from(hours) * 60 + i32::from(mins));
            }
        }
        _ => {}
    }
    Err("请使用 24 小时制 HH:MM 时间".into())
}
impl Schedule {
    pub(super) fn parse(v: &Value) -> R<Self> {
        let x: Self = serde_json::from_value(v.clone()).map_err(|_| "请提供完整的五项桌面设置")?;
        if !(1..=60).contains(&x.delay_seconds) {
            return Err("登录延迟应为 1 到 60 秒的整数".into());
        }
        let gap = (minutes(&x.start_time)? - minutes(&x.stop_time)?).rem_euclid(1440);
        if !(2..=720).contains(&gap) {
            return Err("停止与重新启动应间隔 2 分钟至 12 小时".into());
        }
        Ok(x)
    }
    fn near_restart(&self, now: i32) -> R<bool> {
        let stop = minutes(&self.stop_time)?;
        Ok((now - stop + 1).rem_euclid(1440)
            <= (minutes(&self.start_time)? - stop).rem_euclid(1440) + 2)
    }
    fn from_vars(vars: &HashMap<String, String>) -> R<Self> {
        let get =
            |key: &str, default: &str| vars.get(key).cloned().unwrap_or_else(|| default.to_owned());
        Self::parse(&serde_json::json!({
            "auto_login":get("ENABLE_WECHAT_AUTO_LOGIN","false")=="true",
            "nightly_restart":get("ENABLE_WECHAT_NIGHTLY_RESTART","false")=="true",
            "stop_time":get("WECHAT_NIGHTLY_STOP_TIME","23:30"),
            "start_time":get("WECHAT_NIGHTLY_START_TIME","01:30"),
            "delay_seconds":get("AUTO_LOGIN_DELAY","3").parse::<u8>().ok()
        }))
    }
    fn overrides(&self) -> [(&'static str, String); 5] {
        [
            ("ENABLE_WECHAT_AUTO_LOGIN", self.auto_login.to_string()),
            (
                "ENABLE_WECHAT_NIGHTLY_RESTART",
                self.nightly_restart.to_string(),
            ),
            ("WECHAT_NIGHTLY_STOP_TIME", self.stop_time.clone()),
            ("WECHAT_NIGHTLY_START_TIME", self.start_time.clone()),
            ("AUTO_LOGIN_DELAY", self.delay_seconds.to_string()),
        ]
    }
}

pub(super) fn check_image(file: &str, mime: &str) -> R<()> {
    let (stem, ext) = file.rsplit_once('.').ok_or("图片文件名无效")?;
    if !matches!(
        (ext, mime),
        ("png", "image/png") | ("jpg", "image/jpeg") | ("gif", "image/gif")
    ) {
        return Err("图片格式无效".into());
    }
    let id = uuid::Uuid::parse_str(stem).map_err(|_| "图片文件名无效")?;
    if stem != id.hyphenated().to_string() && stem != id.simple().to_string() {
        return Err("图片文件名无效".into());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use crate::native_admin::configuration::{load_json, stage};
    use chrono::Timelike;
    use serde_json::json;
    use std::{
        env, fs,
        os::fd::{AsRawFd, FromRawFd, OwnedFd},
        os::unix::{
            fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
            process::CommandExt,
        },
        path::Path,
        process::{Command, Stdio},
        thread::sleep,
        time::Duration,
    };
    const PROFILE: &str = "/config/.config/wechat-agent/desktop.json";
    const SCHED: &str = "/scripts/wechat/wechat-nightly-schedule.sh";
    const START: &str = "/scripts/wechat/wechat-start.sh";
    const SESSION: &[&str] = &[
        "DISPLAY",
        "XAUTHORITY",
        "DBUS_SESSION_BUS_ADDRESS",
        "XDG_RUNTIME_DIR",
        "XDG_CURRENT_DESKTOP",
        "XDG_SESSION_TYPE",
        "XDG_DATA_DIRS",
        "USER",
        "LOGNAME",
        "LANG",
        "LANGUAGE",
        "LC_ALL",
        "QT_IM_MODULE",
        "GTK_IM_MODULE",
        "XMODIFIERS",
        "QT_LINUX_ACCESSIBILITY_ALWAYS_ON",
        "AT_SPI_BUS_ADDRESS",
        "PULSE_SERVER",
        "QT_QPA_PLATFORM",
        "GDK_BACKEND",
        "WAYLAND_DISPLAY",
    ];
    fn uid() -> R<u32> {
        // SAFETY: geteuid has no pointer arguments or preconditions.
        let user = unsafe { libc::geteuid() };
        if user == 0 || env::var("PUID").is_ok_and(|x| x.parse::<u32>() != Ok(user)) {
            Err("请以微信桌面用户执行设置操作".into())
        } else {
            Ok(user)
        }
    }
    fn timezone() -> String {
        env::var("TZ").unwrap_or_else(|_| "Asia/Shanghai".into())
    }
    fn read() -> R<Schedule> {
        let p = Path::new(PROFILE);
        match p.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Schedule::from_vars(&env::vars().collect())
            }
            Ok(m) if m.is_file() && m.len() <= 4096 => Schedule::parse(&load_json(p)?),
            _ => Err("微信桌面配置文件无效".into()),
        }
    }
    fn argv(pid: i32, user: u32) -> Vec<String> {
        let dir = format!("/proc/{pid}");
        if !fs::metadata(&dir).is_ok_and(|m| m.uid() == user) {
            return vec![];
        }
        fs::read_to_string(format!("{dir}/cmdline"))
            .unwrap_or_default()
            .trim_end_matches('\0')
            .split('\0')
            .map(str::to_owned)
            .collect()
    }
    fn matches(pid: i32, user: u32, script: &str) -> bool {
        let args = argv(pid, user);
        matches!(args.as_slice(),[path] if path==script)
            || matches!(args.as_slice(),[sh,path] if matches!(sh.as_str(),"bash"|"/bin/bash"|"/usr/bin/bash")&&path==script)
    }
    fn find(script: &str, user: u32) -> R<Vec<i32>> {
        Ok(fs::read_dir("/proc")
            .map_err(|_| "无法读取计划状态")?
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.parse().ok())
            .filter(|&pid| matches(pid, user, script))
            .collect())
    }
    fn environment(pid: i32, user: u32, script: &str, keys: &[&str]) -> R<HashMap<String, String>> {
        if !matches(pid, user, script) {
            return Err("微信计划状态已变化".into());
        }
        let vars = fs::read(format!("/proc/{pid}/environ")).map_err(|_| "无法读取桌面会话")?;
        Ok(vars
            .split(|c| *c == 0)
            .filter_map(|v| {
                let (k, x) = std::str::from_utf8(v).ok()?.split_once('=')?;
                keys.contains(&k).then(|| (k.to_owned(), x.to_owned()))
            })
            .collect())
    }
    fn session(user: u32, schedules: &[i32]) -> R<HashMap<String, String>> {
        for (script, ids) in [(START, find(START, user)?), (SCHED, schedules.to_vec())] {
            for pid in ids {
                let mut env = environment(pid, user, script, SESSION)?;
                if env.get("DISPLAY").is_some_and(|s| !s.is_empty())
                    && env
                        .get("DBUS_SESSION_BUS_ADDRESS")
                        .is_some_and(|s| !s.is_empty())
                {
                    env.insert("HOME".into(), "/config".into());
                    env.insert("PATH".into(), "/usr/local/bin:/usr/bin:/bin".into());
                    env.insert("TZ".into(), timezone());
                    return Ok(env);
                }
            }
        }
        Err("无法确认微信桌面会话，原计划已保留".into())
    }
    fn current(user: u32, pids: &[i32]) -> R<Option<Schedule>> {
        match pids {
            [] => Ok(None),
            [pid] => {
                let keys = [
                    "ENABLE_WECHAT_AUTO_LOGIN",
                    "ENABLE_WECHAT_NIGHTLY_RESTART",
                    "WECHAT_NIGHTLY_STOP_TIME",
                    "WECHAT_NIGHTLY_START_TIME",
                    "AUTO_LOGIN_DELAY",
                ];
                Ok(Some(Schedule::from_vars(&environment(
                    *pid, user, SCHED, &keys,
                )?)?))
            }
            _ => Err("检测到重复的夜间计划，请检查桌面".into()),
        }
    }
    fn sleeper(pid: i32, user: u32) -> Option<i32> {
        fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).ok()?.split_whitespace()
            .filter_map(|x|x.parse().ok()).find(|&child|matches!(argv(child,user).as_slice(),[exe,n] if
                matches!(exe.as_str(),"sleep"|"/bin/sleep"|"/usr/bin/sleep")&&n.parse::<u64>().is_ok()))
    }
    fn pidfd(pid: i32) -> R<OwnedFd> {
        // SAFETY: pidfd_open takes a PID and zero flags. On success this is
        // a newly allocated descriptor, transferred directly to OwnedFd.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0u32) } as i32;
        if fd < 0 {
            return Err("内核不支持安全更换计划，未修改微信进程".into());
        }
        // SAFETY: the descriptor was successfully allocated above.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }
    fn signal(fd: &OwnedFd) -> R<()> {
        // SAFETY: only a pinned process is signalled, with null siginfo.
        let result = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                fd.as_raw_fd(),
                libc::SIGTERM,
                std::ptr::null::<libc::siginfo_t>(),
                0u32,
            )
        };
        if result < 0 && std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH) {
            return Err("计划调整失败".into());
        }
        Ok(())
    }
    fn stop(pid: i32, user: u32) -> R<()> {
        let waiter = sleeper(pid, user).ok_or("夜间计划正在执行，暂时无法更改")?;
        let a = pidfd(pid)?;
        let b = pidfd(waiter)?;
        if !matches(pid, user, SCHED) || sleeper(pid, user) != Some(waiter) {
            return Err("夜间计划状态已变化".into());
        }
        signal(&a)?;
        signal(&b)?;
        for _ in 0..25 {
            if !matches(pid, user, SCHED) {
                return Ok(());
            }
            sleep(Duration::from_millis(40));
        }
        Err("原计划仍在运行，未重复启动".into())
    }
    fn start(s: &Schedule, vars: &HashMap<String, String>, user: u32) -> R<()> {
        if !find(SCHED, user)?.is_empty() {
            return Err("已有计划，未重复启动".into());
        }
        let mut cmd = Command::new(SCHED);
        cmd.current_dir("/config")
            .env_clear()
            .envs(vars)
            .envs(s.overrides())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // SAFETY: setsid is async-signal-safe. The scheduler must outlive
        // the short-lived status/apply command.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() < 0 {
                    Err(std::io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
        let mut child = cmd.spawn().map_err(|_| "上游计划启动失败")?;
        for _ in 0..30 {
            if !matches!(child.try_wait(), Ok(None)) {
                break;
            }
            let pid = child.id() as i32;
            if matches(pid, user, SCHED) && sleeper(pid, user).is_some() {
                return Ok(());
            }
            sleep(Duration::from_millis(50));
        }
        Err("上游计划未进入等待状态".into())
    }
    fn status(user: u32) -> R<Value> {
        let settings = read()?;
        let live = current(user, &find(SCHED, user)?)?;
        if live.as_ref().is_some_and(|s| s != &settings) {
            return Err("夜间计划与已保存配置不一致".into());
        }
        let local = chrono::Local::now();
        let minute = (local.hour() * 60 + local.minute()) as i32;
        let maintenance = settings.nightly_restart && settings.near_restart(minute)?;
        Ok(
            json!({"ok":true,"running":live.is_some(),"settings":settings,"timezone":timezone(),
            "maintenance_window":maintenance}),
        )
    }
    fn apply(user: u32, new: Schedule) -> R<Value> {
        let path = Path::new(PROFILE);
        let dir = path.parent().unwrap();
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|_| "无法创建桌面设置目录")?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(dir.join(".policy.lock"))
            .map_err(|_| "无法锁定桌面设置")?;
        lock.lock().map_err(|_| "正在修改桌面设置")?;
        let existing = find(SCHED, user)?;
        let old = current(user, &existing)?;
        let next = new.nightly_restart.then_some(&new);
        let change = old.as_ref() != next;
        let vars = if change {
            let local = chrono::Local::now();
            let minute = (local.hour() * 60 + local.minute()) as i32;
            for s in [old.as_ref(), next].into_iter().flatten() {
                if s.near_restart(minute)? {
                    return Err("请在夜间维护时段之外修改计划".into());
                }
            }
            session(user, &existing)?
        } else {
            HashMap::new()
        };
        let tmp = stage(path, &json!(new))?;
        let mut stopped = false;
        let mut started = false;
        let done = (|| -> R<()> {
            if change {
                if let Some(pid) = existing.first() {
                    stop(*pid, user)?;
                    stopped = true;
                }
                if let Some(s) = next {
                    start(s, &vars, user)?;
                    started = true;
                }
            }
            fs::rename(&tmp, path).map_err(|_| "写入桌面设置失败")?;
            Ok(())
        })();
        if let Err(err) = done {
            let _ = fs::remove_file(&tmp);
            if started {
                if let [pid] = find(SCHED, user)?.as_slice() {
                    stop(*pid, user)?;
                }
            }
            if stopped && find(SCHED, user)?.is_empty() {
                if let Some(s) = old {
                    start(&s, &vars, user)?;
                }
            }
            return Err(err);
        }
        status(user)
    }
    fn launch(session: bool) -> R<Value> {
        let mut cmd = if session {
            uid()?;
            Command::new("/scripts/start.sh")
        } else if Path::new("/wechat-container-start").exists() {
            Command::new("/wechat-container-start")
        } else {
            let _ = Command::new("/init").exec();
            return Err("找不到上游桌面入口".into());
        };
        match read() {
            Ok(s) => {
                cmd.envs(s.overrides());
            }
            Err(_) => {
                cmd.env("ENABLE_WECHAT_AUTO_LOGIN", "false")
                    .env("ENABLE_WECHAT_NIGHTLY_RESTART", "false");
            }
        }
        let _ = cmd.exec();
        Err("上游微信桌面启动失败".into())
    }
    fn clipboard(user: u32, file: &str, mime: &str) -> R<Value> {
        use std::io::{Read, Seek};
        check_image(file, mime)?;
        let vars = session(user, &find(SCHED, user)?)?;
        let path = Path::new("/runtime/wechat-decrypt/outgoing-reports").join(file);
        let mut img = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .map_err(|_| "找不到待粘贴图片，请检查挂载权限")?;
        let m = img.metadata().map_err(|_| "读取图片属性失败")?;
        if !m.is_file() || m.len() > 32 * 1024 * 1024 || m.len() < 8 {
            return Err("图片文件类型或大小无效".into());
        }
        let mut head = [0; 8];
        img.read_exact(&mut head)
            .and_then(|_| img.rewind())
            .map_err(|_| "读取图片失败")?;
        let valid = match mime {
            "image/png" => &head == b"\x89PNG\r\n\x1a\n",
            "image/jpeg" => head.starts_with(b"\xff\xd8\xff"),
            "image/gif" => matches!(&head[..6], b"GIF87a" | b"GIF89a"),
            _ => false,
        };
        if !valid {
            return Err("图片内容与指定格式不一致".into());
        }
        // Use the already verified file descriptor, never reopen the path.
        let status = Command::new("/usr/bin/xclip")
            .env_clear()
            .envs(vars)
            .args([
                "-selection",
                "clipboard",
                "-target",
                mime,
                "-loops",
                "8",
                "-i",
            ])
            .stdin(Stdio::from(img))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|_| "无法启动桌面剪贴板")?;
        if !status.success() {
            return Err("桌面剪贴板写入失败".into());
        }
        Ok(json!({"ok":true}))
    }
    pub(super) fn run(args: &[String]) -> R<Value> {
        match args {
            [op] if op == "launch" || op == "session" => launch(op == "session"),
            [op] if op == "status" => status(uid()?),
            [op, file, mime] if op == "image-clipboard" => clipboard(uid()?, file, mime),
            [op, val] if op == "apply" && val.len() <= 4096 => apply(
                uid()?,
                Schedule::parse(&serde_json::from_str(val).map_err(|_| "无效的桌面设置")?)?,
            ),
            _ => Err("无效的桌面计划命令".into()),
        }
    }
}

pub(crate) fn desktop_cli() -> bool {
    if std::env::args().nth(1).as_deref() != Some("desktop-policy") {
        return false;
    }
    #[cfg(target_os = "linux")]
    let result = linux::run(&std::env::args().skip(2).collect::<Vec<_>>());
    #[cfg(not(target_os = "linux"))]
    let result: R<Value> = Err("请在 Linux 微信容器中运行".into());
    match result {
        Ok(v) => println!("{v}"),
        Err(e) => {
            println!("{}", serde_json::json!({"ok":false,"error":e}));
            std::process::exit(1);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn schedule_midnight_boundaries_and_upstream_environ_roundtrip() {
        let mut v = serde_json::json!({"auto_login":true,"nightly_restart":true,"delay_seconds":3,"stop_time":"23:58","start_time":"00:04"});
        let s = Schedule::parse(&v).unwrap();
        assert!(
            s.near_restart(1437).unwrap()
                && s.near_restart(0).unwrap()
                && s.near_restart(5).unwrap()
        );
        assert!(!s.near_restart(6).unwrap() && !s.near_restart(1436).unwrap());
        let vars = s
            .overrides()
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect();
        assert_eq!(Schedule::from_vars(&vars).unwrap(), s);
        for t in ["23:59", "23:58", "12:00", "99:99", "24:00", "01:60", "1:59"] {
            v["start_time"] = serde_json::json!(t);
            assert!(Schedule::parse(&v).is_err());
        }
        v["start_time"] = serde_json::json!("00:05");
        v["PATH"] = serde_json::json!("bad");
        assert!(Schedule::parse(&v).is_err());
    }
}
