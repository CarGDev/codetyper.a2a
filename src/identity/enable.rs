//! Enable (`init --identity`), reissue and disable. Dry run by default: a plan is computed from a
//! read-only look and nothing is written, not even a missing folder, without `yes`. With `yes`
//! the writes happen under the identity lock, in an order that survives a crash at any step:
//! the key file first, then its kid sidecar, then the key list that makes it count. Output lines
//! carry key ids and paths only, never key bytes.
use super::files::{self, Entry, Layout, MAX_KEYS};
use super::keys::{
    self, Entropy, Seed, generate_seed, public_key, valid_agent_name, write_signing_key_new,
};
use std::path::Path;

const PRIMARY: &str = "orchestrator";
const NO_ENTROPY: &str = "cannot get randomness from the operating system; nothing was written";
const NOTE: &str = "identity is now ENFORCED for the primary agent (orchestrator): without a minted credential its hub cannot create tasks, and assignee agents still run with legacy trust until per-agent credentials exist (U6). Same-user processes are not defended.";

/// What `enable` and `reissue` depend on besides the disk: the randomness source, injectable so a
/// test can make it fail or repeat.
pub(crate) struct Hooks {
    entropy: Entropy,
    /// Test-only fault injector (compiled out of release builds): fail after the key file and its
    /// sidecar are written, before the key list.
    #[cfg(test)]
    fail_after_key: bool,
}

impl Hooks {
    pub(crate) fn new(entropy: Entropy) -> Hooks {
        Hooks {
            entropy,
            #[cfg(test)]
            fail_after_key: false,
        }
    }

    #[cfg(test)]
    pub(crate) fn crashing(entropy: Entropy) -> Hooks {
        Hooks {
            entropy,
            fail_after_key: true,
        }
    }
}

pub(crate) type Reply = Result<Vec<String>, String>;

fn entry_of(seed: &Seed) -> Entry {
    let public = public_key(seed);
    Entry {
        label: keys::kid(&public),
        public_hex: keys::hex(&public),
    }
}

fn dry_run_footer() -> String {
    "dry run: nothing was written; run again with --yes to apply".to_string()
}

fn full_message() -> String {
    format!(
        "the key list already holds {MAX_KEYS} keys; run `codetypera2a identity reissue {PRIMARY}`"
    )
}

/// The list for a re-enable: `first` plus the key of every other agent's file (at most two).
fn rebuild(l: &Layout, first: Entry) -> Result<Vec<Entry>, String> {
    let mut entries = vec![first];
    for agent in files::key_agents(l) {
        if agent == PRIMARY {
            continue;
        }
        if let Some(entry) = files::derived(l, &agent)? {
            entries.push(entry);
        }
    }
    if entries.len() > MAX_KEYS {
        return Err("more than 2 signing keys exist; remove one before enabling".into());
    }
    Ok(entries)
}

pub(crate) fn enable(home: &Path, yes: bool, hooks: &Hooks) -> Reply {
    let l = Layout::new(home);
    files::ensure_dirs(&l, false)?;
    let existing = files::derived(&l, PRIMARY)?;
    if !yes {
        return Ok(enable_plan(&l, existing.as_ref()));
    }
    let fresh = match existing {
        Some(_) => None,
        None => Some(generate_seed(hooks.entropy).ok_or(NO_ENTROPY)?),
    };
    files::ensure_dirs(&l, true)?;
    let _lock = files::lock(&l)?;
    files::clean_stale_staged(&l);
    // The state may have changed while waiting for the lock: decide on what is there now.
    let list = files::read_list(home)?;
    match files::derived(&l, PRIMARY)? {
        Some(mine) => finish_existing(&l, list, mine),
        None => create(&l, list, fresh, hooks),
    }
}

fn enable_plan(l: &Layout, existing: Option<&Entry>) -> Vec<String> {
    let mut lines = vec!["init --identity (dry run)".to_string()];
    match existing {
        Some(mine) => lines.push(format!(
            "  signing key for {PRIMARY} exists: key id {}",
            mine.label
        )),
        None => lines.push(format!(
            "  would generate a signing key for {PRIMARY}: a new key id is chosen with --yes"
        )),
    }
    for (path, mode, what) in [
        (l.auth.clone(), "0700", "folder"),
        (l.signing.clone(), "0700", "folder"),
        (l.key(PRIMARY), "0600", "signing key (64 hex + newline)"),
        (
            l.signing.join(format!("{PRIMARY}.kid")),
            "0600",
            "key id file",
        ),
        (l.list.clone(), "0600", "trusted keys (public key and id)"),
    ] {
        lines.push(format!("  {} (mode {mode}): {what}", files::tilde(&path)));
    }
    lines.push(dry_run_footer());
    lines
}

fn finish_existing(l: &Layout, list: Option<Vec<Entry>>, mine: Entry) -> Reply {
    let kid = mine.label.clone();
    if list
        .as_ref()
        .is_some_and(|es| es.iter().any(|e| e.public_hex == mine.public_hex))
    {
        return Ok(vec![format!("already enabled: key id {kid}")]);
    }
    let entries = match list {
        Some(mut es) => {
            if es.len() >= MAX_KEYS {
                return Err(full_message());
            }
            es.insert(0, mine);
            es
        }
        None => rebuild(l, mine)?,
    };
    if files::read_sidecar(l, PRIMARY).is_empty() {
        files::write_sidecar(l, PRIMARY, std::slice::from_ref(&kid))?;
    }
    files::write_list(l, &entries)?;
    Ok(vec![
        format!(
            "completed: key id {kid} is now in the key list (the key file was not regenerated)"
        ),
        NOTE.to_string(),
    ])
}

fn create(l: &Layout, list: Option<Vec<Entry>>, fresh: Option<Seed>, hooks: &Hooks) -> Reply {
    let sidecar = files::read_sidecar(l, PRIMARY);
    if let (Some(es), Some(kid)) = (&list, sidecar.first())
        && es.iter().any(|e| &e.label == kid)
    {
        return Err(format!(
            "the key list has an entry for {PRIMARY} (key id {kid}) but its signing key file is missing; restore the file from a backup, or run `codetypera2a identity disable --yes` and then `init --identity --yes` to start over"
        ));
    }
    let seed = match fresh {
        Some(seed) => seed,
        None => generate_seed(hooks.entropy).ok_or(NO_ENTROPY)?,
    };
    let mine = entry_of(&seed);
    // Capacity is decided before anything is written, so a refusal leaves no orphan key file.
    let entries = match list {
        Some(mut es) => {
            if es.len() >= MAX_KEYS {
                return Err(full_message());
            }
            es.insert(0, mine.clone());
            es
        }
        None => rebuild(l, mine.clone())?,
    };
    write_signing_key_new(&l.key(PRIMARY), &seed).map_err(String::from)?;
    files::write_sidecar(l, PRIMARY, std::slice::from_ref(&mine.label))?;
    #[cfg(test)]
    if hooks.fail_after_key {
        return Err("injected failure after the signing key was written".into());
    }
    files::write_list(l, &entries)?;
    Ok(vec![
        format!("created: signing key for {PRIMARY}, key id {}", mine.label),
        NOTE.to_string(),
    ])
}

pub(crate) fn reissue(home: &Path, agent: &str, yes: bool, hooks: &Hooks) -> Reply {
    if !valid_agent_name(agent) {
        return Err("invalid agent name (use letters, digits, '.', '_' or '-', at most 64, not starting with '.')".into());
    }
    let l = Layout::new(home);
    files::ensure_dirs(&l, false)?;
    let Some(_) = files::read_list(home)? else {
        return Err("identity is off: run `codetypera2a init --identity --yes` first".into());
    };
    if !yes {
        let mut lines = vec![format!("identity reissue {agent} (dry run)")];
        lines.push(format!("  would replace {} (backup {}.bak-<UTC>, mode 0600) and add the new key id to the key list", files::tilde(&l.key(agent)), agent));
        lines.push(dry_run_footer());
        return Ok(lines);
    }
    let seed = generate_seed(hooks.entropy).ok_or(NO_ENTROPY)?;
    let fresh = entry_of(&seed);
    let _lock = files::lock(&l)?;
    let list = files::read_list(home)?
        .ok_or("identity is off: run `codetypera2a init --identity --yes` first")?;
    let current = files::derived(&l, agent)?;
    let mut owned = files::read_sidecar(&l, agent);
    owned.extend(current.iter().map(|c| c.label.clone()));
    let previous = current
        .as_ref()
        .and_then(|c| list.iter().find(|e| e.public_hex == c.public_hex))
        .cloned();
    let others: Vec<Entry> = list
        .iter()
        .filter(|e| !owned.contains(&e.label))
        .cloned()
        .collect();
    let mut entries = vec![fresh.clone()];
    entries.extend(previous.clone());
    entries.extend(others.iter().cloned());
    if entries.len() > MAX_KEYS {
        let held: Vec<&str> = others.iter().map(|e| e.label.as_str()).collect();
        return Err(format!(
            "the key list has no free slot: another agent's key ({}) holds one; reissue or remove that key first",
            held.join(", ")
        ));
    }
    if list.iter().any(|e| e.public_hex == fresh.public_hex) {
        return Err("the generated key already exists; try again".into());
    }
    let staged = l.signing.join(format!("{agent}.key.new"));
    let _ = std::fs::remove_file(&staged);
    write_signing_key_new(&staged, &seed).map_err(String::from)?;
    if current.is_some() {
        files::backup_key(&l, agent)?;
    }
    files::write_list(&l, &entries)?;
    std::fs::rename(&staged, l.key(agent))
        .map_err(|_| "cannot put the new signing key in place".to_string())?;
    let mut kids = vec![fresh.label.clone()];
    kids.extend(previous.map(|p| p.label));
    files::write_sidecar(&l, agent, &kids)?;
    files::prune_backups(&l, agent);
    let all: Vec<&str> = entries.iter().map(|e| e.label.as_str()).collect();
    Ok(vec![format!(
        "reissued: {agent} has the new key id {}; key ids in the list: {}",
        fresh.label,
        all.join(", ")
    )])
}

pub(crate) fn disable(home: &Path, yes: bool) -> Reply {
    let l = Layout::new(home);
    files::ensure_dirs(&l, false)?;
    if std::fs::symlink_metadata(&l.list).is_err() {
        return Err("identity is already off (there is no key list)".into());
    }
    if !yes {
        return Ok(vec![
            "identity disable (dry run)".to_string(),
            format!("  would move {} to trusted-keys.disabled-<UTC> (the signing keys stay)", files::tilde(&l.list)),
            "  the hub goes back to legacy trust; re-enable with `codetypera2a init --identity --yes`".to_string(),
            dry_run_footer(),
        ]);
    }
    let _lock = files::lock(&l)?;
    // Another command may have disabled it while this one waited for the lock.
    if std::fs::symlink_metadata(&l.list).is_err() {
        return Err("identity is already off (there is no key list)".into());
    }
    let target = files::disabled_name(&l);
    std::fs::rename(&l.list, &target).map_err(|_| "cannot move the key list".to_string())?;
    Ok(vec![
        format!("disabled: the key list was moved to {}", files::tilde(&target)),
        "the hub is back to legacy trust; re-enable with `codetypera2a init --identity --yes` (the signing keys were kept)".to_string(),
    ])
}
