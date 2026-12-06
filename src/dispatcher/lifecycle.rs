//! The dispatcher process: registry of running copies, start/stop, and the status window.
use super::*;

/// Make sure a dispatcher is running, starting one detached (own process group, logging to a
/// file) rather than opening another window or pane. `Some(pid)` = started now, `None` = was
/// already running. Used by the hub (so opencode alone is enough) and by `oc`.
/// Registry of running dispatchers: one file per pid in `<pidfile>.d/`, content = the version of
/// the binary. The pidfile alone cannot tell a stale old-version dispatcher from the current one,
/// and old ones used to survive upgrades (and fail on the new schema).
fn registry_dir() -> PathBuf {
    let mut p = paths::dispatcher_pid_path().into_os_string();
    p.push(".d");
    PathBuf::from(p)
}

const VERSION: &str = env!("CARGO_PKG_VERSION");

pub(super) fn register_self() {
    let dir = registry_dir();
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join(std::process::id().to_string()), VERSION);
}

pub(super) fn unregister_self() {
    let _ = std::fs::remove_file(registry_dir().join(std::process::id().to_string()));
}

/// Live registered dispatchers as (pid, version); entries of dead processes are removed.
pub fn registered() -> Vec<(u32, String)> {
    let Ok(rd) = std::fs::read_dir(registry_dir()) else {
        return vec![];
    };
    let mut out = vec![];
    for entry in rd.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        if pid_is_dispatcher(pid) {
            out.push((
                pid,
                std::fs::read_to_string(entry.path())
                    .unwrap_or_default()
                    .trim()
                    .to_string(),
            ));
        } else {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    out
}

/// "1.3.0" -> (1,3,0); anything unparsable sorts as the oldest.
fn version_key(v: &str) -> (u64, u64, u64) {
    let mut it = v.trim().split('.').map(|p| {
        p.split(['-', '+'])
            .next()
            .unwrap_or("")
            .parse::<u64>()
            .unwrap_or(0)
    });
    (
        it.next().unwrap_or(0),
        it.next().unwrap_or(0),
        it.next().unwrap_or(0),
    )
}

/// True when `v` is a known version older than `than` (unknown/empty counts as older: only
/// dispatchers from before the registry existed lack one).
pub(super) fn is_older(v: &str, than: &str) -> bool {
    v.trim().is_empty() || version_key(v) < version_key(than)
}

/// TERM `pid` and wait up to `wait_ms` for it to go away.
fn terminate(pid: u32, wait_ms: u64) -> bool {
    sys::kill_term(pid);
    let end = std::time::Instant::now() + Duration::from_millis(wait_ms);
    while sys::pid_alive(pid) {
        if std::time::Instant::now() > end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

fn terminate_all(pids: impl Iterator<Item = u32>) {
    pids.for_each(|p| {
        terminate(p, 3000);
    });
}

/// `oc stop`: end every dispatcher of this database (registered ones and the pidfile owner).
/// Returns how many were signalled.
pub fn stop_all() -> usize {
    mark_stopped();
    let mut pids: Vec<u32> = registered().into_iter().map(|(p, _)| p).collect();
    if let Some(p) = sys::dispatcher_pid(&paths::dispatcher_pid_path()) {
        if !pids.contains(&p) {
            pids.push(p);
        }
    }
    for p in &pids {
        terminate(*p, 3000);
    }
    let _ = std::fs::remove_file(paths::dispatcher_pid_path());
    pids.len()
}

/// Present after `oc stop` / `oc shutdown`: the hubs that opencode keeps running supervise the
/// dispatcher and would restart it within seconds, so they must leave it stopped.
fn stopped_marker() -> PathBuf {
    let mut p = paths::dispatcher_pid_path().into_os_string();
    p.push(".stopped");
    PathBuf::from(p)
}

pub fn mark_stopped() {
    let _ = std::fs::write(stopped_marker(), "");
}

/// The supervising hubs' version of `ensure_running`: never restarts a dispatcher that was
/// stopped on purpose. Starting opencode again (`oc`, `oc ensure`, a new hub) clears the marker.
pub fn ensure_running_supervised() -> Result<Option<u32>, String> {
    match stopped_marker().exists() {
        true => Ok(None),
        false => ensure_running(),
    }
}

pub fn ensure_running() -> Result<Option<u32>, String> {
    let _ = std::fs::remove_file(stopped_marker()); // an explicit start
    let pid_file = paths::dispatcher_pid_path();
    let regs = registered();
    let Some(pid) = sys::dispatcher_pid(&pid_file) else {
        return start_dispatcher();
    };
    let ver = regs
        .iter()
        .find(|(p, _)| *p == pid)
        .map(|(_, v)| v.as_str())
        .unwrap_or("");
    if !is_older(ver, VERSION) {
        // current (or newer than this binary: never replace it) -> keep it, end any duplicates
        terminate_all(regs.iter().map(|(p, _)| *p).filter(|p| *p != pid));
        return Ok(None);
    }
    log(&format!(
        "replacing dispatcher pid {pid} (version {}) with {VERSION}",
        ["unknown", ver][usize::from(!ver.is_empty())]
    ));
    terminate(pid, 3000);
    let _ = std::fs::remove_file(&pid_file);
    if ver.is_empty() {
        log(
            "an older dispatcher of this home from before the registry is not swept; find it with `ps` and `kill` its pid",
        );
    }
    start_dispatcher()
}

/// Nobody owns the pidfile: registered strays must not keep running next to the new one.
fn start_dispatcher() -> Result<Option<u32>, String> {
    terminate_all(registered().into_iter().map(|(p, _)| p));
    let exe = std::env::current_exe().map_err(e)?;
    // the `oc` name only knows `dispatch`; anything else would be handed to opencode as a folder
    let sub = if exe.file_name().is_some_and(|n| n == "oc") {
        "dispatch"
    } else {
        "dispatcher"
    };
    sys::spawn_detached(&exe, &[sub], &log_path())
        .map(Some)
        .map_err(e)
}

pub fn log_path() -> PathBuf {
    let mut log = paths::db_path().into_os_string();
    log.push(".dispatcher.log");
    PathBuf::from(log)
}

/// Inside tmux, keep a detached `a2a-status` window following the dispatcher live
/// (`oc watch`), so the A2A traffic is visible without taking over your pane.
pub fn ensure_status_window() -> Result<sys::Tab, String> {
    // Never from inside the status window itself: it would only spawn more of them.
    if std::env::var("A2A_STATUS_WINDOW").as_deref() == Ok("1") {
        return Ok(sys::Tab::AlreadyOpen);
    }
    let exe = std::env::current_exe().map_err(e)?;
    // Run through the `oc` symlink, current_exe is `oc` and the `oc` subcommand would be handed
    // to opencode (which fails, closes the window and gets it reopened forever).
    let watch = if exe.file_name().is_some_and(|n| n == "oc") {
        "watch"
    } else {
        "oc watch"
    };
    let cmd = format!(
        "A2A_STATUS_WINDOW=1 A2A_NO_DISPATCHER=1 {} {watch}",
        sys::sh(&exe.display().to_string())
    );
    sys::tmux_ensure_window("a2a-status", &cmd)
}

pub(super) enum Lock {
    Held,
    Other(i64),
}

/// Single instance per DB: `Held` when we own the pidfile, else the pid of the running one.
pub(super) fn acquire_lock(pid_file: &std::path::Path) -> R<Lock> {
    // The pid must already be inside the file when it appears: write a private temp file, then
    // hard-link it into place (atomic, fails if the pidfile exists). Creating the pidfile empty and
    // writing afterwards let a second dispatcher read an empty file, call it stale, delete it and
    // start too: two dispatchers, every task delivered twice.
    let me = std::process::id();
    let tmp = std::path::PathBuf::from(format!("{}.{me}.tmp", pid_file.display()));
    std::fs::write(&tmp, me.to_string()).map_err(e)?;
    let result = (|| {
        for attempt in 0..6 {
            match std::fs::hard_link(&tmp, pid_file) {
                Ok(()) => return Ok(Lock::Held),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    match std::fs::read_to_string(pid_file)
                        .ok()
                        .and_then(|t| t.trim().parse::<u32>().ok())
                    {
                        Some(pid) if pid != me && pid_is_dispatcher(pid) => {
                            return Ok(Lock::Other(pid as i64));
                        }
                        Some(_) => {
                            let _ = std::fs::remove_file(pid_file); // stale: its owner is gone
                        }
                        // empty or unreadable (older binary mid-write): give its owner a moment
                        None if attempt < 4 => std::thread::sleep(Duration::from_millis(100)),
                        None => {
                            let _ = std::fs::remove_file(pid_file);
                        }
                    }
                }
                Err(err) => return Err(e(err)),
            }
        }
        Ok(Lock::Other(-1))
    })();
    let _ = std::fs::remove_file(&tmp);
    result
}

pub fn pid_is_dispatcher(pid: u32) -> bool {
    if !sys::pid_alive(pid) {
        return false;
    }
    sys::pid_command(pid).is_none_or(|c| sys::is_dispatcher_command(&c))
}

pub(super) fn release_lock(pid_file: &std::path::Path) {
    unregister_self();
    let mine = std::fs::read_to_string(pid_file)
        .ok()
        .and_then(|t| t.trim().parse::<u32>().ok())
        == Some(std::process::id());
    if mine {
        let _ = std::fs::remove_file(pid_file);
    }
}

pub fn run() -> i32 {
    let mut cfg = Cfg::from_env();
    let mut migration_guard = if std::env::var_os("A2A_DB").is_none() {
        let home = paths::runtime_home();
        let lock = paths::migration_lock_path(&home);
        if let Some(parent) = lock.parent() {
            if let Err(err) = std::fs::create_dir_all(parent) {
                eprintln!("dispatcher: migration lock parent: {err}");
                return 1;
            }
        }
        let file = match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock)
        {
            Ok(file) => file,
            Err(err) => {
                eprintln!("dispatcher: migration lock unavailable: {err}");
                return 1;
            }
        };
        if let Err(err) = paths::ensure_private_file(&lock) {
            let _ = std::fs::remove_file(&lock);
            eprintln!("dispatcher: migration lock permissions: {err}");
            return 1;
        }
        if let Err(err) = paths::migrate_legacy_locked(&home, &paths::legacy_home()) {
            drop(file);
            let _ = std::fs::remove_file(&lock);
            eprintln!("dispatcher: legacy migration: {err}");
            return 1;
        }
        Some((file, lock))
    } else {
        None
    };
    // All dispatcher runtime paths are derived from the home whose migration lock we held.
    // A live legacy owner has already returned above, so startup can never mix homes.
    let owner = paths::resolve_runtime_home(&paths::runtime_home(), &paths::legacy_home());
    cfg.pid_file = paths::runtime_paths(&owner).pid;
    let pid_file = cfg.pid_file.clone();
    match acquire_lock(&pid_file) {
        Ok(Lock::Held) => {}
        Ok(Lock::Other(pid)) => {
            if let Some((file, lock)) = migration_guard.take() {
                drop(file);
                let _ = std::fs::remove_file(lock);
            }
            log(&format!(
                "another dispatcher is already running (pid {pid}, {}); exiting",
                pid_file.display()
            ));
            return 0;
        }
        Err(err) => {
            if let Some((file, lock)) = migration_guard.take() {
                drop(file);
                let _ = std::fs::remove_file(lock);
            }
            eprintln!("dispatcher: {err}");
            return 1;
        }
    }
    register_self();
    let pf = pid_file.clone();
    let migration_lock = migration_guard.as_ref().map(|(_, lock)| lock.clone());
    let _ = ctrlc::set_handler(move || {
        release_lock(&pf);
        if let Some(lock) = &migration_lock {
            let _ = std::fs::remove_file(lock);
        }
        std::process::exit(0);
    });
    let db_path = paths::db_path();
    let conn = match if migration_guard.is_some() {
        db::open_after_migration(&db_path)
    } else {
        db::open(&db_path)
    } {
        Ok(c) => c,
        Err(err) => {
            eprintln!("dispatcher: {err}");
            release_lock(&pid_file);
            if let Some((file, lock)) = migration_guard.take() {
                drop(file);
                let _ = std::fs::remove_file(lock);
            }
            return 1;
        }
    };
    // Persisted context routing may outlive environment overrides; keep both runtimes available so
    // retries never switch or fail merely because DISPATCH_BACKEND changed.
    let names: BTreeSet<&'static str> = backend::NAMES
        .into_iter()
        .chain(cfg.choice.used())
        .collect();
    let backends = backend::build(&names);
    let mut d = Dispatcher {
        conn,
        cfg,
        active: (None, HashSet::new()),
        backends,
        reopener: Box::new(reopen::OpencodeReopener),
        feed: Default::default(),
    };
    log(&format!(
        "dispatcher up: db={} poll={}ms maxHops={} lease={}s agents={}{}",
        db_path.display(),
        d.cfg.poll_ms,
        d.cfg.max_hops,
        d.cfg.lease_secs,
        d.cfg.agent_dir.display(),
        if d.cfg.dry { " DRY-RUN" } else { "" }
    ));
    if std::env::var("DISPATCH_NO_BASELINE").as_deref() != Ok("1") {
        if let Err(err) = d.baseline() {
            log(&format!("baseline failed: {err}"));
            release_lock(&pid_file);
            if let Some((file, lock)) = migration_guard.take() {
                drop(file);
                let _ = std::fs::remove_file(lock);
            }
            return 1;
        }
    }
    loop {
        if let Err(err) = d.tick() {
            log(&format!("tick error: {err}"));
        }
        std::thread::sleep(Duration::from_millis(d.cfg.poll_ms));
    }
}
