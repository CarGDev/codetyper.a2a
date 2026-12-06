//! Checks of the hub database and the dispatcher. The database is opened read-only and only counts, ages and ids are
//! reported, so no task text can reach the output. Every query is a constant string with bound parameters.
use super::{Check, Env, Status};
use crate::hub::{db, lease_ops, migrations::SCHEMA_VERSION};
use rusqlite::{Connection, OpenFlags, params};

/// A lease expired for longer than this many leases is a task nobody is working on any more.
const DEAD_LEASE_FACTOR: u64 = 2;
/// Accepted `DISPATCH_LEASE_SECS` range, in seconds; outside it the lease is too short to renew or too slow to notice.
const LEASE_RANGE_SECS: std::ops::RangeInclusive<u64> = 30..=600;
/// A nudge waiting longer than this (seconds) means the dispatcher is not delivering.
const STALE_PENDING_SECS: i64 = 300;
/// A task waiting on dependencies longer than this (seconds) deserves a look.
const LONG_BLOCKED_SECS: i64 = 86_400;
/// A task that spent this many deliveries is dead-lettered (the dispatcher's budget).
const DELIVERY_BUDGET: i64 = 3;

pub fn all(env: &Env) -> Vec<Check> {
    let (schema, conn) = schema(env);
    let db_checks = |check: fn(&Connection, &Env) -> Check, id, name| match &conn {
        Some(conn) => check(conn, env),
        None => Check::new(
            id,
            name,
            Status::Warn,
            "skipped: the hub database is not usable",
        ),
    };
    vec![
        schema,
        backup(env),
        dispatcher(env),
        db_checks(sessions, "sessions", "Sessions"),
        db_checks(hop_cap, "hop-cap", "Hop cap"),
        db_checks(leases, "leases", "Task leases"),
        db_checks(nudges, "nudges", "Nudges and dead letters"),
        db_checks(blocked, "blocked", "Blocked tasks"),
        lease_config(env),
    ]
}

/// Open read-only and check the schema version; no connection is returned for a file that is not ours to read.
fn schema(env: &Env) -> (Check, Option<Connection>) {
    const ID: &str = "hub-schema";
    const NAME: &str = "Hub database";
    if !env.db.is_file() {
        let fail = Check::new(
            ID,
            NAME,
            Status::Fail,
            "no hub database yet (run init or start the hub)",
        );
        return (fail, None);
    }
    let opened =
        Connection::open_with_flags(&env.db, OpenFlags::SQLITE_OPEN_READ_ONLY).and_then(|c| {
            c.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
                .map(|v| (c, v))
        });
    match opened {
        Ok((conn, v)) if v == SCHEMA_VERSION => {
            let pass = Check::new(ID, NAME, Status::Pass, format!("schema v{v}"));
            (pass, Some(conn))
        }
        Ok((_, v)) => {
            let why = format!(
                "schema v{v}, this build expects v{SCHEMA_VERSION} (any hub start migrates it)"
            );
            (Check::new(ID, NAME, Status::Fail, why), None)
        }
        Err(_) => (
            Check::new(
                ID,
                NAME,
                Status::Fail,
                "the database cannot be opened read-only",
            ),
            None,
        ),
    }
}

fn backup(env: &Env) -> Check {
    const ID: &str = "hub-backup";
    const NAME: &str = "Migration backup";
    let prefix = format!(
        "{}.bak-v",
        env.db
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default()
    );
    let found = env
        .db
        .parent()
        .and_then(|dir| std::fs::read_dir(dir).ok())
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| e.file_name().to_string_lossy().starts_with(&prefix));
    if found {
        Check::new(
            ID,
            NAME,
            Status::Pass,
            "a .bak-v backup sits next to the database",
        )
    } else {
        Check::new(
            ID,
            NAME,
            Status::Warn,
            "no .bak-v backup (expected only after an upgrade)",
        )
    }
}

/// Read the pid file the way the dispatcher does (`pid_is_dispatcher`), without taking, clearing or signalling it.
fn dispatcher(env: &Env) -> Check {
    const ID: &str = "dispatcher";
    const NAME: &str = "Dispatcher";
    let Ok(text) = std::fs::read_to_string(&env.pid_file) else {
        return Check::new(
            ID,
            NAME,
            Status::Warn,
            "not running (no lock file); oc starts it",
        );
    };
    let Ok(pid) = text.trim().parse::<u32>() else {
        return Check::new(ID, NAME, Status::Fail, "the lock file holds no pid (stale)");
    };
    if crate::dispatcher::dispatcher::pid_is_dispatcher(pid) {
        Check::new(ID, NAME, Status::Pass, format!("running, pid {pid}"))
    } else {
        Check::new(
            ID,
            NAME,
            Status::Fail,
            format!("stale lock: pid {pid} is not a dispatcher"),
        )
    }
}

fn count_oldest(
    conn: &Connection,
    sql: &str,
    args: &[&dyn rusqlite::ToSql],
) -> Result<(i64, Option<i64>), rusqlite::Error> {
    conn.query_row(sql, args, |r| {
        let oldest: Option<String> = r.get(1)?;
        Ok((r.get(0)?, oldest.map(|t| age_secs(&t))))
    })
}

fn age_secs(iso: &str) -> i64 {
    ((db::parse_ms(&db::now()) - db::parse_ms(iso)) / 1000).max(0)
}

fn unreadable(id: &'static str, name: &'static str) -> Check {
    Check::new(id, name, Status::Warn, "could not read this table")
}

fn sessions(conn: &Connection, _: &Env) -> Check {
    const ID: &str = "sessions";
    const NAME: &str = "Sessions";
    let sql = "SELECT COUNT(*), MIN(lease_expires_at) FROM sessions WHERE status = 'live' AND lease_expires_at IS NOT NULL AND lease_expires_at < ?";
    match count_oldest(conn, sql, &[&db::now()]) {
        Ok((0, _)) => Check::new(
            ID,
            NAME,
            Status::Pass,
            "no live session with an expired lease",
        ),
        Ok((n, age)) => Check::new(
            ID,
            NAME,
            Status::Warn,
            format!(
                "{n} live session(s) past their lease, oldest {}s",
                age.unwrap_or(0)
            ),
        ),
        Err(_) => unreadable(ID, NAME),
    }
}

/// The dispatcher's own rule (`hops.rs`): wake-ups claimed or delivered in a context against `max_hops * (1 + grants)`.
/// A context with no open task is not reported: nothing is waiting on it.
fn hop_cap(conn: &Connection, env: &Env) -> Check {
    const ID: &str = "hop-cap";
    const NAME: &str = "Hop cap";
    let sql = "SELECT COUNT(*) FROM (
        SELECT n.context_id FROM nudges n LEFT JOIN hop_allow h ON h.context_id = n.context_id
        WHERE n.kind IN ('assignee','requester') AND n.status IN ('claimed','delivered')
          AND EXISTS (SELECT 1 FROM tasks t WHERE t.context_id = n.context_id AND t.state IN ('submitted','working','input-required','auth-required'))
        GROUP BY n.context_id HAVING COUNT(*) >= ? * (1 + COALESCE(MAX(h.grants), 0)))";
    match conn.query_row(sql, params![env.max_hops], |r| r.get::<_, i64>(0)) {
        Ok(0) => Check::new(
            ID,
            NAME,
            Status::Pass,
            format!("no context at its cap of {} hops", env.max_hops),
        ),
        Ok(n) => Check::new(
            ID,
            NAME,
            Status::Warn,
            format!("{n} context(s) at the hop cap; reply \"continue\" or oc continue <contextId>"),
        ),
        Err(_) => unreadable(ID, NAME),
    }
}

fn lease_secs(env: &Env) -> u64 {
    lease_ops::lease_secs_from(env.lease_var.as_deref())
}

fn leases(conn: &Connection, env: &Env) -> Check {
    const ID: &str = "leases";
    const NAME: &str = "Task leases";
    let lease = lease_secs(env);
    let expired = "SELECT COUNT(*), MIN(lease_expires_at) FROM tasks WHERE state IN ('working','submitted') AND lease_expires_at IS NOT NULL AND lease_expires_at < ?";
    let dead_before = db::iso_ago_ms((lease * DEAD_LEASE_FACTOR * 1000) as i64);
    let (Ok((late, age)), Ok((dead, _))) = (
        count_oldest(conn, expired, &[&db::now()]),
        count_oldest(conn, expired, &[&dead_before]),
    ) else {
        return unreadable(ID, NAME);
    };
    match (late, dead) {
        (0, _) => Check::new(ID, NAME, Status::Pass, "no task past its lease"),
        (_, 0) => Check::new(
            ID,
            NAME,
            Status::Warn,
            format!(
                "{late} task(s) past their lease, oldest {}s",
                age.unwrap_or(0)
            ),
        ),
        _ => Check::new(
            ID,
            NAME,
            Status::Fail,
            format!(
                "{dead} task(s) past {DEAD_LEASE_FACTOR}x the {lease}s lease; the sweep is not running"
            ),
        ),
    }
}

fn nudges(conn: &Connection, _: &Env) -> Check {
    const ID: &str = "nudges";
    const NAME: &str = "Nudges and dead letters";
    let nudge_sql = "SELECT COUNT(*), MIN(created_at) FROM nudges WHERE status = ?";
    let dead_letter_sql = "SELECT COUNT(*), MIN(updated_at) FROM tasks t WHERE state = 'input-required' AND dispatch_attempts >= ?
        AND EXISTS (SELECT 1 FROM events e WHERE e.task_id = t.id AND e.kind = 'dead_letter')";
    let (Ok(pending), Ok(dead), Ok(letters)) = (
        count_oldest(conn, nudge_sql, &[&"pending"]),
        count_oldest(conn, nudge_sql, &[&"dead"]),
        count_oldest(conn, dead_letter_sql, &[&DELIVERY_BUDGET]),
    ) else {
        return unreadable(ID, NAME);
    };
    let age = |o: Option<i64>| o.map_or(String::new(), |s| format!(", oldest {s}s"));
    let detail = format!(
        "{} pending nudge(s){}; {} dead nudge(s){}; {} dead-lettered task(s){}",
        pending.0,
        age(pending.1),
        dead.0,
        age(dead.1),
        letters.0,
        age(letters.1)
    );
    let stuck = pending.1.is_some_and(|s| s > STALE_PENDING_SECS);
    let status = if dead.0 > 0 || letters.0 > 0 || stuck {
        Status::Warn
    } else {
        Status::Pass
    };
    Check::new(ID, NAME, status, detail)
}

fn blocked(conn: &Connection, _: &Env) -> Check {
    const ID: &str = "blocked";
    const NAME: &str = "Blocked tasks";
    let sql = "SELECT COUNT(*), MIN(created_at) FROM tasks t WHERE state = 'submitted' AND released_at IS NULL AND claimed_by IS NULL
        AND EXISTS (SELECT 1 FROM task_deps d WHERE d.task_id = t.id)";
    match count_oldest(conn, sql, &[]) {
        Ok((0, _)) => Check::new(ID, NAME, Status::Pass, "no task is waiting on dependencies"),
        Ok((n, age)) => {
            let secs = age.unwrap_or(0);
            let status = if secs > LONG_BLOCKED_SECS {
                Status::Warn
            } else {
                Status::Pass
            };
            Check::new(
                ID,
                NAME,
                status,
                format!("{n} blocked task(s), oldest {secs}s"),
            )
        }
        Err(_) => unreadable(ID, NAME),
    }
}

fn lease_config(env: &Env) -> Check {
    const ID: &str = "lease-config";
    const NAME: &str = "Lease setting";
    let Some(raw) = env.lease_var.as_deref() else {
        return Check::new(
            ID,
            NAME,
            Status::Pass,
            format!("DISPATCH_LEASE_SECS unset: default {}s", lease_secs(env)),
        );
    };
    match raw.trim().parse::<u64>() {
        Ok(0) => Check::new(
            ID,
            NAME,
            Status::Pass,
            "DISPATCH_LEASE_SECS=0: sweep off, expired leases are never acted on",
        ),
        Ok(n) if LEASE_RANGE_SECS.contains(&n) => {
            Check::new(ID, NAME, Status::Pass, format!("{n}s"))
        }
        Ok(n) => Check::new(
            ID,
            NAME,
            Status::Warn,
            format!(
                "{n}s is outside {}..{}s",
                LEASE_RANGE_SECS.start(),
                LEASE_RANGE_SECS.end()
            ),
        ),
        Err(_) => Check::new(
            ID,
            NAME,
            Status::Warn,
            "DISPATCH_LEASE_SECS is not a number; the default is used",
        ),
    }
}
