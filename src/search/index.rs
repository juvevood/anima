use std::{collections::{HashSet, VecDeque}, env, fs, io, os::unix::fs::PermissionsExt, path::{Path, PathBuf}, process::{Command, Stdio}, sync::{Arc, Once, RwLock, atomic::{AtomicBool, AtomicUsize, Ordering}}, time::{Duration, Instant}};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind { Application, Command, Script, ShellFunction, Build, Log, Directory, File }
impl Kind {
    pub fn label(&self) -> &'static str {
        match self { Self::Application => "应用", Self::Command => "命令", Self::Script => "脚本", Self::ShellFunction => "Shell 函数", Self::Build => "构建记录", Self::Log => "日志", Self::Directory => "文件夹", Self::File => "文件" }
    }
}
#[derive(Clone, Debug)]
pub struct Entry { pub name: String, pub detail: String, pub path: PathBuf, pub kind: Kind, pub terms: String, pub icon: Option<String>, pub action: String }
impl Entry {
    fn new(name: String, detail: String, path: PathBuf, kind: Kind) -> Self {
        let terms = format!("{name} {detail}").to_lowercase();
        let action = match kind { Kind::Application => "启动应用", Kind::Command => "在终端运行", Kind::Script => "查看用途后在终端运行", Kind::ShellFunction => "查看定义和参数", Kind::Build => "查看构建结果与日志", Kind::Log => "查看日志", Kind::File | Kind::Directory => "打开" }.to_owned();
        Self { name, detail, path, kind, terms, icon: None, action }
    }
    pub fn launch(&self) -> io::Result<()> {
        let mut command = match self.kind {
            Kind::Application => { let mut c = Command::new("gio"); c.arg("launch").arg(&self.path); c }
            Kind::File | Kind::Directory | Kind::Log => { let mut c = Command::new("xdg-open"); c.arg(&self.path); c }
            Kind::Command | Kind::Script => {
                // Terminal programs and scripts keep their output visible. No shell interpolation.
                let mut c = Command::new("xdg-terminal-exec");
                if self.kind == Kind::Script && !executable(&self.path) { c.arg("sh"); }
                c.arg(&self.path);
                c
            }
            Kind::ShellFunction | Kind::Build | Kind::Log => return Err(io::Error::other("此结果没有可执行的启动动作")),
        };
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
        Ok(())
    }
}
fn executable(path: &Path) -> bool { fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0) }

pub struct Index {
    pub entries: RwLock<Vec<Entry>>,
    pub revision: AtomicUsize,
    pub building: AtomicBool,
}
impl Index {
    pub fn new() -> Arc<Self> {
        Arc::new(Self { entries: RwLock::new(Vec::new()), revision: AtomicUsize::new(0), building: AtomicBool::new(true) })
    }
    pub fn start(self: &Arc<Self>) {
        let worker = self.clone();
        std::thread::spawn(move || {
            // Publish applications before decoding the full filesystem index.
            let apps = applications();
            if let Ok(mut current) = worker.entries.write() {
                *current = apps;
                worker.revision.fetch_add(1, Ordering::Relaxed);
            }
            // The daemon warms the cache. This worker only reads snapshots.
            let mut last = None;
            loop {
                let Some(path) = cache_path() else { std::thread::sleep(Duration::from_secs(1)); continue; };
                let next = load_cache_mtime(&path);
                if next != last {
                    if let Some(entries) = load_cache() {
                        if let Ok(mut current) = worker.entries.write() { *current = entries; worker.revision.fetch_add(1, Ordering::Relaxed); }
                        worker.building.store(false, Ordering::Relaxed);
                        last = next;
                    }
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        });
    }
    pub fn search(&self, query: &str) -> Vec<Entry> {
        let query = query.trim().to_lowercase();
        let words: Vec<_> = query.split_whitespace().collect();
        let entries = self.entries.read().unwrap();
        let mut matches = Vec::new();
        for (i, entry) in entries.iter().enumerate() {
            if words.is_empty() && entry.kind != Kind::Application && entry.kind != Kind::Build { continue; }
            let name = entry.name.to_lowercase();
            let score = words.iter().map(|word| fuzzy_score(&name, word).or_else(|| fuzzy_score(&entry.terms, word))).collect::<Option<Vec<_>>>().map(|scores| scores.into_iter().sum());
            let Some(score) = score else { continue; };
            let priority = match entry.kind { Kind::Application => 0, Kind::Command => 1, Kind::Script => 2, Kind::ShellFunction => 3, Kind::Build => 4, Kind::Log => 5, Kind::Directory => 6, Kind::File => 7 };
            matches.push((score, priority, i));
        }
        // Limit sorting and cloning even for very broad queries.
        let key = |a: &(i32, i32, usize), b: &(i32, i32, usize)| {
            (a.0, a.1, &entries[a.2].name, &entries[a.2].path).cmp(&(b.0, b.1, &entries[b.2].name, &entries[b.2].path))
        };
        if matches.len() > 100 { matches.select_nth_unstable_by(100, key); matches.truncate(100); }
        matches.sort_by(key);
        let mut results: Vec<_> = matches.into_iter().map(|(_, _, i)| entries[i].clone()).collect();
        drop(entries);
        for entry in &mut results {
            if entry.icon.is_none() { entry.icon = resolve_icon(icon_name(&entry.kind, &entry.path)); }
        }
        results
    }
}
fn load_cache_mtime(path: &Path) -> Option<std::time::SystemTime> { fs::metadata(path).and_then(|m| m.modified()).ok() }
pub fn warm_cache() {
    static START: Once = Once::new();
    START.call_once(|| { std::thread::spawn(|| loop {
        let Some(path) = cache_path() else { std::thread::sleep(Duration::from_secs(1)); continue; };
        let lock = fs::File::options().create(true).truncate(false).write(true).open(path.with_extension("lock"));
        let Ok(lock) = lock else { std::thread::sleep(Duration::from_secs(1)); continue; };
        if lock.try_lock().is_err() { std::thread::sleep(Duration::from_secs(5)); continue; }
        // Keep the previous snapshot until a rebuild finishes. Reading it here
        // would duplicate the search worker's full JSON decode.
        let cold = !path.exists();
        let mut entries = applications();
        if cold { save_cache(&entries); }
        entries.extend(commands());
        entries.extend(build_records());
        if cold { save_cache(&entries); }
        let (roots, excluded) = roots();
        let mut last_saved = Instant::now() - Duration::from_secs(2);
        walk(&roots, &excluded, |batch| {
            entries.extend(batch);
            if cold && last_saved.elapsed() >= Duration::from_secs(2) {
                save_cache(&entries);
                last_saved = Instant::now();
            }
        });
        save_cache(&entries);
        drop(lock);
        std::thread::sleep(Duration::from_secs(300));
    }); });
}
fn cache_path() -> Option<PathBuf> {
    let root = env::var_os("XDG_STATE_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".local/state"));
    let dir = root.join("anima");
    fs::create_dir_all(&dir).ok()?;
    Some(dir.join("search-index.json"))
}
fn save_cache(entries: &[Entry]) {
    let Some(path) = cache_path() else { return; };
    let records: Vec<_> = entries.iter().map(|e| serde_json::json!({"name":e.name,"detail":e.detail,"path":e.path,"kind":e.kind.label(),"icon":e.icon,"action":e.action})).collect();
    let temp = path.with_file_name(format!("search-index-{}.tmp", std::process::id()));
    if fs::write(&temp, serde_json::to_vec(&records).unwrap_or_default()).is_ok() { let _ = fs::rename(temp, path); }
}
fn load_cache() -> Option<Vec<Entry>> {
    let bytes = fs::read(cache_path()?).ok()?;
    cached_entries(&bytes)
}
fn cached_entries(bytes: &[u8]) -> Option<Vec<Entry>> {
    let records: Vec<serde_json::Value> = serde_json::from_slice(bytes).ok()?;
    Some(records.into_iter().filter_map(|v| {
        let kind = match v["kind"].as_str()? {"应用"=>Kind::Application,"命令"=>Kind::Command,"脚本"=>Kind::Script,"Shell 函数"=>Kind::ShellFunction,"构建记录"=>Kind::Build,"日志"=>Kind::Log,"文件夹"=>Kind::Directory,"文件"=>Kind::File,_=>return None};
        let mut entry = Entry::new(v["name"].as_str()?.to_owned(), v["detail"].as_str()?.to_owned(), PathBuf::from(v["path"].as_str()?), kind);
        entry.icon = v["icon"].as_str().map(str::to_owned);
        Some(entry)
    }).collect())
}
fn build_records() -> Vec<Entry> {
    crate::monitor::memories().into_iter().filter(|record| matches!(record["kind"].as_str(), Some("task-started" | "done" | "failed")))
        .map(|record| {
            let kind = record["kind"].as_str().unwrap_or("build");
            let text = record["text"].as_str().unwrap_or("").to_owned();
            let time = record["time"].as_str().unwrap_or("");
            Entry::new(text.clone(), format!("{kind} · {time}"), PathBuf::new(), Kind::Build)
        }).collect()
}

fn fuzzy_score(candidate: &str, query: &str) -> Option<i32> {
    if query.is_empty() { return Some(0); }
    let chars: Vec<char> = candidate.chars().collect();
    let mut cursor = 0;
    let mut score = 0i32;
    let mut previous = None;
    for ch in query.chars() {
        let relative = chars.get(cursor..)?.iter().position(|candidate| *candidate == ch)?;
        let position = cursor + relative;
        let boundary = position == 0 || chars.get(position.saturating_sub(1)).is_some_and(|c| !c.is_alphanumeric());
        score += if boundary { 0 } else { 8 };
        score += relative.min(12) as i32;
        if previous.is_some_and(|p| p + 1 == position) { score -= 5; }
        previous = Some(position);
        cursor = position + 1;
    }
    Some(score + chars.len().min(100) as i32 / 10)
}

fn data_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".local/share"))];
    dirs.extend(env::split_paths(&env::var_os("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into())));
    dirs
}
fn home() -> PathBuf { env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/")) }
fn applications() -> Vec<Entry> {
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    for root in data_dirs() {
        let root = root.join("applications");
        let mut pending = vec![root.clone()];
        while let Some(dir) = pending.pop() {
            let Ok(children) = fs::read_dir(dir) else { continue; };
            for child in children.flatten() {
                let path = child.path();
                if child.file_type().is_ok_and(|t| t.is_dir()) { pending.push(path); continue; }
                if path.extension().is_none_or(|s| s != "desktop") { continue; }
                let id = path.strip_prefix(&root).unwrap_or(&path).to_string_lossy().replace('/', "-");
                if !seen.insert(id) { continue; }
                if let Ok(text) = fs::read_to_string(&path) {
                    if let Some(entry) = desktop_entry(&path, &text) { result.push(entry); }
                }
            }
        }
    }
    result
}
fn desktop_entry(path: &Path, text: &str) -> Option<Entry> {
    let locale = env::var("LC_ALL").ok().filter(|s| !s.is_empty()).or_else(|| env::var("LC_MESSAGES").ok()).or_else(|| env::var("LANG").ok()).unwrap_or_default();
    let locale = locale.split('.').next().unwrap_or("");
    let language = locale.split('_').next().unwrap_or("");
    let mut fields = std::collections::HashMap::new();
    let mut active = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') { active = line == "[Desktop Entry]"; continue; }
        if active && !line.starts_with('#') {
            if let Some((key, value)) = line.split_once('=') { fields.insert(key, value); }
        }
    }
    if fields.get("Type") != Some(&"Application") || fields.get("Hidden") == Some(&"true") || fields.get("NoDisplay") == Some(&"true") { return None; }
    let desktops = env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let visible = |list: &&str| list.split(';').any(|d| !d.is_empty() && desktops.split(':').any(|current| current == d));
    if fields.get("OnlyShowIn").is_some_and(|v| !visible(v)) || fields.get("NotShowIn").is_some_and(visible) { return None; }
    if let Some(binary) = fields.get("TryExec") {
        if !Path::new(binary).is_absolute() {
            if !env::split_paths(&env::var_os("PATH").unwrap_or_default()).any(|dir| executable(&dir.join(binary))) { return None; }
        } else if !executable(Path::new(binary)) { return None; }
    }
    let localized = |key: &str| fields.get(format!("{key}[{locale}]").as_str()).or_else(|| fields.get(format!("{key}[{language}]").as_str())).or_else(|| fields.get(key)).copied().unwrap_or("");
    let name = localized("Name");
    if name.is_empty() { return None; }
    let mut entry = Entry::new(name.into(), format!("{} {} {} {}", localized("GenericName"), localized("Comment"), localized("Keywords"), path.display()), path.into(), Kind::Application);
    entry.icon = fields.get("Icon").and_then(|icon| resolve_icon(icon));
    Some(entry)
}
fn commands() -> Vec<Entry> {
    let mut seen = HashSet::new();
    let mut paths = Vec::new();
    for dir in env::split_paths(&env::var_os("PATH").unwrap_or_default()) {
        let Ok(children) = fs::read_dir(dir) else { continue; };
        for child in children.flatten() {
            let path = child.path();
            let name = child.file_name().to_string_lossy().into_owned();
            if executable(&path) && seen.insert(name.clone()) {
                paths.push((name, path));
            }
        }
    }
    let mut result: Vec<_> = paths.into_iter().map(|(name, path)| {
        Entry::new(name, format!("{} · PATH 命令", path.display()), path, Kind::Command)
    }).collect();
    result.extend(shell_functions());
    result
}
fn shell_functions() -> Vec<Entry> {
    let candidates = [home().join(".zshrc"), home().join(".bashrc"), home().join(".config/zsh/.zshrc"), home().join(".config/fish/config.fish")];
    let mut found = Vec::new();
    for path in candidates {
        let Ok(text) = fs::read_to_string(&path) else { continue; };
        for (line_number, line) in text.lines().enumerate() {
            let trimmed = line.trim();
            let name = trimmed.strip_prefix("function ").and_then(|s| s.split(['(', ' ', '{']).next())
                .or_else(|| trimmed.split_once("() ").map(|(name, _)| name.trim()))
                .or_else(|| trimmed.strip_suffix("() {").map(str::trim));
            if let Some(name) = name.filter(|name| !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')) {
                found.push(Entry::new(name.into(), format!("{}:{} · shell function", path.display(), line_number + 1), path.clone(), Kind::ShellFunction));
            }
        }
    }
    found
}
fn roots() -> (Vec<PathBuf>, Vec<PathBuf>) {
    let config_dir = env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".config"));
    let config = crate::cognition::config_section("search").or_else(|| fs::read(config_dir.join("anima/search.json")).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok())).unwrap_or_default();
    configured_roots(&config, &home())
}
fn expand_home(path: &str, home: &Path) -> PathBuf {
    if path == "~" { home.to_path_buf() }
    else if let Some(relative) = path.strip_prefix("~/") { home.join(relative) }
    else { PathBuf::from(path) }
}
fn configured_roots(config: &serde_json::Value, home: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let paths = |key: &str| config[key].as_array().map(|items| items.iter().filter_map(|value| value.as_str()).map(|path| expand_home(path, home)).collect::<Vec<_>>());
    let roots = paths("roots").unwrap_or_else(|| vec![home.to_path_buf(), "/home".into(), "/etc".into(), "/usr".into(), "/opt".into(), "/var/log".into()]);
    let excluded = paths("exclude").unwrap_or_else(|| ["/proc", "/sys", "/dev", "/nix/store", "/var/cache", "/var/lib", "/run/credentials", ".cache", ".npm", ".cargo/registry", ".local/share/Trash", "node_modules", "target", ".git"].into_iter().map(|p| if p.starts_with('/') { PathBuf::from(p) } else { home.join(p) }).collect());
    (roots, excluded)
}
fn walk(roots: &[PathBuf], excluded: &[PathBuf], mut publish: impl FnMut(Vec<Entry>)) {
    let mut seen = HashSet::new();
    let mut queue: VecDeque<_> = roots.iter().cloned().collect();
    let mut batch = Vec::new();
    while let Some(dir) = queue.pop_front() {
        if excluded.iter().any(|p| dir.starts_with(p)) { continue; }
        let Ok(real) = fs::canonicalize(&dir) else { continue; };
        if !seen.insert(real) { continue; }
        let Ok(children) = fs::read_dir(&dir) else { continue; };
        for child in children.flatten() {
            let path = child.path();
            if matches!(child.file_name().to_str(), Some(".cache" | ".npm" | ".git" | "node_modules" | "target" | "__pycache__")) { continue; }
            if excluded.iter().any(|p| path.starts_with(p)) { continue; }
            let Ok(kind) = child.file_type() else { continue; };
            // Never traverse symlinks, sockets, devices or pipes.
            let category = if kind.is_dir() { queue.push_back(path.clone()); Kind::Directory }
                else if kind.is_file() || kind.is_symlink() {
                    match resource_kind(&path) { Some(kind) => kind, None => Kind::File }
                } else { continue; };
            batch.push(Entry::new(child.file_name().to_string_lossy().into_owned(), path.display().to_string(), path, category));
            if batch.len() >= 512 { publish(std::mem::take(&mut batch)); }
        }
    }
    if !batch.is_empty() { publish(batch); }
}

fn resource_kind(path: &Path) -> Option<Kind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "sh" | "bash" | "zsh" | "fish" => Kind::Script,
        "log" | "out" | "err" | "journal" => Kind::Log,
        _ => return None,
    })
}

fn icon_name(kind: &Kind, path: &Path) -> &'static str {
    match kind {
        Kind::Application => "application-x-executable",
        Kind::Command | Kind::Script | Kind::ShellFunction => "utilities-terminal",
        Kind::Build | Kind::Log => "text-x-log",
        Kind::Directory => "folder",
        Kind::File => match path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
            "png"|"jpg"|"jpeg"|"gif"|"webp"|"svg"|"bmp"|"avif" => "image-x-generic",
            "pdf" => "application-pdf", "md"|"markdown"|"mdx" => "text-markdown",
            "doc"|"docx"|"odt"|"rtf" => "x-office-document", "xls"|"xlsx"|"ods" => "x-office-spreadsheet",
            "ppt"|"pptx"|"odp" => "x-office-presentation", "zip"|"tar"|"gz"|"xz"|"7z"|"rar" => "package-x-generic",
            "mp3"|"wav"|"flac"|"ogg"|"m4a" => "audio-x-generic", "mp4"|"mkv"|"webm"|"mov" => "video-x-generic",
            "rs"|"py"|"js"|"ts"|"tsx"|"jsx"|"c"|"h"|"cpp"|"go"|"java"|"nix" => "applications-development",
            _ => "text-x-generic",
        },
    }
}

fn resolve_icon(name: &str) -> Option<String> {
    let requested = Path::new(name);
    if requested.is_absolute() && requested.is_file() { return Some(name.to_owned()); }
    static CACHE: std::sync::OnceLock<RwLock<std::collections::HashMap<String, Option<String>>>> = std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| RwLock::new(std::collections::HashMap::new()));
    if let Some(icon) = cache.read().ok()?.get(name).cloned() { return icon; }
    let mut roots = data_dirs();
    roots.push(PathBuf::from("/run/current-system/sw/share"));
    let extensions = ["svg", "png", "xpm"];
    let mut found = None;
    'search: for root in roots {
        for icon_root in [root.join("icons"), root.join("pixmaps")] {
            if icon_root.ends_with("pixmaps") {
                for ext in extensions { let candidate = icon_root.join(format!("{name}.{ext}")); if candidate.is_file() { found = Some(candidate); break 'search; } }
                continue;
            }
            let Ok(themes) = fs::read_dir(&icon_root) else { continue; };
            for theme in themes.flatten() {
                if !theme.path().is_dir() { continue; }
                for size in ["scalable", "512x512", "256x256", "192x192", "128x128", "96x96", "64x64", "48x48", "32x32", "24x24", "22x22", "16x16"] {
                    for group in ["apps", "mimetypes", "places", "categories"] {
                        for ext in extensions {
                            let candidate = theme.path().join(size).join(group).join(format!("{name}.{ext}"));
                            if candidate.is_file() { found = Some(candidate); break 'search; }
                        }
                    }
                }
            }
        }
    }
    let found = found.map(|path| path.to_string_lossy().into_owned());
    if let Ok(mut values) = cache.write() { values.insert(name.to_owned(), found.clone()); }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_roots_expand_home_and_preserve_system_paths() {
        let home = Path::new("/home/tester");
        let config = serde_json::json!({"roots": ["~", "~/Documents", "/home", "/etc"], "exclude": ["~/.cache"]});
        let (roots, excluded) = configured_roots(&config, home);
        assert_eq!(roots, vec![home.to_path_buf(), home.join("Documents"), PathBuf::from("/home"), PathBuf::from("/etc")]);
        assert_eq!(excluded, vec![home.join(".cache")]);
        let (defaults, _) = configured_roots(&serde_json::Value::Null, home);
        assert!(defaults.contains(&home.to_path_buf()));
        for path in ["/home", "/etc", "/usr", "/opt", "/var/log"] { assert!(defaults.contains(&PathBuf::from(path))); }
    }
    #[test]
    fn cached_entries_reuse_icons_without_filesystem_lookups() {
        let records = serde_json::json!([{"name":"notes","detail":"/home/tester/notes","path":"/home/tester/notes","kind":"文件","icon":"/missing/cached-icon.svg"}]);
        let entries = cached_entries(&serde_json::to_vec(&records).unwrap()).unwrap();
        assert_eq!(entries[0].icon.as_deref(), Some("/missing/cached-icon.svg"));
        assert!(entries[0].terms.contains("/home/tester/notes"));
        assert!(Entry::new("notes".into(), "".into(), "/notes".into(), Kind::File).icon.is_none());
    }
    #[test]
    fn desktop_groups_and_hidden() {
        let path = Path::new("/apps/test.desktop");
        assert!(desktop_entry(path, "[Desktop Entry]\nType=Application\nName=Test\nHidden=true\n").is_none());
        let app = desktop_entry(path, "[Desktop Entry]\nType=Application\nName=Editor\nKeywords=text;code;\n[Desktop Action private]\nName=Wrong\n").unwrap();
        assert_eq!(app.name, "Editor");
        assert!(app.terms.contains("code"));
    }
    #[test]
    fn ranking_unicode_and_paths() {
        let entries = vec![Entry::new("my terminal".into(), "/home/中文".into(), "/a".into(), Kind::File), Entry::new("terminal".into(), "".into(), "/b".into(), Kind::Command)];
        let index = Index { entries: RwLock::new(entries), revision: AtomicUsize::new(0), building: AtomicBool::new(false) };
        assert_eq!(index.search("terminal")[0].kind, Kind::Command);
        assert_eq!(Index { entries: RwLock::new(vec![Entry::new("firefox".into(), "browser".into(), "/firefox".into(), Kind::Application)]), revision: AtomicUsize::new(0), building: AtomicBool::new(false) }.search("ffx").len(), 1);
        assert!(fuzzy_score("firefox", "ffx").is_some());
        assert!(fuzzy_score("firefox", "fxz").is_none());
        assert_eq!(Index { entries: RwLock::new(vec![Entry::new("报告".into(), "/home/中文/报告".into(), "/home/中文/报告".into(), Kind::File)]), revision: AtomicUsize::new(0), building: AtomicBool::new(false) }.search("中文 报").len(), 1);
        assert!(index.search("missing").is_empty());
    }
    #[test]
    fn scripts_and_logs_are_distinct_search_results() {
        assert_eq!(resource_kind(Path::new("deploy.sh")), Some(Kind::Script));
        assert_eq!(resource_kind(Path::new("session.log")), Some(Kind::Log));
        assert_eq!(resource_kind(Path::new("notes.md")), None);
        let index = Index {
            entries: RwLock::new(vec![
                Entry::new("deploy.sh".into(), "/home/me/bin/deploy.sh".into(), "/home/me/bin/deploy.sh".into(), Kind::Script),
                Entry::new("session.log".into(), "/home/me/.local/state/session.log".into(), "/home/me/.local/state/session.log".into(), Kind::Log),
            ]),
            revision: AtomicUsize::new(0),
            building: AtomicBool::new(false),
        };
        assert_eq!(index.search("deploy")[0].kind, Kind::Script);
        assert_eq!(index.search("session")[0].kind, Kind::Log);
    }
    #[test]
    fn walk_includes_hidden_and_does_not_follow_links() {
        let root = env::temp_dir().join(format!("anima-search-test-{}", std::process::id()));
        fs::create_dir_all(root.join(".hidden/nested")).unwrap();
        fs::write(root.join(".hidden/nested/脚本.sh"), "echo test").unwrap();
        fs::write(root.join("ordinary.txt"), "test").unwrap();
        std::os::unix::fs::symlink(&root, root.join("loop")).unwrap();
        let mut entries = Vec::new();
        walk(&[root.clone(), root.clone()], &[], |batch| entries.extend(batch));
        assert_eq!(entries.iter().filter(|e| e.kind == Kind::Script).count(), 1);
        assert!(entries.iter().any(|entry| entry.name == "ordinary.txt" && entry.kind == Kind::File));
        assert_eq!(entries.iter().filter(|entry| entry.path == root.join("ordinary.txt")).count(), 1);
        let mut excluded = Vec::new();
        walk(&[root.clone()], &[root.join(".hidden")], |batch| excluded.extend(batch));
        assert!(!excluded.iter().any(|e| e.kind == Kind::Script));
        fs::remove_dir_all(root).unwrap();
    }
}
