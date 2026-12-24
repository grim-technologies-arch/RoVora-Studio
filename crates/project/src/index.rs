//! An incremental symbol index over local Luau files.

use std::{collections::HashMap, fs, path::{Path, PathBuf}, time::SystemTime};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Symbol {
    pub name: String,
    pub kind: &'static str,
    pub line: usize,
}

#[derive(Clone, Debug)]
struct File {
    stamp: (SystemTime, u64),
    symbols: Vec<Symbol>,
    requires: Vec<String>,
}

#[derive(Debug, Default)]
pub struct Index {
    files: HashMap<PathBuf, File>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Refresh {
    pub total: usize,
    pub read: usize,
    pub removed: usize,
}

const SKIP: &[&str] = &["node_modules", "target", "Packages", "ServerPackages", "DevPackages", "build", "dist"];

/// Project files, skipping hidden, generated and vendored folders.
pub fn walk(root: &Path, keep: impl Fn(&Path) -> bool, limit: usize) -> Vec<PathBuf> {
    let mut out = vec![];
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') || kind.is_symlink() {
                continue;
            }
            let path = entry.path();
            if kind.is_dir() {
                if !SKIP.contains(&name.as_ref()) {
                    stack.push(path);
                }
            } else if keep(&path) {
                out.push(path);
                if out.len() >= limit {
                    return out;
                }
            }
        }
    }
    out.sort();
    out
}

pub fn is_luau(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "luau" || e == "lua")
}

fn parse(text: &str) -> (Vec<Symbol>, Vec<String>) {
    let (mut symbols, mut requires) = (vec![], vec![]);
    let mut comment = false;
    let word = |s: &str| s.trim_start().chars().take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | ':')).collect::<String>();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim_start();
        if comment {
            comment = !line.contains("]]");
            continue;
        }
        if line.starts_with("--[[") {
            comment = !line.contains("]]");
            continue;
        }
        if line.starts_with("--") {
            continue;
        }
        let mut add = |kind, name: String| {
            let name = name.trim_end_matches([':', '.']).to_string();
            if !name.is_empty() {
                symbols.push(Symbol { name, kind, line: i + 1 });
            }
        };
        if let Some(rest) = line.strip_prefix("local function ").or_else(|| line.strip_prefix("function ")) {
            add("function", word(rest));
        } else if let Some(rest) = line.strip_prefix("export type ").or_else(|| line.strip_prefix("type ")) {
            add("type", word(rest));
        } else if let Some((left, right)) = line.split_once('=') {
            let right = right.trim_start();
            if right.starts_with("function") {
                add("function", word(left.trim().trim_start_matches("local ")));
            } else if raw.starts_with("local ") && !right.starts_with("require") {
                add("value", word(left.trim_start_matches("local ")));
            }
        }
        if let Some((_, rest)) = line.split_once("require(") {
            requires.push(rest.split(')').next().unwrap_or_default().trim().to_string());
        }
    }
    (symbols, requires)
}

impl Index {
    /// Re-reads only files whose time or size changed.
    pub fn refresh(&mut self, root: &Path) -> Refresh {
        let paths = walk(root, is_luau, 50_000);
        let mut result = Refresh { total: paths.len(), ..Default::default() };
        for path in &paths {
            let Ok(meta) = fs::metadata(path) else { continue };
            let stamp = (meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), meta.len());
            if self.files.get(path).is_some_and(|f| f.stamp == stamp) || meta.len() > 4 << 20 {
                continue;
            }
            let Ok(bytes) = fs::read(path) else { continue };
            let (symbols, requires) = parse(&String::from_utf8_lossy(&bytes));
            self.files.insert(path.clone(), File { stamp, symbols, requires });
            result.read += 1;
        }
        let before = self.files.len();
        let live: std::collections::HashSet<_> = paths.iter().collect();
        self.files.retain(|p, _| live.contains(p));
        result.removed = before - self.files.len();
        result
    }

    /// Exact names first, then prefixes, then anything containing the text.
    pub fn find(&self, query: &str, limit: usize) -> Vec<(&Path, &Symbol)> {
        let q = query.to_lowercase();
        let rank = |s: &Symbol| {
            let name = s.name.to_lowercase();
            let last = name.rsplit(['.', ':']).next().unwrap_or(&name);
            if name == q || last == q { 0 } else if last.starts_with(&q) { 1 } else if name.contains(&q) { 2 } else { 3 }
        };
        let mut hits: Vec<_> = self.files.iter().flat_map(|(p, f)| f.symbols.iter().map(move |s| (p.as_path(), s))).filter(|(_, s)| rank(s) < 3).collect();
        hits.sort_by(|a, b| rank(a.1).cmp(&rank(b.1)).then_with(|| a.0.cmp(b.0)).then_with(|| a.1.line.cmp(&b.1.line)));
        hits.truncate(limit);
        hits
    }

    pub fn outline(&self, path: &Path) -> &[Symbol] {
        self.files.get(path).map_or(&[], |f| &f.symbols)
    }

    pub fn dependents(&self, module: &str) -> Vec<&Path> {
        let ends = |r: &String| r.rsplit(['.', '/', '"', '\'']).find(|p| !p.is_empty()) == Some(module);
        let mut out: Vec<_> = self.files.iter().filter(|(_, f)| f.requires.iter().any(ends)).map(|(p, _)| p.as_path()).collect();
        out.sort();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexes_and_only_rereads_changes() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("Shop.luau");
        fs::write(&a, "--[[ function Hidden() ]]\nlocal Shop = {}\nlocal Data = require(script.Parent.Data)\nfunction Shop.open(self)\nend\nShop.close = function() end\nexport type Item = { id: string }\n").unwrap();
        fs::create_dir(dir.path().join("Packages")).unwrap();
        fs::write(dir.path().join("Packages/x.lua"), "function vendored() end").unwrap();
        let mut index = Index::default();
        assert_eq!(index.refresh(dir.path()), Refresh { total: 1, read: 1, removed: 0 });
        assert_eq!(index.refresh(dir.path()).read, 0);
        assert_eq!(index.find("open", 5)[0].1.line, 4);
        assert!(index.find("hidden", 5).is_empty() && index.find("vendored", 5).is_empty());
        assert_eq!(index.dependents("Data"), [a.as_path()]);
        fs::remove_file(&a).unwrap();
        assert_eq!(index.refresh(dir.path()).removed, 1);
    }
}
