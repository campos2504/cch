// cch: opens Claude Code with another account without logging in again and without losing the conversation.
//
// Each account is an already logged-in Claude config dir. cch runs claude with that dir, so claude keeps
// refreshing the login itself, shared safely with every other process on the same account. The account dir's
// history entries (projects/, history.jsonl, ...) are links into the Claude dir in use ($CLAUDE_CONFIG_DIR or
// ~/.claude), so `-c`/`--resume` work across accounts.
// Usage (5h/7d) is read through claude itself (get_usage), which also refreshes the account's login.
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::{self, BufRead, BufReader, IsTerminal, Write},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const HELP: &str = "\
cch - open Claude Code with another account, no re-login, same conversation

  cch usage              usage (5h and 7d) of all accounts (--usage; plain `cch` too)
  cch usage -w           same, refreshed every 60s (-w, --watch)
  cch 3 | cch work       open Claude on account 3 (number or alias)
  cch 3 -c               continue this folder's last conversation on account 3
  cch 3 -m \"text\"        open the chat already sending a message (-m, --message)
  cch opus | cch 3 -os -c
                         pick the model: opus/-os, sonnet/-st, haiku/-hu, fable/-fe
                         (= --model ALIAS: claude picks the latest version)
  cch auto [-os] [-c]    open on the account with the most room left (5h and 7d)
  cch [options]          open on the default account; options go straight to claude
                         (-c, --resume ID, --model ...)
  cch use 3              set the default account (for this Claude dir)
  cch unset              no default account: claude uses its own login
  cch add 5 [-n name] [dir]
                         register account 5 (creates the dir, logs in once)
  cch login 5            redo the login of account 5
  cch remove 5           unregister account 5 (the dir is kept)
  cch name 5 work        set an alias for account 5 (cch name 5 - removes it)
  cch mcp                MCP servers and which accounts have them
  cch sync               share settings, plugins and MCP servers with every account now
  cch doctor [--fix]     check accounts, links, logins and MCP servers (--fix repairs)
  cch roll               the conch rolls across the terminal
  cch mod install        add the cch mod to Claude Code: shell (account) and usage above
                         the prompt, /conch (cch mod uninstall removes it)
  cch completion SHELL   print the completion script (fish, bash or zsh)
  cch version            print the version (-v, --version)
  cch upgrade            upgrade to the latest release (-u, --upgrade)
  cch help               this help (-h, --help)

Conversations live in the Claude dir in use ($CLAUDE_CONFIG_DIR or ~/.claude):
each account dir links its history there, so the account only changes who pays. Registry: ~/.config/cch/accounts.json";

/// Model shortcuts (word, flag = first and last letter): `cch opus` = `cch -os` = `cch --model opus`.
/// claude resolves the alias to the latest version of the model.
const MODELS: &[(&str, &str, &str)] = &[
    ("opus", "-os", "model: Opus"),
    ("sonnet", "-st", "model: Sonnet"),
    ("haiku", "-hu", "model: Haiku"),
    ("fable", "-fe", "model: Fable"),
];

fn is_model(s: &str) -> bool {
    MODELS.iter().any(|(m, _, _)| *m == s)
}

fn model_flag(s: &str) -> Option<&'static str> {
    MODELS.iter().find(|(_, f, _)| *f == s).map(|(m, _, _)| *m)
}

/// Splits `[ACCOUNT] [MODEL] [claude args...]` (account and model in any order) into the account and the
/// args for claude, with the model (word or -os/-st/-hu/-fe anywhere) as `--model`. An alias wins over a
/// model word of the same name.
fn target(accounts: &Accounts, a: &[String]) -> Result<(Option<u32>, Vec<String>), String> {
    let (mut n, mut model, mut i) = (None, None::<String>, 0);
    while let Some(s) = a.get(i).filter(|s| !s.starts_with('-')) {
        match resolve(accounts, s) {
            Ok(x) if n.is_none() => n = Some(x),
            _ if model.is_none() && is_model(s) => model = Some(s.clone()),
            Err(e) if i == 0 => return Err(e),
            // anything else goes to claude (e.g. a prompt)
            _ => break,
        }
        i += 1;
    }
    let mut rest = Vec::new();
    let mut it = a[i..].iter();
    while let Some(s) = it.next() {
        if let Some(m) = model_flag(s) {
            if let Some(old) = model.replace(m.to_string()) {
                return Err(format!("only one model: {old} or {m}?"));
            }
            continue;
        }
        rest.push(s.clone());
        // the value of -m/--message is text, never a shortcut
        if matches!(s.as_str(), "-m" | "--message")
            && let Some(v) = it.next() {
                rest.push(v.clone());
            }
    }
    if let Some(m) = model {
        rest.splice(0..0, ["--model".to_string(), m]);
    }
    Ok((n, rest))
}

const SUBS: &[(&str, &str)] = &[
    ("usage", "usage of all accounts"),
    ("auto", "open on the account with the most room"),
    ("mcp", "MCP servers per account"),
    ("sync", "sync every account now"),
    ("doctor", "check (and --fix) the setup"),
    ("roll", "watch the conch roll"),
    ("mod", "install the Claude Code mod"),
    ("use", "set the default account"),
    ("unset", "clear the default account"),
    ("add", "register an account"),
    ("login", "redo an account's login"),
    ("remove", "unregister an account"),
    ("name", "set or remove an alias"),
    ("completion", "print a shell completion script"),
    ("version", "print the version"),
    ("upgrade", "upgrade to the latest release"),
    ("help", "show help"),
];

/// Set for the claude that cch opens: the Claude dir whose conversations are shared (its own
/// CLAUDE_CONFIG_DIR then points at the account dir).
const HOME_ENV: &str = "CCH_HOME_CONFIG";
/// Entries of the Claude dir in use that each account dir links to: conversations, history and the
/// user's own settings/extensions. Everything else (login, .claude.json, caches) stays per account.
const SHARED: &[&str] = &[
    "projects", "history.jsonl", "file-history", "todos", "plans", "shell-snapshots", "session-env", "paste-cache",
    "settings.json", "CLAUDE.md", "agents", "commands", "skills", "plugins", "dev-mods",
];
/// Shared dirs whose contents are merged into the shared dir (not kept aside) when an account has its own.
const MERGED: &[&str] = &["dev-mods"];
/// Shared entries created in the Claude dir in use when missing (files listed here, the rest are dirs).
const SHARED_FILES: &[&str] = &["history.jsonl", "settings.json", "CLAUDE.md"];
const STALE_MS: i64 = 10 * 60 * 1000; // cache older than this is flagged in completions
const WATCH_SECS: u64 = 60;
const USAGE_ARGS: &[&str] = &[
    "--print", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose",
    "--no-session-persistence", "--tools", "", "--strict-mcp-config", "--mcp-config", "{\"mcpServers\":{}}",
    "--setting-sources", "", "--settings", "{\"disableAllHooks\":true}",
];

struct Account {
    dir: PathBuf,
    name: Option<String>,
}
type Accounts = BTreeMap<u32, Account>;

fn home() -> PathBuf {
    PathBuf::from(env::var_os("HOME").unwrap_or_default())
}

fn xdg(var: &str, rel: &str) -> PathBuf {
    env::var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(rel))
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64
}

fn claude_bin() -> String {
    env::var("CCH_CLAUDE").unwrap_or_else(|_| "claude".into())
}

fn read_json(file: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(file).ok()?).ok()
}

fn write_atomic(file: &Path, data: &[u8]) -> io::Result<()> {
    if let Some(p) = file.parent() {
        fs::create_dir_all(p)?;
    }
    let tmp = file.with_extension("tmp");
    fs::write(&tmp, data)?;
    fs::rename(tmp, file)
}

/* ---------------- registry: ~/.config/cch/accounts.json = {"1": {"dir": "...", "name": "work"}, ...} ---------------- */

fn registry_file(name: &str) -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("cch").join(name)
}

/// Parses the registry. Accepts the new format ({"1": {"dir", "name"}}) and the old one ({"1": "/dir"}).
fn parse_registry(v: &Value) -> Accounts {
    let Value::Object(m) = v else { return Accounts::new() };
    m.iter()
        .filter_map(|(k, v)| {
            let (dir, name) = match v {
                Value::String(s) => (s.as_str(), None),
                _ => (v["dir"].as_str()?, v["name"].as_str().map(String::from)),
            };
            Some((k.parse().ok()?, Account { dir: PathBuf::from(dir), name }))
        })
        .collect()
}

fn load() -> Accounts {
    let file = registry_file("accounts.json");
    if let Some(v) = read_json(&file) {
        return parse_registry(&v);
    }
    // migrate the registry of older versions (cnh, cct; kept in place)
    let cfg = xdg("XDG_CONFIG_HOME", ".config");
    let old = [cfg.join("cnh/accounts.json"), cfg.join("cct/accounts.json"), cfg.join("cct/contas.json")];
    if let Some(v) = old.iter().find_map(|f| read_json(f)) {
        let a = parse_registry(&v);
        let _ = save(&a);
        eprintln!("cch: migrated {} account(s) to {}", a.len(), file.display());
        return a;
    }
    let a = import_claude_limits();
    if !a.is_empty() {
        let _ = save(&a);
        eprintln!("cch: imported {} account(s) from claude-limits into {}", a.len(), file.display());
    }
    a
}

/// First run: the accounts of claude-limits (hub/accounts.json), numbered by the digits in the label (Dev01 -> 1).
fn import_claude_limits() -> Accounts {
    let dir = read_json(&home().join(".config/claude-limits/config.json"))
        .and_then(|v| v["dir"].as_str().map(PathBuf::from))
        .unwrap_or_else(|| home().join("dashclaude/claude-usage-dashboard"));
    let mut c = Accounts::new();
    let Some(Value::Array(list)) = read_json(&dir.join("hub/accounts.json")) else { return c };
    for a in &list {
        let Some(path) = a["configDir"].as_str() else { continue };
        let label = a["label"].as_str().unwrap_or(path);
        let digits: String = label.chars().filter(char::is_ascii_digit).collect();
        let n = match digits.parse::<u32>() {
            Ok(n) if n > 0 && !c.contains_key(&n) => n,
            _ => (1..).find(|n| !c.contains_key(n)).unwrap(),
        };
        c.insert(n, Account { dir: PathBuf::from(path), name: None });
    }
    c
}

fn save(c: &Accounts) -> io::Result<()> {
    let m: Map<String, Value> = c
        .iter()
        .map(|(n, a)| {
            let mut o = Map::new();
            o.insert("dir".into(), json!(a.dir));
            if let Some(name) = &a.name {
                o.insert("name".into(), json!(name));
            }
            (n.to_string(), Value::Object(o))
        })
        .collect();
    write_atomic(&registry_file("accounts.json"), &serde_json::to_vec_pretty(&m)?)
}

/// Alias rule: [a-z0-9_-]{1,32}, not all digits, not a subcommand, not another account's alias.
fn check_alias(accounts: &Accounts, n: u32, name: &str) -> Result<(), String> {
    let ok_chars = name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
    if name.is_empty() || name.len() > 32 || !ok_chars {
        return Err("alias must match [a-z0-9_-]{1,32}".into());
    }
    if name.bytes().all(|b| b.is_ascii_digit()) {
        return Err("alias cannot be only digits".into());
    }
    if SUBS.iter().any(|(s, _)| *s == name) {
        return Err(format!("\"{name}\" is a subcommand name"));
    }
    if is_model(name) {
        return Err(format!("\"{name}\" is a model shortcut"));
    }
    if let Some((o, _)) = accounts.iter().find(|&(&o, a)| o != n && a.name.as_deref() == Some(name)) {
        return Err(format!("alias \"{name}\" is already used by account {o}"));
    }
    Ok(())
}

/// Number or alias -> account number (the account must be registered).
fn resolve(accounts: &Accounts, s: &str) -> Result<u32, String> {
    if s.bytes().all(|b| b.is_ascii_digit()) && !s.is_empty() {
        let n: u32 = s.parse().map_err(|_| format!("invalid account \"{s}\""))?;
        return if accounts.contains_key(&n) { Ok(n) } else { Err(format!("account {n} is not registered (cch add {n})")) };
    }
    accounts
        .iter()
        .find(|(_, a)| a.name.as_deref() == Some(s))
        .map(|(&n, _)| n)
        .ok_or_else(|| format!("unknown account or command \"{s}\""))
}

/// "3" or "3 (work)"
fn label(accounts: &Accounts, n: u32) -> String {
    match accounts.get(&n).and_then(|a| a.name.as_deref()) {
        Some(name) => format!("{n} ({name})"),
        None => n.to_string(),
    }
}

/* ---------------- per-folder settings in .claude.json ---------------- */

/// `.claude.json` of a Claude dir. For the default ~/.claude, claude keeps it in the home dir instead.
fn claude_json(dir: &Path) -> PathBuf {
    let inside = dir.join(".claude.json");
    if !inside.exists() && dir == home().join(".claude") { home().join(".claude.json") } else { inside }
}

/// Per-folder keys of `.claude.json` that follow the user to every account.
const FOLDER_FLAGS: &[&str] = &["hasTrustDialogAccepted", "hasClaudeMdExternalIncludesApproved", "hasClaudeMdExternalIncludesWarningShown"];
const FOLDER_LISTS: &[&str] = &["allowedTools", "enabledMcpjsonServers", "disabledMcpjsonServers"];

/// Copies folder trust, approvals and MCP servers from `base` into `acch` (the base wins on conflicts,
/// lists are merged). Account, login and cache keys are left alone. Returns whether `acch` changed.
fn merge_settings(base: &Value, acch: &mut Value) -> bool {
    let before = acch.clone();
    let Some(a) = acch.as_object_mut() else { return false };
    let merge_map = |dst: &mut Map<String, Value>, key: &str, src: &Value| {
        if let Some(m) = src[key].as_object().filter(|m| !m.is_empty()) {
            let d = dst.entry(key).or_insert_with(|| json!({}));
            if let Some(d) = d.as_object_mut() {
                for (k, v) in m {
                    d.insert(k.clone(), v.clone());
                }
            }
        }
    };
    merge_map(a, "mcpServers", base);
    if let Some(projects) = base["projects"].as_object() {
        let ap = a.entry("projects").or_insert_with(|| json!({}));
        let Some(ap) = ap.as_object_mut() else { return false };
        for (path, bp) in projects {
            let ep = ap.entry(path.clone()).or_insert_with(|| json!({}));
            let Some(ep) = ep.as_object_mut() else { continue };
            for f in FOLDER_FLAGS {
                if bp[f] == true {
                    ep.insert(f.to_string(), json!(true));
                }
            }
            for l in FOLDER_LISTS {
                if let Some(items) = bp[l].as_array().filter(|i| !i.is_empty()) {
                    let list = ep.entry(l.to_string()).or_insert_with(|| json!([]));
                    if let Some(list) = list.as_array_mut() {
                        for i in items {
                            if !list.contains(i) {
                                list.push(i.clone());
                            }
                        }
                    }
                }
            }
            merge_map(ep, "mcpServers", bp);
        }
    }
    *acch != before
}

/// MCP servers of a `.claude.json`: "name" (user scope) and "folder\tname" (one folder).
fn mcp_names(v: &Value) -> BTreeSet<String> {
    let mut out: BTreeSet<String> = v["mcpServers"].as_object().map(|m| m.keys().cloned().collect()).unwrap_or_default();
    if let Some(projects) = v["projects"].as_object() {
        for (path, p) in projects {
            if let Some(m) = p["mcpServers"].as_object() {
                out.extend(m.keys().map(|k| format!("{path}\t{k}")));
            }
        }
    }
    out
}

fn mcp_get(v: &Value, key: &str) -> Option<Value> {
    match key.split_once('\t') {
        Some((path, name)) => v["projects"][path]["mcpServers"].get(name).cloned(),
        None => v["mcpServers"].get(key).cloned(),
    }
}

/// Sets (Some) or removes (None) one MCP server.
fn mcp_set(v: &mut Value, key: &str, cfg: Option<Value>) {
    let Some(root) = v.as_object_mut() else { return };
    let (holder, name) = match key.split_once('\t') {
        Some((path, name)) => {
            let projects = root.entry("projects").or_insert_with(|| json!({}));
            let Some(p) = projects.as_object_mut() else { return };
            (p.entry(path.to_string()).or_insert_with(|| json!({})), name)
        }
        None => (&mut *v, key),
    };
    let Some(holder) = holder.as_object_mut() else { return };
    match cfg {
        Some(c) => {
            if let Some(m) = holder.entry("mcpServers").or_insert_with(|| json!({})).as_object_mut() {
                m.insert(name.to_string(), c);
            }
        }
        None => {
            if let Some(m) = holder.get_mut("mcpServers").and_then(Value::as_object_mut) {
                m.remove(name);
            }
        }
    }
}

/// Three-way sync of MCP servers between an account and the Claude dir in use. `seen` is what both
/// had at the last sync: a server added in the account goes to the base, one removed in the account
/// is removed from the base and one removed elsewhere (gone from the base) is removed from the account.
/// With `write_acch` false (another account, maybe running) the account is only read; pending removals
/// stay in `seen` until that account is opened.
fn sync_mcp(acch: &mut Value, base: &mut Value, seen: &mut BTreeSet<String>, write_acch: bool) {
    let (a, b) = (mcp_names(acch), mcp_names(base));
    for k in seen.iter() {
        match (a.contains(k), b.contains(k)) {
            (false, true) => mcp_set(base, k, None),
            (true, false) if write_acch => mcp_set(acch, k, None),
            _ => {}
        }
    }
    for k in a.iter().filter(|k| !seen.contains(*k) && !b.contains(*k)) {
        mcp_set(base, k, mcp_get(acch, k));
    }
    let (a, b) = (mcp_names(acch), mcp_names(base));
    *seen = a.into_iter().filter(|k| b.contains(k) || seen.contains(k)).collect();
}

/// `<account dir>/.cch-sync.json`: MCP servers already synced, per Claude dir in use.
fn seen_file(acch: &Path) -> PathBuf {
    acch.join(".cch-sync.json")
}

fn load_seen(acch: &Path, base: &Path) -> BTreeSet<String> {
    let v = read_json(&seen_file(acch)).unwrap_or(Value::Null);
    v[base.to_string_lossy().as_ref()]["mcp"].as_array().map(|l| l.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
}

fn save_seen(acch: &Path, base: &Path, seen: &BTreeSet<String>) -> io::Result<()> {
    let file = seen_file(acch);
    let mut v = read_json(&file).filter(Value::is_object).unwrap_or_else(|| json!({}));
    v[base.to_string_lossy().as_ref()] = json!({"mcp": seen});
    write_atomic(&file, &serde_json::to_vec_pretty(&v).map_err(io::Error::other)?)
}

/// Rewrites a `.claude.json` keeping its permissions; atomic, so a running claude never reads half a file.
fn write_claude_json(file: &Path, v: &Value) -> io::Result<()> {
    let mode = fs::metadata(file).map(|m| m.permissions()).ok();
    let tmp = file.with_file_name(format!(".claude.json.cch-tmp.{}", std::process::id()));
    fs::write(&tmp, serde_json::to_vec_pretty(v).map_err(io::Error::other)?)?;
    if let Some(mode) = mode {
        fs::set_permissions(&tmp, mode)?;
    }
    fs::rename(tmp, file)
}

/// Before opening account `n`: MCP servers added or removed in any account reach the Claude dir in use,
/// then folder trust, approvals and MCP servers of the Claude dir in use go into account `n`.
fn sync_settings(accounts: &Accounts, n: u32, base: &Path) -> io::Result<()> {
    let same = |a: &Path, b: &Path| matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y);
    let bf = claude_json(base);
    let mut b = read_json(&bf).unwrap_or_else(|| json!({}));
    let before = b.clone();
    let mut target = None;
    for (&m, acc) in accounts {
        let af = acc.dir.join(".claude.json");
        if same(&acc.dir, base) {
            continue;
        }
        let Some(mut a) = read_json(&af) else { continue };
        let mut seen = load_seen(&acc.dir, base);
        sync_mcp(&mut a, &mut b, &mut seen, m == n);
        if m == n {
            target = Some((af, a, seen));
        } else {
            save_seen(&acc.dir, base, &seen)?;
        }
    }
    if b != before {
        write_claude_json(&bf, &b)?;
    }
    if let Some((af, mut a, _)) = target {
        let original = read_json(&af);
        merge_settings(&b, &mut a);
        if original.as_ref() != Some(&a) {
            write_claude_json(&af, &a)?;
        }
        // after the merge the account has everything the base has
        let seen: BTreeSet<String> = mcp_names(&a).intersection(&mcp_names(&b)).cloned().collect();
        save_seen(&accounts[&n].dir, base, &seen)?;
    }
    Ok(())
}

/* ---------------- default account: <Claude dir>/.cch-account ---------------- */

/// The Claude dir whose conversations are used (inside a chat opened by cch, the one it came from).
fn claude_dir() -> PathBuf {
    env::var_os(HOME_ENV)
        .or_else(|| env::var_os("CNH_HOME_CONFIG")) // chats opened by older versions
        .or_else(|| env::var_os("CCT_HOME_CONFIG"))
        .or_else(|| env::var_os("CLAUDE_CONFIG_DIR"))
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".claude"))
}

/// `<name>.cch-bak` in `dir`, or `<name>.cch-bak.2`, `.3`... if taken.
fn free_name(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(format!("{name}.cch-bak"));
    if fs::symlink_metadata(&first).is_err() {
        return first;
    }
    (2..).map(|i| dir.join(format!("{name}.cch-bak.{i}"))).find(|p| fs::symlink_metadata(p).is_err()).unwrap()
}

fn same_dir(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

/// Makes the account dir's shared entries links into `base`. A real file/dir already there is kept
/// as `<name>.cch-bak`. Each link is swapped in atomically (two cch starting together is fine).
fn link_shared(acch: &Path, base: &Path) -> io::Result<()> {
    let same = |a: &Path, b: &Path| matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y);
    if same(acch, base) {
        return Ok(());
    }
    fs::create_dir_all(base)?;
    for name in SHARED {
        let target = base.join(name);
        if !target.exists() && SHARED_FILES.contains(name) {
            // history.jsonl is created so it is shared from the start; settings/CLAUDE.md only if the user has them
            if *name != "history.jsonl" {
                continue;
            }
            fs::OpenOptions::new().create(true).append(true).open(&target)?;
        } else if !target.exists() {
            fs::create_dir_all(&target)?;
        }
        let link = acch.join(name);
        match fs::symlink_metadata(&link) {
            Ok(m) if m.file_type().is_symlink() => {
                if fs::read_link(&link).is_ok_and(|t| t == target) {
                    continue;
                }
            }
            Ok(m) if m.is_dir() && MERGED.contains(name) => {
                // move each entry the shared dir lacks into it; what is left is kept aside
                for e in fs::read_dir(&link)?.flatten() {
                    let to = target.join(e.file_name());
                    if fs::symlink_metadata(&to).is_err() {
                        fs::rename(e.path(), to)?;
                    }
                }
                if fs::remove_dir(&link).is_err() {
                    fs::rename(&link, free_name(acch, name))?;
                }
            }
            Ok(m) => {
                // a shared file claude rewrote in the account dir (its writes replace the link) and that is
                // newer than the shared one is the latest version: it becomes the shared file
                let newer = m.is_file()
                    && fs::metadata(&target).and_then(|t| t.modified()).is_ok_and(|t| m.modified().is_ok_and(|a| a > t));
                if newer {
                    fs::rename(&target, free_name(base, name))?;
                    fs::rename(&link, &target)?;
                } else {
                    fs::rename(&link, free_name(acch, name))?;
                }
            }
            Err(_) => {}
        }
        let tmp = acch.join(format!(".{name}.cch-tmp.{}", std::process::id()));
        let _ = fs::remove_file(&tmp);
        std::os::unix::fs::symlink(&target, &tmp)?;
        fs::rename(&tmp, &link)?;
    }
    Ok(())
}

fn default_account() -> Option<u32> {
    let d = claude_dir();
    // .cct-account / .cct-conta: names used by older versions
    let s = [".cch-account", ".cnh-account", ".cct-account", ".cct-conta"].iter().find_map(|f| fs::read_to_string(d.join(f)).ok())?;
    s.trim().parse().ok()
}

/* ---------------- login and usage of an account ---------------- */

struct Login {
    expires: i64,
}

/// On macOS claude keeps the login in the Keychain, under "Claude Code-credentials-<first 8 hex of
/// sha256(config dir)>", instead of in `.credentials.json`.
#[cfg(target_os = "macos")]
fn keychain_login(dir: &Path) -> Option<Value> {
    let mut p = Command::new("shasum").args(["-a", "256"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().ok()?;
    p.stdin.take()?.write_all(dir.as_os_str().as_encoded_bytes()).ok()?;
    let out = p.wait_with_output().ok()?;
    let hash = String::from_utf8(out.stdout).ok()?;
    let service = format!("Claude Code-credentials-{}", hash.get(..8)?);
    let out = Command::new("security").args(["find-generic-password", "-s", &service, "-w"]).stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| serde_json::from_slice(&out.stdout).ok()).flatten()
}

#[cfg(not(target_os = "macos"))]
fn keychain_login(_: &Path) -> Option<Value> {
    None
}

fn login(dir: &Path) -> Option<Login> {
    let v = read_json(&dir.join(".credentials.json")).or_else(|| keychain_login(dir))?;
    let o = &v["claudeAiOauth"];
    o["accessToken"].as_str()?;
    Some(Login { expires: o["expiresAt"].as_i64().unwrap_or(0) })
}

fn email(dir: &Path) -> String {
    read_json(&dir.join(".claude.json"))
        .and_then(|v| v["oauthAccount"]["emailAddress"].as_str().map(String::from))
        .unwrap_or_else(|| "?".into())
}

/// claude command for an account dir, with no outside credential leaking in.
fn claude_for(dir: &Path) -> Command {
    let mut c = Command::new(claude_bin());
    c.env("CLAUDE_CONFIG_DIR", dir).env_remove("CLAUDE_CODE_OAUTH_TOKEN").env_remove("ANTHROPIC_API_KEY");
    c
}

type Window = (f64, Option<i64>); // (% used, reset time in epoch ms)

fn window(j: &Value) -> Option<Window> {
    let u = j["utilization"].as_f64()?;
    let t = match &j["resets_at"] {
        Value::String(s) => iso_ms(s),
        Value::Number(n) => n.as_f64().map(|v| if v < 1e11 { v as i64 * 1000 } else { v as i64 }),
        _ => None,
    };
    Some((u, t))
}

/// Asks for usage over claude's control protocol (spends no tokens). Refreshes the login if needed.
fn query(dir: &Path) -> Result<(Window, Window), String> {
    let mut p = claude_for(dir)
        .args(USAGE_ARGS)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("could not run `{}`: {e}", claude_bin()))?;
    let mut stdin = p.stdin.take().unwrap();
    let stdout = p.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel::<String>();
    thread::spawn(move || {
        for l in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(l).is_err() {
                break;
            }
        }
    });
    let send = |s: &mut std::process::ChildStdin, id: &str, req: Value| {
        let _ = writeln!(s, "{}", json!({"type":"control_request","request_id":id,"request":req}));
        let _ = s.flush();
    };
    send(&mut stdin, "initialize", json!({"subtype":"initialize"}));
    let deadline = SystemTime::now() + Duration::from_secs(25);
    let res = loop {
        let left = deadline.duration_since(SystemTime::now()).unwrap_or_default();
        let Ok(l) = rx.recv_timeout(left) else { break Err("timed out".to_string()) };
        let Ok(m) = serde_json::from_str::<Value>(&l) else { continue };
        if m["type"] != "control_response" {
            continue;
        }
        let r = &m["response"];
        if r["subtype"] != "success" {
            break Err("claude refused (not logged in?)".into());
        }
        match r["request_id"].as_str() {
            Some("initialize") => send(&mut stdin, "usage", json!({"subtype":"get_usage","skip_behaviors":true})),
            Some("usage") => {
                let rl = &r["response"]["rate_limits"];
                if r["response"]["rate_limits_available"] != true || rl.is_null() {
                    break Err("not logged in (cch login N)".into());
                }
                break match (window(&rl["five_hour"]), window(&rl["seven_day"])) {
                    (Some(a), Some(b)) => Ok((a, b)),
                    _ => Err("unexpected response".into()),
                };
            }
            _ => {}
        }
    };
    drop(stdin);
    let _ = p.kill();
    let _ = p.wait();
    res
}

/* ---------------- usage cache: ~/.cache/cch/usage.json ---------------- */

fn cache_file() -> PathBuf {
    xdg("XDG_CACHE_HOME", ".cache").join("cch/usage.json")
}

fn cache_update(results: &[(u32, (Window, Window))]) {
    let mut m = match read_json(&cache_file()) {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    };
    for (n, ((h5, _), (d7, _))) in results {
        m.insert(n.to_string(), json!({"five_hour": h5, "seven_day": d7, "at": now_ms()}));
    }
    let _ = serde_json::to_vec(&m).map(|b| write_atomic(&cache_file(), &b));
}

/* ---------------- dates ---------------- */

/// "2026-11-27T16:50:00.385Z" or "+00:00" -> epoch ms
fn iso_ms(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    let num = |i: usize, n: usize| s.get(i..i + n)?.parse::<i64>().ok();
    let (y, mo, d, h, mi, se) = (num(0, 4)?, num(5, 2)?, num(8, 2)?, num(11, 2)?, num(14, 2)?, num(17, 2)?);
    let mut i = 19;
    let mut ms = 0;
    if b.get(i) == Some(&b'.') {
        let start = i + 1;
        i = start;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        let frac = &s[start..i.min(start + 3)];
        ms = frac.parse::<i64>().unwrap_or(0) * 10_i64.pow(3 - frac.len() as u32);
    }
    let off = match b.get(i) {
        Some(b'+') | Some(b'-') => {
            let sign = if b[i] == b'-' { -1 } else { 1 };
            sign * (num(i + 1, 2)? * 60 + num(i + 4, 2)?) * 60_000
        }
        _ => 0,
    };
    let (yy, mm) = if mo <= 2 { (y - 1, mo + 9) } else { (y, mo - 3) };
    let era = yy.div_euclid(400);
    let yoe = yy - era * 400;
    let doy = (153 * mm + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(days * 86_400_000 + ((h * 60 + mi) * 60 + se) * 1000 + ms - off)
}

/// Time until `ms`: "12min", "2h13", "3d4h"; "now" if already past.
fn until(ms: i64) -> String {
    let m = (ms - now_ms()) / 60_000;
    match m {
        ..=0 => "now".into(),
        1..60 => format!("{m}min"),
        60..1440 => format!("{}h{:02}", m / 60, m % 60),
        _ => format!("{}d{}h", m / 1440, m % 1440 / 60),
    }
}

/// Local time as HH:MM:SS.
fn local_time() -> String {
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        format!("{:02}:{:02}:{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec)
    }
}

/* ---------------- looks: the hermit crab of cch (= conch), colors, animation ---------------- */

/// Animation frames of the crab (two pixels per terminal row). W eye, E pupil, O/o body.
const CRAB: &[&[&str]] = &[
    &[
        "O.O.........",
        "OoO.........",
        ".O..W..W....",
        ".O..E..E....",
        ".O..o..o..O.",
        ".OOOOOOOOOO.",
        "..OOOOOOOO..",
        "..OoOOOOoO..",
        "...OOOOOO...",
        "..o.o..o.o..",
    ],
    &[
        "............",
        "O.O.........",
        "OoO.W..W....",
        ".O..E..E....",
        ".O..o..o..O.",
        ".OOOOOOOOOO.",
        "..OOOOOOOO..",
        "..OoOOOOoO..",
        "...OOOOOO...",
        ".o.o..o.o...",
    ],
    &[
        "O.O.........",
        "OoO.........",
        ".O..........",
        ".O..E..E....",
        ".O..o..o..O.",
        ".OOOOOOOOOO.",
        "..OOOOOOOO..",
        "..OoOOOOoO..",
        "...OOOOOO...",
        "..o.o..o.o..",
    ],
];
/// The conch the crab stands next to (drawn to its right, two pixel rows higher). It has a face:
/// eyes on rows 4-7 at columns 2 and 9, a mouth on rows 8-9 at columns 4-8.
const CONCH: &[&str] = &[
    ".....bbbbb.....",
    "...bbSSSSSbb...",
    "..bSSsbbbsSSb..",
    ".bSSsbSSSbsSSb.",
    ".bSSsbSbbsSSSb.",
    "bSSSSsbbsSSSSSb",
    "bSSSSSSSSSSSSb.",
    "bSSSSSSSSSSSSb.",
    "bSSSSSSSSSSSb..",
    ".bSSSSSSSSSb...",
    "..bbbbbbbbb....",
    "...............",
];

/// The conch's expressions: each eye 2x2 (top row, bottom row) and the mouth 5 wide (top row, bottom row).
#[derive(Clone, Copy)]
enum Face {
    /// its crab is leaving: worried, eyes on it
    Worried,
    /// a crab is coming
    Peek,
    /// the crab is close
    Near,
    /// the crab moved in
    Joy,
    Blink,
    Calm,
}

/// Each eye is 3 wide and 4 tall (a blank row on top, then three rows of eye, no brows): where the
/// pupil looks, the arches and the mouth carry the feeling. The mouth is 5 wide, two rows.
type Eye = [&'static str; 4];

fn face_art(f: Face) -> (Eye, Eye, &'static str) {
    match f {
        // big pupils glued to the crab on the left, mouth turned down
        Face::Worried => (["SSS", "WWW", "EEW", "EEW"], ["SSS", "WWW", "EEW", "EEW"], ".bbb.b...b"),
        // eyes wide open, looking up and to the left
        Face::Peek => (["SSS", "EEW", "EEW", "WWW"], ["SSS", "EEW", "EEW", "WWW"], "..b....b.."),
        Face::Near => (["SSS", "WWW", "EEW", "EEW"], ["SSS", "WWW", "EEW", "EEW"], "b...b.bbb."),
        // happy arches
        Face::Joy => (["SSS", "SbS", "bSb", "SSS"], ["SSS", "SbS", "bSb", "SSS"], "bbbbb.bbb."),
        Face::Blink => (["SSS", "SSS", "bbb", "SSS"], ["SSS", "SSS", "bbb", "SSS"], "b...b.bbb."),
        Face::Calm => (["SSS", "WWW", "WEW", "WEW"], ["SSS", "WWW", "WEW", "WEW"], "b...b.bbb."),
    }
}

/// Frame order and how long each one stays: wave twice, blink, rest.
const DANCE: &[(usize, u64)] = &[(0, 110), (1, 110), (0, 110), (1, 110), (0, 160), (2, 120), (0, 0)];

const ORANGE: &str = "\x1b[38;2;217;119;87m";
const BOLD_ORANGE: &str = "\x1b[1;38;2;217;119;87m";
const DIM: &str = "\x1b[2m";
const BOLD: &str = "\x1b[1m";
const RESET: &str = "\x1b[0m";

type Rgb = (u8, u8, u8);

/// Body colors for the crab that moves in (the one moving out is always orange).
const CRAB_COLORS: &[Rgb] = &[(86, 156, 214), (106, 190, 110), (170, 120, 220), (230, 190, 80), (230, 120, 170)];
const CRAB_ORANGE: Rgb = (217, 119, 87);

fn shade((r, g, b): Rgb) -> Rgb {
    let d = |c: u8| (c as u16 * 3 / 4) as u8;
    (d(r), d(g), d(b))
}

fn crab_px(c: u8, body: Rgb) -> Option<Rgb> {
    match c {
        b'O' => Some(body),
        b'o' => Some(shade(body)),
        b'E' => Some((28, 28, 32)),
        b'W' => Some((250, 250, 250)),
        _ => None,
    }
}

fn conch_px(c: u8) -> Option<Rgb> {
    match c {
        b'S' => Some((242, 224, 192)),
        b's' => Some((214, 180, 136)),
        b'b' => Some((120, 78, 52)),
        b'E' => Some((28, 28, 32)),
        b'W' => Some((250, 250, 250)),
        _ => None,
    }
}

const CONCH_X: i32 = 17;

/// One picture: a crab frame at column `x` and, optionally, the conch with that face in front of it
/// (a crab "inside" the conch is hidden behind it).
fn scene(crab: &[&str], body: Rgb, x: i32, face: Option<Face>) -> Vec<Vec<Option<Rgb>>> {
    let conch = face.is_some();
    let (w, h) = if conch { (CONCH_X as usize + CONCH[0].len(), CONCH.len()) } else { (crab[0].len(), crab.len()) };
    let mut px = vec![vec![None; w]; h];
    let top = h - crab.len();
    for (y, row) in crab.iter().enumerate() {
        for (i, c) in row.bytes().enumerate() {
            let cx = x + i as i32;
            if cx >= 0 && (cx as usize) < w
                && let Some(p) = crab_px(c, body) {
                    px[top + y][cx as usize] = Some(p);
                }
        }
    }
    if let Some(f) = face {
        let mut art: Vec<Vec<u8>> = CONCH.iter().map(|r| r.bytes().collect()).collect();
        let (left, right) = {
            let (l, r, _) = face_art(f);
            (l, r)
        };
        for (ex, eye) in [(2, left), (9, right)] {
            for (dy, row) in eye.iter().enumerate() {
                for (dx, c) in row.bytes().enumerate() {
                    art[4 + dy][ex + dx] = c;
                }
            }
        }
        let mouth = face_art(f).2;
        for (k, c) in mouth.bytes().enumerate() {
            if c == b'b' {
                art[8 + k / 5][4 + k % 5] = c;
            }
        }
        for (y, row) in art.iter().enumerate() {
            for (i, &c) in row.iter().enumerate() {
                if let Some(p) = conch_px(c) {
                    px[y][CONCH_X as usize + i] = Some(p);
                }
            }
        }
    }
    px
}

/// Colors and drawings only on a terminal, and never with NO_COLOR.
fn fancy(stream_is_tty: bool) -> bool {
    stream_is_tty && env::var_os("NO_COLOR").is_none() && env::var("TERM").map_or(true, |t| t != "dumb")
}

/// Terminal width (columns), 80 when unknown.
fn term_width() -> usize {
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    for fd in [1, 2, 0] {
        if unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, &mut ws) } == 0 && ws.ws_col > 0 {
            return ws.ws_col as usize;
        }
    }
    env::var("COLUMNS").ok().and_then(|c| c.parse().ok()).unwrap_or(80)
}

/// A picture drawn with half blocks: each terminal row holds two pixel rows.
fn render(px: &[Vec<Option<Rgb>>]) -> Vec<String> {
    px.chunks(2)
        .map(|pair| {
            let mut l = String::from("  ");
            for x in 0..pair[0].len() {
                let (t, b) = (pair[0][x], pair.get(1).and_then(|r| r[x]));
                match (t, b) {
                    (None, None) => l.push_str("\x1b[0m "),
                    (Some((r, g, b)), None) => l.push_str(&format!("\x1b[0m\x1b[38;2;{r};{g};{b}m▀")),
                    (None, Some((r, g, b))) => l.push_str(&format!("\x1b[0m\x1b[38;2;{r};{g};{b}m▄")),
                    (Some((r, g, b)), Some((r2, g2, b2))) => {
                        l.push_str(&format!("\x1b[38;2;{r};{g};{b}m\x1b[48;2;{r2};{g2};{b2}m▀"))
                    }
                }
            }
            l + RESET
        })
        .collect()
}

/// The crab on top, waving and blinking for a moment, then the title below it.
fn banner() {
    let out = io::stdout();
    if !fancy(out.is_terminal()) {
        println!("cch {VERSION}");
        return;
    }
    // a new crab color each time
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.subsec_nanos()) as usize;
    let newcomer = CRAB_COLORS[nanos % CRAB_COLORS.len()];
    // with room: the orange crab leaves the conch and walks away, another one walks in and settles;
    // in narrow terminals just the crab waving; nothing below that
    let w = term_width();
    let mut shots: Vec<(Vec<Vec<Option<Rgb>>>, u64)> = Vec::new();
    if w >= 34 {
        let rest = 9; // peeking out of the conch
        use Face::*;
        shots.push((scene(CRAB[0], CRAB_ORANGE, rest, Some(Calm)), 300));
        // the conch worries as its crab walks away, peeks at the new one coming, and is glad when it moves in
        for k in 1..=11i32 {
            shots.push((scene(CRAB[(k % 2) as usize], CRAB_ORANGE, rest - 2 * k, Some(Worried)), 45));
        }
        shots.push((scene(CRAB[0], CRAB_ORANGE, -40, Some(Worried)), 250));
        for k in 0..=11i32 {
            let f = if k < 6 { Peek } else { Near };
            shots.push((scene(CRAB[(k % 2) as usize], newcomer, -13 + 2 * k, Some(f)), 45));
        }
        for &(f, ms) in DANCE.iter().skip(4) {
            shots.push((scene(CRAB[f], newcomer, rest, Some(Joy)), ms));
        }
        shots.push((scene(CRAB[0], newcomer, rest, Some(Joy)), 250));
        shots.push((scene(CRAB[2], newcomer, rest, Some(Blink)), 120));
        shots.push((scene(CRAB[0], newcomer, rest, Some(Calm)), 0));
    } else if w >= 16 {
        for &(f, ms) in DANCE {
            shots.push((scene(CRAB[f], newcomer, 0, None), ms));
        }
    }
    if !shots.is_empty() {
        let rows = shots[0].0.len().div_ceil(2);
        let mut o = out.lock();
        let _ = write!(o, "\x1b[?25l"); // hide the cursor while it plays
        for (i, (px, ms)) in shots.iter().enumerate() {
            if i > 0 {
                let _ = write!(o, "\x1b[{rows}A");
            }
            for l in render(px) {
                let _ = writeln!(o, "{l}\x1b[K");
            }
            let _ = o.flush();
            thread::sleep(Duration::from_millis(*ms));
        }
        let _ = write!(o, "\x1b[?25h");
    }
    let (r, g, b) = newcomer;
    // the name spelled out: c(on)ch
    println!("  {BOLD_ORANGE}c{RESET}{DIM}on{RESET}{BOLD_ORANGE}ch{RESET}  {DIM}{VERSION}{RESET}");
    println!("  same shell, \x1b[38;2;{r};{g};{b}manother crab{RESET}");
}

/// The conch as a square sprite (so it can turn in place), with the given face.
fn conch_square(face: Face) -> Vec<Vec<Option<Rgb>>> {
    let n = CONCH[0].len();
    let full = scene(&[], CRAB_ORANGE, 0, Some(face));
    let mut sq = vec![vec![None; n]; n];
    let y0 = (n - full.len()) / 2;
    for (y, row) in full.iter().enumerate() {
        for x in 0..n {
            sq[y0 + y][x] = row[CONCH_X as usize + x];
        }
    }
    sq
}

fn rotate_cw(px: &[Vec<Option<Rgb>>]) -> Vec<Vec<Option<Rgb>>> {
    let n = px.len();
    (0..n).map(|y| (0..n).map(|x| px[n - 1 - x][y]).collect()).collect()
}

/// `cch roll`: the conch rolls across the terminal, a quarter turn every few steps, and stops upright and glad.
fn roll() -> ExitCode {
    let out = io::stdout();
    if !fancy(out.is_terminal()) {
        println!("the conch rolls away");
        return ExitCode::SUCCESS;
    }
    let n = CONCH[0].len();
    let span = term_width().saturating_sub(n + 4).clamp(8, 60);
    let turns: Vec<_> = {
        let mut v = vec![conch_square(Face::Calm)];
        for _ in 0..3 {
            v.push(rotate_cw(v.last().unwrap()));
        }
        v
    };
    let glad = conch_square(Face::Joy);
    let mut o = out.lock();
    let _ = write!(o, "\x1b[?25l");
    let rows = n.div_ceil(2);
    let mut first = true;
    // a quarter turn every 12 pixels: about what a wheel this size covers
    for x in (0..=span).step_by(2) {
        let sprite = if x == span { &glad } else { &turns[(x / 12) % 4] };
        let mut px = vec![vec![None; n + span]; n];
        for (y, row) in sprite.iter().enumerate() {
            for (i, c) in row.iter().enumerate() {
                px[y][x + i] = *c;
            }
        }
        if !first {
            let _ = write!(o, "\x1b[{rows}A");
        }
        first = false;
        for l in render(&px) {
            let _ = writeln!(o, "{l}\x1b[K");
        }
        let _ = o.flush();
        thread::sleep(Duration::from_millis(if x == span { 0 } else { 45 }));
    }
    let _ = write!(o, "\x1b[?25h");
    ExitCode::SUCCESS
}

/// The help with commands in orange and descriptions dimmed.
fn print_help() {
    if !fancy(io::stdout().is_terminal()) {
        println!("{HELP}");
        return;
    }
    banner();
    println!();
    const COL: usize = 25;
    for (i, line) in HELP.lines().enumerate() {
        if i == 0 {
            // the first line is a plain title; the crab already showed the name
            println!("  {BOLD}{}{RESET}", line.trim_start_matches("cch - "));
        } else if line.len() > COL && line.is_char_boundary(COL) && !line[..COL].trim().is_empty() && line[..COL].ends_with("  ") {
            println!("{ORANGE}{}{RESET}{}", &line[..COL], line[COL..].replace('(', &format!("{DIM}(")).replace(')', &format!("){RESET}")));
        } else if line.starts_with("  cch") {
            println!("{ORANGE}{line}{RESET}");
        } else {
            println!("{DIM}{line}{RESET}");
        }
    }
}

/// Spinner on stderr while `work` runs (only on a terminal): the crab scuttles back and forth.
fn with_spinner<T>(msg: &str, work: impl FnOnce() -> T) -> T {
    if !fancy(io::stderr().is_terminal()) {
        return work();
    }
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let s2 = stop.clone();
    let msg = msg.to_string();
    let h = thread::spawn(move || {
        const TRACK: usize = 6;
        let mut i = 0usize;
        while !s2.load(std::sync::atomic::Ordering::Relaxed) {
            let pos = if (i / TRACK).is_multiple_of(2) { i % TRACK } else { TRACK - 1 - i % TRACK };
            let legs = if i.is_multiple_of(2) { "▚▞" } else { "▞▚" };
            eprint!("\r\x1b[2K{}{ORANGE}{legs}{RESET}{}  {DIM}{msg}{RESET}", " ".repeat(pos), " ".repeat(TRACK - pos));
            i += 1;
            thread::sleep(Duration::from_millis(120));
        }
        eprint!("\r\x1b[2K");
    });
    let r = work();
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = h.join();
    r
}

/// A 5-cell bar for a percentage.
fn bar(pct: f64) -> String {
    let full = ((pct / 20.0).round() as usize).min(5);
    "▰".repeat(full) + &"▱".repeat(5 - full)
}

/* ---------------- commands ---------------- */

fn color(pct: f64, tty: bool) -> (&'static str, &'static str) {
    if !tty {
        return ("", "");
    }
    let c = if pct >= 85.0 { "\x1b[31m" } else if pct >= 60.0 { "\x1b[33m" } else { "\x1b[32m" };
    (c, "\x1b[0m")
}

/// One round of the usage table. Returns false if there are no accounts.
/// Usage of every account, asked in parallel.
fn query_all(accounts: &Accounts) -> Vec<(u32, Result<(Window, Window), String>)> {
    let jobs: Vec<_> = accounts
        .iter()
        .map(|(&n, a)| {
            let d = a.dir.clone();
            (n, thread::spawn(move || query(&d)))
        })
        .collect();
    with_spinner(&format!("checking {} account(s)…", accounts.len()), || {
        jobs.into_iter().map(|(n, h)| (n, h.join().unwrap_or_else(|_| Err("failed".into())))).collect()
    })
}

/// The account with the most room: the one whose fuller window (5h or 7d) is the emptiest; ties go to
/// the emptier 5h window. Accounts that failed or are at 100% in either window are skipped.
fn pick_auto(results: &[(u32, Result<(Window, Window), String>)]) -> Option<(u32, f64, f64)> {
    results
        .iter()
        .filter_map(|(n, r)| r.as_ref().ok().map(|((h5, _), (d7, _))| (*n, *h5, *d7)))
        .filter(|&(_, h5, d7)| h5 < 100.0 && d7 < 100.0)
        .min_by(|a, b| a.1.max(a.2).total_cmp(&b.1.max(b.2)).then(a.1.total_cmp(&b.1)))
}

fn auto(args: &[String]) -> ExitCode {
    let accounts = load();
    if accounts.is_empty() {
        return erro("no accounts registered (cch add 1)");
    }
    let rest = match target(&accounts, args) {
        Ok((Some(_), _)) => return erro("cch auto picks the account itself: cch auto [MODEL] [options]"),
        Ok((None, rest)) => rest,
        Err(e) => return erro(&e),
    };
    let results = query_all(&accounts);
    let ok: Vec<_> = results.iter().filter(|(_, r)| r.is_ok()).map(|(n, r)| (*n, r.clone())).collect();
    cache_update(&ok.iter().map(|(n, r)| (*n, r.clone().unwrap())).collect::<Vec<_>>());
    let Some((n, h5, d7)) = pick_auto(&results) else {
        return erro("no account has room left (cch usage)");
    };
    eprintln!("cch auto: account {} has the most room (5h {}% · 7d {}%)", label(&accounts, n), h5.round(), d7.round());
    open(Some(n), &rest)
}

fn usage_once(accounts: &Accounts, tty: bool) -> bool {
    let done = query_all(accounts);
    let def = default_account();
    let wname = accounts.values().filter_map(|a| a.name.as_ref()).map(|s| s.len()).max().unwrap_or(0).max(4);
    let fancy = fancy(tty);
    // the e-mail column shrinks to fit the terminal (the rest of a row takes about 60 columns)
    let wmail = term_width().saturating_sub(62 + wname).clamp(12, 34);
    let (h, z) = if fancy { (DIM, RESET) } else { ("", "") };
    let wcell = if fancy { 17 } else { 16 };
    println!("{h}   {:>2}  {:<wname$}  {:<wmail$} {:>wcell$}  {:>wcell$}  login{z}", "no", "name", "account", "5 hours", "7 days");
    let mut results = Vec::new();
    for (n, r) in done {
        let a = &accounts[&n];
        let mark = match (def == Some(n), fancy) {
            (true, true) => format!("{ORANGE}*{RESET}"),
            (true, false) => "*".into(),
            _ => " ".into(),
        };
        let validity = match login(&a.dir) {
            Some(l) if l.expires > now_ms() => format!("ok, {}", until(l.expires)),
            Some(_) => "expired".into(),
            None => "no login".into(),
        };
        let mut who = email(&a.dir);
        if who.chars().count() > wmail {
            who = who.chars().take(wmail - 1).collect::<String>() + "…";
        }
        let name = a.name.as_deref().unwrap_or("");
        let col = |(u, t): Window| {
            let (c, z) = color(u, tty && fancy);
            let reset = t.map(until).unwrap_or_default();
            if fancy {
                format!("{c}{} {:>3}%{z} {DIM}{reset:>6}{RESET}", bar(u), u.round() as i64)
            } else {
                format!("{:>16}", format!("{:>3}% {:>9}", u.round() as i64, t.map(|t| format!("resets {}", until(t))).unwrap_or_default()))
            }
        };
        match r {
            Ok(r) => {
                println!(" {mark} {n:>2}  {name:<wname$}  {who:<wmail$} {}  {}  {validity}", col(r.0), col(r.1));
                results.push((n, r));
            }
            Err(e) => println!(" {mark} {n:>2}  {name:<wname$}  {who:<wmail$} error: {e}"),
        }
    }
    cache_update(&results);
    if def.is_none() {
        println!("\nno default account in this Claude dir (cch use N)");
    }
    true
}

fn usage(watch: bool) -> ExitCode {
    let accounts = load();
    if accounts.is_empty() {
        return erro("no accounts registered (cch add 1)");
    }
    let tty = io::stdout().is_terminal();
    if !watch {
        usage_once(&accounts, tty);
        return ExitCode::SUCCESS;
    }
    loop {
        let accounts = load();
        print!("\x1b[2J\x1b[H");
        let _ = io::stdout().flush();
        usage_once(&accounts, tty);
        println!("\nupdated {} · every {WATCH_SECS}s · Ctrl+C to quit", local_time());
        let _ = io::stdout().flush();
        thread::sleep(Duration::from_secs(WATCH_SECS));
    }
}

fn account_dir(accounts: &Accounts, n: u32) -> PathBuf {
    accounts[&n].dir.clone()
}

fn open(n: Option<u32>, args: &[String]) -> ExitCode {
    // -m/--message "text" becomes the chat's initial prompt (positional, at the end)
    let mut rest = Vec::new();
    let mut msg = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-m" | "--message" => match it.next() {
                Some(m) => msg = Some(m.clone()),
                None => return erro("-m needs a message: cch -m \"text\""),
            },
            _ => rest.push(a.clone()),
        }
    }
    if let Some(m) = msg {
        rest.push(m);
    }

    let base = claude_dir();
    let Some(n) = n.or_else(default_account) else {
        // no account chosen: claude with the Claude dir's own login
        return run(Command::new(claude_bin()).args(&rest).env("CLAUDE_CONFIG_DIR", &base).env_remove(HOME_ENV));
    };
    let accounts = load();
    if !accounts.contains_key(&n) {
        return erro(&format!("account {n} is not registered (cch add {n})"));
    }
    let dir = account_dir(&accounts, n);
    let Some(l) = login(&dir) else {
        return erro(&format!("account {n} has no login (cch login {n})"));
    };
    if let Err(e) = link_shared(&dir, &base) {
        return erro(&format!("could not share the conversations of {} with account {n}: {e}", base.display()));
    }
    if let Err(e) = sync_settings(&accounts, n, &base) {
        eprintln!("cch: could not sync folder trust and MCP servers with account {n}: {e}");
    }
    // claude itself refreshes an expired login on start and keeps it fresh during the chat
    let state = if l.expires > now_ms() { format!("login valid for {}", until(l.expires)) } else { "login will be refreshed".into() };
    if fancy(io::stderr().is_terminal()) {
        // a small crab (orange) moving into the account's shell
        eprintln!(
            "\x1b[38;2;217;119;87m▚▞\x1b[0m \x1b[1maccount {}\x1b[0m \x1b[2m{} · {state}\x1b[0m",
            label(&accounts, n),
            email(&dir)
        );
    } else {
        eprintln!("cch: account {} ({}), {state}", label(&accounts, n), email(&dir));
    }
    run(claude_for(&dir).args(&rest).env(HOME_ENV, &base))
}

/// Runs claude as a child: cch ignores Ctrl+C (it belongs to claude) and returns its exit code.
fn run(cmd: &mut Command) -> ExitCode {
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_IGN);
        libc::signal(libc::SIGQUIT, libc::SIG_IGN);
        cmd.pre_exec(|| {
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            libc::signal(libc::SIGQUIT, libc::SIG_DFL);
            Ok(())
        });
    }
    let r = cmd.status();
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_DFL);
        libc::signal(libc::SIGQUIT, libc::SIG_DFL);
    }
    match r {
        Ok(s) => ExitCode::from(s.code().unwrap_or(1).clamp(0, 255) as u8),
        Err(e) => erro(&format!("could not run `{}`: {e}", claude_bin())),
    }
}

fn use_account(arg: Option<&str>) -> ExitCode {
    let file = claude_dir().join(".cch-account");
    let r = match arg {
        Some(s) => {
            let accounts = load();
            match resolve(&accounts, s) {
                Ok(n) => write_atomic(&file, format!("{n}\n").as_bytes())
                    .map(|_| println!("default account: {} ({})", label(&accounts, n), email(&accounts[&n].dir))),
                Err(e) => return erro(&e),
            }
        }
        None => {
            // also drop the old file name
            let _ = fs::remove_file(claude_dir().join(".cnh-account"));
            let _ = fs::remove_file(claude_dir().join(".cct-account"));
            let _ = fs::remove_file(claude_dir().join(".cct-conta"));
            match fs::remove_file(&file) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                _ => Ok(println!("no default account: claude uses its own login")),
            }
        }
    };
    r.map_or_else(|e| erro(&e.to_string()), |_| ExitCode::SUCCESS)
}

fn do_login(n: u32, dir: &Path) -> bool {
    println!("logging in account {n} at {} - follow the link claude shows", dir.display());
    let ok = claude_for(dir).args(["auth", "login", "--claudeai"]).status().is_ok_and(|s| s.success());
    ok && login(dir).is_some()
}

/// `cch add N [-n alias] [dir]`
fn add(args: &[String]) -> ExitCode {
    let Some(n) = args.first().and_then(|s| s.parse::<u32>().ok()).filter(|&n| n > 0) else {
        return erro("usage: cch add N [-n alias] [dir]");
    };
    let (mut name, mut dir) = (None, None);
    let mut it = args[1..].iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--name" | "-n" => match it.next() {
                Some(v) => name = Some(v.clone()),
                None => return erro("--name needs a value"),
            },
            _ if dir.is_none() => dir = Some(a.clone()),
            _ => return erro("usage: cch add N [-n alias] [dir]"),
        }
    }
    let mut accounts = load();
    if let Some(a) = accounts.get(&n) {
        return erro(&format!("account {n} already exists ({}); to redo the login: cch login {n}", a.dir.display()));
    }
    if let Some(name) = &name
        && let Err(e) = check_alias(&accounts, n, name) {
            return erro(&e);
        }
    let dir = dir.map(PathBuf::from).unwrap_or_else(|| xdg("XDG_DATA_HOME", ".local/share").join(format!("cch/accounts/{n}")));
    if let Err(e) = fs::create_dir_all(&dir) {
        return erro(&format!("could not create {}: {e}", dir.display()));
    }
    if login(&dir).is_none() && !do_login(n, &dir) {
        return erro("the login did not finish; nothing was registered");
    }
    accounts.insert(n, Account { dir: dir.clone(), name });
    if let Err(e) = save(&accounts) {
        return erro(&e.to_string());
    }
    println!("account {} registered: {} ({})", label(&accounts, n), email(&dir), dir.display());
    ExitCode::SUCCESS
}

fn relogin(s: &str) -> ExitCode {
    let accounts = load();
    match resolve(&accounts, s) {
        Ok(n) if do_login(n, &accounts[&n].dir) => {
            println!("login of account {} done: {}", label(&accounts, n), email(&accounts[&n].dir));
            ExitCode::SUCCESS
        }
        Ok(_) => erro("the login did not finish"),
        Err(e) => erro(&e),
    }
}

fn remove(s: &str) -> ExitCode {
    let mut accounts = load();
    let n = match resolve(&accounts, s) {
        Ok(n) => n,
        Err(e) => return erro(&e),
    };
    let lbl = label(&accounts, n);
    let a = accounts.remove(&n).unwrap();
    match save(&accounts) {
        Ok(()) => {
            println!("account {lbl} removed from the registry (the dir {} is kept)", a.dir.display());
            ExitCode::SUCCESS
        }
        Err(e) => erro(&e.to_string()),
    }
}

/// `cch name ACCH NAME` / `cch name ACCH -`
fn set_name(acch: &str, name: &str) -> ExitCode {
    let mut accounts = load();
    let n = match resolve(&accounts, acch) {
        Ok(n) => n,
        Err(e) => return erro(&e),
    };
    let new = (name != "-").then(|| name.to_string());
    if let Some(v) = &new
        && let Err(e) = check_alias(&accounts, n, v) {
            return erro(&e);
        }
    accounts.get_mut(&n).unwrap().name = new.clone();
    if let Err(e) = save(&accounts) {
        return erro(&e.to_string());
    }
    match new {
        Some(v) => println!("account {n} is now called \"{v}\""),
        None => println!("alias of account {n} removed"),
    }
    ExitCode::SUCCESS
}

/// `cch sync`: links and settings of every account, as opening each one would do.
fn sync() -> ExitCode {
    let accounts = load();
    if accounts.is_empty() {
        return erro("no accounts registered (cch add 1)");
    }
    let base = claude_dir();
    let mut failed = false;
    for &n in accounts.keys() {
        let dir = account_dir(&accounts, n);
        let r = link_shared(&dir, &base).and_then(|_| sync_settings(&accounts, n, &base));
        match r {
            Ok(()) => println!("account {}: ok", label(&accounts, n)),
            Err(e) => {
                failed = true;
                println!("account {}: {e}", label(&accounts, n));
            }
        }
    }
    println!("shared with {} (chats already open pick up new MCP servers when restarted)", base.display());
    if failed { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

/// "name" or "name (folder)" for an MCP key of mcp_names.
fn mcp_label(key: &str) -> String {
    match key.split_once('\t') {
        Some((path, name)) => {
            let h = home();
            let short = Path::new(path).strip_prefix(&h).map(|p| format!("~/{}", p.display())).unwrap_or_else(|_| path.to_string());
            format!("{name} ({short})")
        }
        None => key.to_string(),
    }
}

/// `cch mcp`: every MCP server and which accounts (and the Claude dir in use) have it.
fn mcp() -> ExitCode {
    let accounts = load();
    let base = claude_dir();
    let tty = fancy(io::stdout().is_terminal());
    let bnames = read_json(&claude_json(&base)).map(|v| mcp_names(&v)).unwrap_or_default();
    let cols: Vec<(String, BTreeSet<String>)> = accounts
        .iter()
        .map(|(n, a)| (n.to_string(), read_json(&a.dir.join(".claude.json")).map(|v| mcp_names(&v)).unwrap_or_default()))
        .collect();
    let all: BTreeSet<&String> = bnames.iter().chain(cols.iter().flat_map(|(_, s)| s)).collect();
    if all.is_empty() {
        println!("no MCP servers in {} or in any account", base.display());
        return ExitCode::SUCCESS;
    }
    let labels: Vec<String> = all.iter().map(|k| mcp_label(k)).collect();
    let w = labels.iter().map(|l| l.chars().count()).max().unwrap_or(4).max(10);
    let (h, z) = if tty { (DIM, RESET) } else { ("", "") };
    let head: String = cols.iter().map(|(n, _)| format!(" {n:>3}")).collect();
    println!("{h}{:<w$}  base{head}{z}", "MCP server");
    let mut missing = false;
    for (k, l) in all.iter().zip(&labels) {
        let mark = |has: bool| match (has, tty) {
            (true, true) => "\x1b[32m✓\x1b[0m",
            (true, false) => "x",
            (false, true) => "\x1b[31m·\x1b[0m",
            (false, false) => "-",
        };
        let row: String = cols.iter().map(|(_, s)| format!("   {}", mark(s.contains(*k)))).collect();
        missing |= !bnames.contains(*k) || cols.iter().any(|(_, s)| !s.contains(*k));
        println!("{l:<w$}     {}{row}", mark(bnames.contains(*k)));
    }
    println!("{h}base = {}{z}", base.display());
    if missing {
        println!("not on every account yet: they get it the next time cch opens them, or now with `cch sync`");
    }
    ExitCode::SUCCESS
}

/// `cch doctor [--fix]`: checks claude, the registry, logins, shared links and MCP servers.
fn doctor(args: &[String]) -> ExitCode {
    let fix = args.iter().any(|a| a == "--fix");
    let tty = fancy(io::stdout().is_terminal());
    let (ok, warn, bad) = if tty { ("\x1b[32m✓\x1b[0m", "\x1b[33m!\x1b[0m", "\x1b[31m✗\x1b[0m") } else { ("ok  ", "warn", "FAIL") };
    let mut problems = 0;
    let mut fixable = 0;
    match Command::new(claude_bin()).arg("--version").output() {
        Ok(o) if o.status.success() => println!("{ok} claude {}", String::from_utf8_lossy(&o.stdout).trim()),
        _ => {
            problems += 1;
            println!("{bad} `{}` not found or not working: install Claude Code or set CCH_CLAUDE", claude_bin());
        }
    }
    let accounts = load();
    let base = claude_dir();
    println!("{ok} Claude dir in use: {}", base.display());
    if accounts.is_empty() {
        println!("{bad} no accounts registered (cch add 1)");
        return ExitCode::FAILURE;
    }
    match default_account() {
        Some(d) if !accounts.contains_key(&d) => {
            problems += 1;
            println!("{bad} default account {d} is not registered (cch use N or cch unset)");
        }
        Some(d) => println!("{ok} default account: {}", label(&accounts, d)),
        None => println!("{warn} no default account here (cch use N); plain `cch` opens claude's own login"),
    }
    let bjson = read_json(&claude_json(&base)).unwrap_or_else(|| json!({}));
    for (&n, a) in &accounts {
        let l = label(&accounts, n);
        if !a.dir.is_dir() {
            problems += 1;
            println!("{bad} account {l}: dir {} is missing (cch remove {n}, then cch add {n})", a.dir.display());
            continue;
        }
        match login(&a.dir) {
            None => {
                problems += 1;
                println!("{bad} account {l}: no login (cch login {n})");
                continue;
            }
            Some(_) => println!("{ok} account {l}: {}", email(&a.dir)),
        }
        if same_dir(&a.dir, &base) {
            continue;
        }
        // shared entries: a real file/dir instead of a link, or a link to another Claude dir
        let mut unlinked = Vec::new();
        let mut elsewhere = false;
        for name in SHARED {
            let link = a.dir.join(name);
            match fs::symlink_metadata(&link) {
                Ok(m) if m.file_type().is_symlink() => elsewhere |= fs::read_link(&link).is_ok_and(|t| t != base.join(name)),
                Ok(_) => unlinked.push(*name),
                Err(_) if base.join(name).exists() => unlinked.push(*name),
                Err(_) => {}
            }
        }
        if !unlinked.is_empty() {
            problems += 1;
            fixable += 1;
            println!("{bad}   not shared yet: {} (opening it with cch or `cch doctor --fix` links them)", unlinked.join(", "));
        } else if elsewhere {
            println!("{warn}   linked to another Claude dir; relinked here the next time cch opens it");
        }
        // MCP servers: what a sync would change
        if let Some(mut aj) = read_json(&a.dir.join(".claude.json")) {
            let mut bj = bjson.clone();
            let mut seen = load_seen(&a.dir, &base);
            sync_mcp(&mut aj, &mut bj, &mut seen, true);
            merge_settings(&bj, &mut aj);
            let (an, bn) = (mcp_names(&aj), mcp_names(&bj));
            let now = read_json(&a.dir.join(".claude.json")).map(|v| mcp_names(&v)).unwrap_or_default();
            let mut diff: Vec<String> = an.symmetric_difference(&now).chain(bn.symmetric_difference(&mcp_names(&bjson))).map(|k| mcp_label(k)).collect();
            diff.sort();
            diff.dedup();
            if !diff.is_empty() {
                problems += 1;
                fixable += 1;
                println!("{bad}   MCP servers out of sync: {} (`cch sync` or `cch doctor --fix`)", diff.join(", "));
            }
        }
    }
    if fix && fixable > 0 {
        println!();
        return sync();
    }
    if problems == 0 {
        println!("\nall good");
        ExitCode::SUCCESS
    } else {
        println!("\n{problems} problem(s){}", if fixable > 0 && !fix { "; `cch doctor --fix` repairs the sync ones" } else { "" });
        ExitCode::FAILURE
    }
}

/* ---------------- the Claude Code mod (mod/ in the repo, built into the binary) ---------------- */

/// The mod's files, as a local marketplace: `<dir>/.claude-plugin/marketplace.json` + `<dir>/cch/...`.
const MOD_FILES: &[(&str, &str)] = &[
    (".claude-plugin/marketplace.json", r#"{ "name": "cch", "owner": { "name": "campos2504" }, "plugins": [{ "name": "cch", "source": "./cch" }] }
"#),
    ("cch/.claude-plugin/plugin.json", include_str!("../mod/.claude-plugin/plugin.json")),
    ("cch/hooks/hooks.json", include_str!("../mod/hooks/hooks.json")),
    ("cch/hooks/register.tsx", include_str!("../mod/hooks/register.tsx")),
    ("cch/types/index.d.ts", include_str!("../mod/types/index.d.ts")),
    ("cch/README.md", include_str!("../mod/README.md")),
];

fn mod_dir() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share").join("cch/marketplace")
}

/// claude, for the Claude dir in use (its plugins/ and settings.json are shared with every account).
fn claude_here() -> Command {
    let mut c = Command::new(claude_bin());
    c.env("CLAUDE_CONFIG_DIR", claude_dir()).env_remove(HOME_ENV);
    c
}

fn quiet(cmd: &mut Command) -> Result<(), String> {
    match cmd.output() {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => Err(format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)).trim().to_string()),
        Err(e) => Err(format!("could not run `{}`: {e}", claude_bin())),
    }
}

/// `cch mod install|uninstall`. Installing again updates the mod to this version of cch.
fn mod_cmd(sub: Option<&str>) -> ExitCode {
    let dir = mod_dir();
    match sub {
        Some("install" | "update") => {
            for (rel, text) in MOD_FILES {
                if let Err(e) = write_atomic(&dir.join(rel), text.as_bytes()) {
                    return erro(&format!("could not write {}: {e}", dir.join(rel).display()));
                }
            }
            // a marketplace that is a folder is read from the folder itself: rewriting it updates the mod
            let _ = quiet(claude_here().args(["plugin", "marketplace", "add"]).arg(&dir));
            let _ = quiet(claude_here().args(["plugin", "marketplace", "update", "cch"]));
            if let Err(e) = quiet(claude_here().args(["plugin", "install", "cch@cch"])) {
                return erro(&format!("claude could not install the mod: {e}"));
            }
            let (o, d, z) = if fancy(io::stdout().is_terminal()) { (BOLD_ORANGE, DIM, RESET) } else { ("", "", "") };
            println!("{o}▚▞{z} the crab packed its things for Claude Code {d}(mod {VERSION}, shared by every account){z}");
            println!("   open a chat with {o}cch{z} and it walks into its shell above the prompt; {o}/conch{z} looks around every shell");
            println!("   {d}a chat already open: /reload-plugins · run this again after upgrading cch · cch mod uninstall removes it{z}");
            ExitCode::SUCCESS
        }
        Some("uninstall" | "remove") => {
            let r = quiet(claude_here().args(["plugin", "uninstall", "cch@cch"]));
            let _ = quiet(claude_here().args(["plugin", "marketplace", "remove", "cch"]));
            let _ = fs::remove_dir_all(&dir);
            match r {
                Ok(()) => {
                    println!("cch mod removed");
                    ExitCode::SUCCESS
                }
                Err(e) => erro(&format!("claude could not uninstall the mod: {e}")),
            }
        }
        _ => erro("usage: cch mod install|uninstall"),
    }
}

fn erro(m: &str) -> ExitCode {
    eprintln!("cch: {m}");
    ExitCode::FAILURE
}

/* ---------------- shell completion ---------------- */

/// Completion description: "user@x.com · 5h 10% · 7d 2%", with "(Nm ago)" when the cache is stale.
fn describe(email: &str, cached: Option<(f64, f64, i64)>, now: i64) -> String {
    let Some((h5, d7, at)) = cached else { return email.to_string() };
    let mut s = format!("{email} · 5h {}% · 7d {}%", h5.round() as i64, d7.round() as i64);
    if now - at > STALE_MS {
        s += &format!(" ({}m ago)", (now - at) / 60_000);
    }
    s
}

/// Fish-style candidates ("value\tdescription"), from files only (never calls claude).
fn complete(only_accounts: bool) {
    let accounts = load();
    let cache = read_json(&cache_file()).unwrap_or(Value::Null);
    let now = now_ms();
    let mut out = String::new();
    if !only_accounts {
        for (s, d) in SUBS.iter().copied().chain(MODELS.iter().map(|&(m, _, d)| (m, d))) {
            out += &format!("{s}\t{d}\n");
        }
    }
    for (n, a) in &accounts {
        let c = &cache[n.to_string()];
        let cached = (|| Some((c["five_hour"].as_f64()?, c["seven_day"].as_f64()?, c["at"].as_i64()?)))();
        let d = describe(&email(&a.dir), cached, now);
        out += &format!("{n}\t{d}\n");
        if let Some(name) = &a.name {
            out += &format!("{name}\t{d}\n");
        }
    }
    print!("{out}");
}

const FISH: &str = r#"# cch completion for fish: cch completion fish | source
complete -c cch -f
complete -c cch -n '__fish_use_subcommand' -a '(cch __complete)'
complete -c cch -n '__fish_seen_subcommand_from use login remove name; and __fish_is_nth_token 2' -a '(cch __complete accounts)'
complete -c cch -n '__fish_seen_subcommand_from add' -F
complete -c cch -n '__fish_seen_subcommand_from completion; and __fish_is_nth_token 2' -a 'fish bash zsh'
complete -c cch -n '__fish_is_nth_token 2; and not __fish_seen_subcommand_from use login remove name add completion usage sync mcp doctor roll mod unset version upgrade help' -a 'opus sonnet haiku fable'
complete -c cch -n '__fish_seen_subcommand_from mod; and __fish_is_nth_token 2' -a 'install uninstall'
complete -c cch -n '__fish_seen_subcommand_from doctor' -l fix -d 'repair what can be repaired'
complete -c cch -o os -d 'model: Opus'
complete -c cch -o st -d 'model: Sonnet'
complete -c cch -o hu -d 'model: Haiku'
complete -c cch -o fe -d 'model: Fable'
complete -c cch -s m -l message -r -d 'open the chat sending this message'
complete -c cch -s w -l watch -d 'watch usage, refresh every 60s'
complete -c cch -l usage -d 'show usage of all accounts'
complete -c cch -s u -l upgrade -d 'upgrade to the latest release'
complete -c cch -s v -l version -d 'print the version'
complete -c cch -s h -l help -d 'show help'
complete -c cch -s c -l continue -d 'continue the last conversation'
complete -c cch -s r -l resume -d 'resume a conversation'
complete -c cch -l model -r -d 'model to use'
"#;

const BASH: &str = r#"# cch completion for bash: eval "$(cch completion bash)"
_cch() {
  local cur=${COMP_WORDS[COMP_CWORD]} prev=${COMP_WORDS[COMP_CWORD-1]} sub=${COMP_WORDS[1]}
  COMPREPLY=()
  case $prev in -m|--message|--model) return;; esac
  if [[ $cur == -* ]]; then
    COMPREPLY=($(compgen -W "-os -st -hu -fe -m --message -w --watch --usage -u --upgrade -v --version -h --help -c --continue -r --resume --model" -- "$cur"))
  elif [[ $COMP_CWORD -eq 1 ]]; then
    COMPREPLY=($(compgen -W "$(cch __complete | cut -f1)" -- "$cur"))
  elif [[ $COMP_CWORD -eq 2 ]]; then
    case $sub in
      use|login|remove|name) COMPREPLY=($(compgen -W "$(cch __complete accounts | cut -f1)" -- "$cur"));;
      completion) COMPREPLY=($(compgen -W "fish bash zsh" -- "$cur"));;
      add) compopt -o dirnames 2>/dev/null;;
      doctor) COMPREPLY=($(compgen -W "--fix" -- "$cur"));;
      mod) COMPREPLY=($(compgen -W "install uninstall" -- "$cur"));;
      usage|sync|mcp|unset|version|upgrade|help) ;;
      *) COMPREPLY=($(compgen -W "opus sonnet haiku fable" -- "$cur"));;
    esac
  elif [[ $sub == add ]]; then
    compopt -o dirnames 2>/dev/null
    COMPREPLY=($(compgen -d -- "$cur"))
  fi
}
complete -F _cch cch
"#;

const ZSH: &str = r#"# cch completion for zsh: eval "$(cch completion zsh)"  (after compinit)
_cch() {
  local -a c
  case $words[CURRENT-1] in -m|--message|--model) return;; esac
  if [[ $words[CURRENT] == -* ]]; then
    c=('-os:model\: Opus' '-st:model\: Sonnet' '-hu:model\: Haiku' '-fe:model\: Fable' '-m:open the chat sending a message' '--message:open the chat sending a message' '-w:watch usage' '--watch:watch usage' '--usage:show usage' '-u:upgrade cch' '--upgrade:upgrade cch' '-v:print the version' '--version:print the version' '-h:show help' '--help:show help' '-c:continue the last conversation' '--continue:continue the last conversation' '-r:resume a conversation' '--resume:resume a conversation' '--model:model to use')
    _describe option c
  elif (( CURRENT == 2 )); then
    c=("${(@f)$(cch __complete | tr '\t' ':')}")
    _describe 'account or command' c
  elif (( CURRENT == 3 )); then
    case $words[2] in
      use|login|remove|name) c=("${(@f)$(cch __complete accounts | tr '\t' ':')}"); _describe account c;;
      completion) c=(fish bash zsh); _describe shell c;;
      add) _files -/;;
      doctor) c=('--fix:repair what can be repaired'); _describe option c;;
      mod) c=('install:add the mod to Claude Code' 'uninstall:remove the mod'); _describe command c;;
      usage|sync|mcp|unset|version|upgrade|help) ;;
      *) c=(opus sonnet haiku fable); _describe model c;;
    esac
  elif [[ $words[2] == add ]]; then
    _files -/
  fi
}
compdef _cch cch
"#;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const REPO: &str = "campos2504/cch";

/// "0.10.1" > "0.9.3": compares the dotted numbers.
fn is_newer(latest: &str, current: &str) -> bool {
    let parse = |v: &str| v.trim_start_matches('v').split('.').map(|p| p.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    parse(latest) > parse(current)
}

/// Checks the latest GitHub release and, if newer, reruns the installer into the dir of this binary.
fn upgrade() -> ExitCode {
    // installed by Homebrew: the binary belongs to brew, which upgrades it
    if env::current_exe().and_then(|e| e.canonicalize()).is_ok_and(|e| e.components().any(|c| c.as_os_str() == "Cellar")) {
        println!("cch was installed with Homebrew; upgrade it with:  brew upgrade cch");
        return ExitCode::SUCCESS;
    }
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let latest = Command::new("curl")
        .args(["-fsSL", "-H", "Accept: application/vnd.github+json", &url])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_slice::<Value>(&o.stdout).ok())
        .and_then(|v| v["tag_name"].as_str().map(|t| t.trim_start_matches('v').to_string()));
    let Some(latest) = latest else {
        return erro("could not check the latest release (is curl installed and GitHub reachable?)");
    };
    if !is_newer(&latest, VERSION) {
        println!("cch {VERSION} is up to date");
        return ExitCode::SUCCESS;
    }
    println!("upgrading cch {VERSION} -> {latest}");
    let script = format!("curl -fsSL https://raw.githubusercontent.com/{REPO}/main/install.sh | sh");
    let mut cmd = Command::new("sh");
    cmd.args(["-c", &script]);
    if let Some(dir) = env::current_exe().ok().and_then(|p| p.canonicalize().ok()).and_then(|p| p.parent().map(Path::to_path_buf)) {
        cmd.env("CCH_INSTALL_DIR", dir);
    }
    match cmd.status() {
        Ok(s) if s.success() => ExitCode::SUCCESS,
        _ => erro("upgrade failed"),
    }
}

fn main() -> ExitCode {
    let a: Vec<String> = env::args().skip(1).collect();
    let arg = |i: usize| a.get(i).map(String::as_str);
    let Some(first) = arg(0) else { return usage(false) };
    match first {
        "-w" | "--watch" => usage(true),
        "usage" | "--usage" => usage(a[1..].iter().any(|x| x == "-w" || x == "--watch")),
        "help" | "-h" | "--help" => {
            print_help();
            ExitCode::SUCCESS
        }
        "version" | "-v" | "--version" => {
            banner();
            ExitCode::SUCCESS
        }
        "upgrade" | "-u" | "--upgrade" => upgrade(),
        "use" => match arg(1) {
            Some(s) => use_account(Some(s)),
            None => erro("usage: cch use ACCOUNT"),
        },
        "unset" => use_account(None),
        "auto" => auto(&a[1..]),
        "sync" => sync(),
        "mcp" => mcp(),
        "doctor" => doctor(&a[1..]),
        "roll" => roll(),
        "mod" => mod_cmd(arg(1)),
        "add" => add(&a[1..]),
        "login" => arg(1).map_or_else(|| erro("usage: cch login ACCOUNT"), relogin),
        "remove" => arg(1).map_or_else(|| erro("usage: cch remove ACCOUNT"), remove),
        "name" => match (arg(1), arg(2)) {
            (Some(x), Some(y)) => set_name(x, y),
            _ => erro("usage: cch name ACCOUNT NAME  (NAME \"-\" removes the alias)"),
        },
        "completion" => match arg(1) {
            Some(sh @ ("fish" | "bash" | "zsh")) => {
                print!("{}", match sh { "fish" => FISH, "bash" => BASH, _ => ZSH });
                ExitCode::SUCCESS
            }
            _ => erro("usage: cch completion fish|bash|zsh"),
        },
        "__complete" => {
            complete(arg(1) == Some("accounts"));
            ExitCode::SUCCESS
        }
        _ => match target(&load(), &a) {
            Ok((n, rest)) => open(n, &rest),
            Err(e) => erro(&e),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Accounts {
        let v = json!({"1": {"dir": "/a", "name": "personal"}, "2": {"dir": "/b"}, "x": {"dir": "/c"}});
        parse_registry(&v)
    }

    #[test]
    fn model_shortcuts() {
        let a = sample();
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(target(&a, &v(&["opus", "-c"])), Ok((None, v(&["--model", "opus", "-c"]))));
        assert_eq!(target(&a, &v(&["2", "sonnet", "-c"])), Ok((Some(2), v(&["--model", "sonnet", "-c"]))));
        assert_eq!(target(&a, &v(&["haiku", "personal"])), Ok((Some(1), v(&["--model", "haiku"]))));
        assert_eq!(target(&a, &v(&["2", "hello"])), Ok((Some(2), v(&["hello"]))));
        assert_eq!(target(&a, &v(&["-c"])), Ok((None, v(&["-c"]))));
        assert!(target(&a, &v(&["nope"])).is_err());
        assert_eq!(target(&a, &v(&["-os", "-c"])), Ok((None, v(&["--model", "opus", "-c"]))));
        assert_eq!(target(&a, &v(&["2", "-c", "-hu"])), Ok((Some(2), v(&["--model", "haiku", "-c"]))));
        assert_eq!(target(&a, &v(&["-fe", "-m", "-st"])), Ok((None, v(&["--model", "fable", "-m", "-st"]))));
        assert!(target(&a, &v(&["opus", "-st"])).is_err());
        assert!(target(&a, &v(&["-os", "-hu"])).is_err());
        assert!(check_alias(&a, 2, "opus").is_err());
    }

    #[test]
    fn iso_dates() {
        assert_eq!(iso_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(iso_ms("2026-11-27T16:50:00.385Z"), Some(1795798200385));
        assert_eq!(iso_ms("2026-11-27T13:50:00.385-03:00"), Some(1795798200385));
        assert_eq!(iso_ms("2026-11-27T16:50:00.5+00:00"), Some(1795798200500));
    }

    #[test]
    fn old_registry_migration() {
        let a = parse_registry(&json!({"1": "/dir1", "3": "/dir3", "bad": "/x"}));
        assert_eq!(a.len(), 2);
        assert_eq!(a[&1].dir, PathBuf::from("/dir1"));
        assert_eq!(a[&3].name, None);
    }

    #[test]
    fn new_registry() {
        let a = sample();
        assert_eq!(a.len(), 2);
        assert_eq!(a[&1].name.as_deref(), Some("personal"));
        assert_eq!(a[&2].name, None);
    }

    #[test]
    fn alias_validation() {
        let a = sample();
        assert!(check_alias(&a, 2, "work-2_x").is_ok());
        assert!(check_alias(&a, 1, "personal").is_ok()); // same account keeps its alias
        assert!(check_alias(&a, 2, "personal").is_err()); // taken by another
        for bad in ["", "Work", "a b", "123", "usage", "use", "completion", "remove", "upgrade", "version", &"a".repeat(33)] {
            assert!(check_alias(&a, 2, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn alias_resolution() {
        let a = sample();
        assert_eq!(resolve(&a, "1"), Ok(1));
        assert_eq!(resolve(&a, "personal"), Ok(1));
        assert!(resolve(&a, "7").is_err());
        assert!(resolve(&a, "nobody").is_err());
    }

    #[test]
    fn completion_description() {
        let now = 100 * 60_000;
        assert_eq!(describe("a@x", None, now), "a@x");
        assert_eq!(describe("a@x", Some((10.4, 2.0, now)), now), "a@x · 5h 10% · 7d 2%");
        assert_eq!(describe("a@x", Some((10.0, 2.0, now - 12 * 60_000)), now), "a@x · 5h 10% · 7d 2% (12m ago)");
    }

    #[test]
    fn version_compare() {
        assert!(is_newer("0.2.0", "0.1.9"));
        assert!(is_newer("v0.10.0", "0.9.3"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.1.0", "0.2.0"));
    }

    #[test]
    fn shared_links() {
        let t = env::temp_dir().join(format!("cch-test-links-{}", std::process::id()));
        let (base, acch) = (t.join("base"), t.join("acch"));
        fs::create_dir_all(base.join("projects")).unwrap();
        fs::write(base.join("settings.json"), "{}").unwrap();
        fs::create_dir_all(acch.join("projects")).unwrap();
        fs::write(acch.join("projects/old"), "x").unwrap();
        fs::write(acch.join(".credentials.json"), "{}").unwrap();
        link_shared(&acch, &base).unwrap();
        link_shared(&acch, &base).unwrap(); // idempotent
        assert_eq!(fs::read_link(acch.join("projects")).unwrap(), base.join("projects"));
        assert!(acch.join("projects.cch-bak/old").exists());
        assert_eq!(fs::read_link(acch.join("settings.json")).unwrap(), base.join("settings.json"));
        assert!(base.join("history.jsonl").is_file());
        assert!(fs::symlink_metadata(acch.join("CLAUDE.md")).is_err()); // user has none: not linked
        assert!(!fs::symlink_metadata(acch.join(".credentials.json")).unwrap().file_type().is_symlink());
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn dev_mods_merged() {
        let t = env::temp_dir().join(format!("cch-test-mods-{}", std::process::id()));
        let (base, acch) = (t.join("base"), t.join("acch"));
        fs::create_dir_all(base.join("dev-mods/s1/a")).unwrap();
        fs::create_dir_all(acch.join("dev-mods/s1/b")).unwrap();
        fs::create_dir_all(acch.join("dev-mods/s2/mod")).unwrap();
        link_shared(&acch, &base).unwrap();
        assert_eq!(fs::read_link(acch.join("dev-mods")).unwrap(), base.join("dev-mods"));
        assert!(base.join("dev-mods/s2/mod").is_dir()); // moved in
        assert!(acch.join("dev-mods.cch-bak/s1/b").is_dir()); // clash kept aside
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn settings_merge() {
        let base = json!({
            "mcpServers": {"gh": {"command": "gh-mcp"}},
            "oauthAccount": {"emailAddress": "session@x"},
            "projects": {"/w": {"hasTrustDialogAccepted": true, "allowedTools": ["Bash(ls)"],
                                "mcpServers": {"db": {"command": "db"}}, "lastCost": 9}}
        });
        let mut acch = json!({
            "oauthAccount": {"emailAddress": "acch@x"},
            "projects": {"/w": {"allowedTools": ["Read"], "lastCost": 1}}
        });
        assert!(merge_settings(&base, &mut acch));
        assert_eq!(acch["oauthAccount"]["emailAddress"], "acch@x");
        assert_eq!(acch["mcpServers"]["gh"]["command"], "gh-mcp");
        let w = &acch["projects"]["/w"];
        assert_eq!(w["hasTrustDialogAccepted"], true);
        assert_eq!(w["allowedTools"], json!(["Read", "Bash(ls)"]));
        assert_eq!(w["mcpServers"]["db"]["command"], "db");
        assert_eq!(w["lastCost"], 1);
        assert!(!merge_settings(&base, &mut acch)); // nothing new the second time
    }

    #[test]
    fn auto_pick() {
        let r = |h5: f64, d7: f64| Ok(((h5, None), (d7, None)));
        let res = vec![(1, r(10.0, 90.0)), (2, r(40.0, 50.0)), (3, Err("x".to_string())), (4, r(100.0, 0.0)), (5, r(30.0, 50.0))];
        assert_eq!(pick_auto(&res).map(|p| p.0), Some(5)); // 50 = 50, emptier 5h wins
        assert_eq!(pick_auto(&[(1, r(100.0, 1.0))]), None);
    }

    #[test]
    fn mcp_three_way() {
        let cfg = |c: &str| json!({"command": c});
        // first sync: a server added in the account goes to the base
        let mut a3 = json!({"mcpServers": {"posthog": cfg("ph")}, "projects": {"/w": {"mcpServers": {"db": cfg("db")}}}});
        let mut base = json!({});
        let mut s3 = BTreeSet::new();
        sync_mcp(&mut a3, &mut base, &mut s3, true);
        assert_eq!(base["mcpServers"]["posthog"], cfg("ph"));
        assert_eq!(base["projects"]["/w"]["mcpServers"]["db"], cfg("db"));
        assert_eq!(s3.len(), 2);
        // another account gets it from the base
        let mut a1 = json!({});
        let mut s1 = BTreeSet::new();
        sync_mcp(&mut a1, &mut base, &mut s1, true);
        merge_settings(&base, &mut a1);
        assert_eq!(a1["mcpServers"]["posthog"], cfg("ph"));
        s1 = mcp_names(&a1).intersection(&mcp_names(&base)).cloned().collect();
        // removed in account 3: gone from the base, not brought back by account 1 (read only)...
        a3["mcpServers"].as_object_mut().unwrap().remove("posthog");
        sync_mcp(&mut a3, &mut base, &mut s3, false);
        assert!(base["mcpServers"].get("posthog").is_none());
        sync_mcp(&mut a1, &mut base, &mut s1, false);
        assert!(base["mcpServers"].get("posthog").is_none());
        assert!(a1["mcpServers"].get("posthog").is_some()); // pending until account 1 is opened
        // ...and removed from account 1 when it is opened
        sync_mcp(&mut a1, &mut base, &mut s1, true);
        assert!(a1["mcpServers"].get("posthog").is_none());
        assert!(!s1.contains("posthog"));
    }

    #[test]
    fn rewritten_shared_file() {
        let t = env::temp_dir().join(format!("cch-test-rewrite-{}", std::process::id()));
        let (base, acch) = (t.join("base"), t.join("acch"));
        fs::create_dir_all(&base).unwrap();
        fs::create_dir_all(acch.join("projects")).unwrap();
        fs::write(base.join("settings.json"), "old").unwrap();
        link_shared(&acch, &base).unwrap();
        // claude rewrites settings.json in the account dir: the link becomes a newer real file
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::remove_file(acch.join("settings.json")).unwrap();
        fs::write(acch.join("settings.json"), "new").unwrap();
        link_shared(&acch, &base).unwrap();
        assert_eq!(fs::read_to_string(base.join("settings.json")).unwrap(), "new");
        assert_eq!(fs::read_to_string(base.join("settings.json.cch-bak")).unwrap(), "old");
        assert_eq!(fs::read_link(acch.join("settings.json")).unwrap(), base.join("settings.json"));
        // a dir backup that already exists gets the next free name
        fs::remove_file(acch.join("projects")).unwrap();
        fs::create_dir_all(acch.join("projects")).unwrap();
        fs::write(acch.join("projects/x"), "x").unwrap();
        link_shared(&acch, &base).unwrap();
        assert!(acch.join("projects.cch-bak.2/x").exists() || acch.join("projects.cch-bak/x").exists());
        fs::remove_dir_all(&t).unwrap();
    }
}
