//! Lista de pacotes da Thunderstore: busca e dependências.

use crate::http::{gunzip, Fetch};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Deserialize)]
pub struct Version {
    pub version_number: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub dependencies: Vec<String>,
    pub download_url: String,
    #[serde(default)]
    pub downloads: u64,
    #[serde(default)]
    pub file_size: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Package {
    pub full_name: String,
    pub name: String,
    pub owner: String,
    #[serde(default)]
    pub package_url: String,
    #[serde(default)]
    pub date_updated: String,
    #[serde(default)]
    pub rating_score: i64,
    #[serde(default)]
    pub is_deprecated: bool,
    #[serde(default)]
    pub has_nsfw_content: bool,
    #[serde(default)]
    pub categories: Vec<String>,
    /// Da mais nova para a mais antiga.
    pub versions: Vec<Version>,
}

impl Package {
    pub fn latest(&self) -> Option<&Version> {
        self.versions.iter().max_by_key(|v| version_key(&v.version_number))
    }

    pub fn version(&self, number: &str) -> Option<&Version> {
        self.versions.iter().find(|v| v.version_number == number)
    }

    pub fn downloads(&self) -> u64 {
        self.versions.iter().map(|v| v.downloads).sum()
    }
}

pub fn version_key(version: &str) -> [u64; 3] {
    let mut parts = version.split('.').map(|p| p.parse().unwrap_or(0));
    [
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    ]
}

/// `Autor-Nome-1.2.3` -> (`Autor-Nome`, `1.2.3`).
pub fn split_dependency(dependency: &str) -> Option<(&str, &str)> {
    dependency.rsplit_once('-')
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Query {
    #[serde(default)]
    pub text: String,
    /// "downloads" (padrão), "updated", "rating" ou "name".
    #[serde(default)]
    pub sort: String,
    #[serde(default)]
    pub page: usize,
}

pub const PAGE_SIZE: usize = 40;

/// Outros gerenciadores aparecem na Thunderstore como pacotes, mas não são mods.
const NOT_MODS: [&str; 2] = ["ebkr-r2modman", "Kesomannen-GaleModManager"];

#[derive(Debug, Serialize)]
pub struct Summary {
    pub full_name: String,
    pub name: String,
    pub owner: String,
    pub description: String,
    pub icon: String,
    pub version: String,
    pub downloads: u64,
    pub rating: i64,
    pub url: String,
    pub size: u64,
    pub categories: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct Page {
    pub total: usize,
    pub page_size: usize,
    pub items: Vec<Summary>,
}

#[derive(Debug, Clone)]
pub struct Want {
    pub full_name: String,
    /// `None` = a mais nova.
    pub version: Option<String>,
}

#[derive(Debug, Default)]
pub struct Resolution {
    /// (`Autor-Nome`, versão), dependências antes de quem depende delas.
    pub install: Vec<(String, String)>,
    pub missing: Vec<String>,
}

#[derive(Debug, Default)]
pub struct Index {
    packages: HashMap<String, Package>,
}

impl Index {
    pub fn add_chunk(&mut self, json: &str) -> Result<()> {
        let chunk: Vec<Package> = serde_json::from_str(json)?;
        for package in chunk {
            self.packages.insert(package.full_name.clone(), package);
        }
        Ok(())
    }

    /// Baixa o índice e devolve os blocos em JSON, para quem chamou guardar em cache.
    pub fn download(fetch: &dyn Fetch, index_url: &str) -> Result<Vec<String>> {
        let urls: Vec<String> = serde_json::from_str(&gunzip(fetch.get(index_url)?)?)?;
        urls.iter().map(|url| gunzip(fetch.get(url)?)).collect()
    }

    pub fn len(&self) -> usize {
        self.packages.len()
    }

    pub fn is_empty(&self) -> bool {
        self.packages.is_empty()
    }

    pub fn get(&self, full_name: &str) -> Option<&Package> {
        self.packages.get(full_name)
    }

    pub fn search(&self, query: &Query) -> Page {
        let text = query.text.trim().to_lowercase();
        let mut found: Vec<(&Package, &Version)> = self
            .packages
            .values()
            .filter(|p| !p.is_deprecated && !p.has_nsfw_content)
            .filter(|p| !NOT_MODS.contains(&p.full_name.as_str()))
            .filter_map(|p| Some((p, p.latest()?)))
            .filter(|(p, v)| {
                text.is_empty()
                    || p.full_name.to_lowercase().contains(&text)
                    || v.description.to_lowercase().contains(&text)
            })
            .collect();
        match query.sort.as_str() {
            "updated" => found.sort_by(|a, b| b.0.date_updated.cmp(&a.0.date_updated)),
            "rating" => found.sort_by_key(|(p, _)| std::cmp::Reverse(p.rating_score)),
            "name" => found.sort_by_key(|(p, _)| p.name.to_lowercase()),
            _ => found.sort_by_cached_key(|(p, _)| std::cmp::Reverse(p.downloads())),
        }
        let total = found.len();
        let items = found
            .into_iter()
            .skip(query.page * PAGE_SIZE)
            .take(PAGE_SIZE)
            .map(|(p, v)| Summary {
                full_name: p.full_name.clone(),
                name: p.name.clone(),
                owner: p.owner.clone(),
                description: v.description.clone(),
                icon: v.icon.clone(),
                version: v.version_number.clone(),
                downloads: p.downloads(),
                rating: p.rating_score,
                url: p.package_url.clone(),
                size: v.file_size,
                categories: p.categories.clone(),
            })
            .collect();
        Page {
            total,
            page_size: PAGE_SIZE,
            items,
        }
    }

    /// Junta os pedidos com todas as dependências. Uma versão pedida diretamente
    /// vale mais; entre dependências vence a maior.
    pub fn resolve(&self, wants: &[Want]) -> Resolution {
        let mut chosen: HashMap<String, String> = HashMap::new();
        let mut pinned = HashSet::new();
        let mut missing = Vec::new();
        let mut queue = Vec::new();

        for want in wants {
            let found = self.get(&want.full_name).and_then(|p| match &want.version {
                Some(number) => p.version(number),
                None => p.latest(),
            });
            match found {
                Some(v) => {
                    pinned.insert(want.full_name.clone());
                    chosen.insert(want.full_name.clone(), v.version_number.clone());
                    queue.push(want.full_name.clone());
                }
                None => missing.push(match &want.version {
                    Some(v) => format!("{}-{v}", want.full_name),
                    None => want.full_name.clone(),
                }),
            }
        }

        while let Some(name) = queue.pop() {
            let Some(version) = self.get(&name).and_then(|p| p.version(&chosen[&name])) else {
                continue;
            };
            for dependency in &version.dependencies {
                let Some((dep, number)) = split_dependency(dependency) else {
                    continue;
                };
                if pinned.contains(dep) {
                    continue;
                }
                let newer = chosen
                    .get(dep)
                    .is_none_or(|have| version_key(number) > version_key(have));
                if !newer {
                    continue;
                }
                let available = self.get(dep).and_then(|p| p.version(number).or_else(|| p.latest()));
                match available {
                    Some(v) => {
                        // Se a versão pedida sumiu, usamos a mais nova uma única vez.
                        if chosen.get(dep) != Some(&v.version_number) {
                            chosen.insert(dep.to_string(), v.version_number.clone());
                            queue.push(dep.to_string());
                        }
                    }
                    None => missing.push(dependency.clone()),
                }
            }
        }

        let mut install = Vec::new();
        let mut visited = HashSet::new();
        let mut names: Vec<&String> = chosen.keys().collect();
        names.sort();
        for name in names {
            self.order(name, &chosen, &mut visited, &mut install);
        }
        missing.sort();
        missing.dedup();
        Resolution { install, missing }
    }

    fn order(
        &self,
        name: &str,
        chosen: &HashMap<String, String>,
        visited: &mut HashSet<String>,
        out: &mut Vec<(String, String)>,
    ) {
        let Some(version) = chosen.get(name) else {
            return;
        };
        if !visited.insert(name.to_string()) {
            return;
        }
        if let Some(v) = self.get(name).and_then(|p| p.version(version)) {
            for (dep, _) in v.dependencies.iter().filter_map(|d| split_dependency(d)) {
                self.order(dep, chosen, visited, out);
            }
        }
        out.push((name.to_string(), version.clone()));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// (nome completo, versão, dependências)
    pub(crate) fn index(packages: &[(&str, &str, &[&str])]) -> Index {
        let json: Vec<_> = packages
            .iter()
            .map(|(full, version, deps)| {
                let (owner, name) = full.split_once('-').unwrap();
                serde_json::json!({
                    "full_name": full, "name": name, "owner": owner,
                    "versions": [{
                        "version_number": version,
                        "dependencies": deps,
                        "download_url": format!("https://test/{full}"),
                    }]
                })
            })
            .collect();
        let mut index = Index::default();
        index.add_chunk(&serde_json::to_string(&json).unwrap()).unwrap();
        index
    }

    fn want(name: &str) -> Want {
        Want {
            full_name: name.into(),
            version: None,
        }
    }

    #[test]
    fn resolve_handles_cycles_and_missing() {
        let idx = index(&[
            ("A-a", "1.0.0", &["B-b-1.0.0", "Gone-x-1.0.0"]),
            ("B-b", "1.0.0", &["A-a-1.0.0"]),
        ]);
        let r = idx.resolve(&[want("A-a"), want("No-pe")]);
        assert_eq!(r.install.len(), 2);
        assert_eq!(r.missing, ["Gone-x-1.0.0", "No-pe"]);
    }

    #[test]
    fn dependencies_come_first() {
        let idx = index(&[("Z-mod", "1.0.0", &["A-lib-0.9.0"]), ("A-lib", "1.0.0", &[])]);
        let r = idx.resolve(&[want("Z-mod")]);
        assert_eq!(r.install[0], ("A-lib".to_string(), "1.0.0".to_string()));
        assert_eq!(r.install[1].0, "Z-mod");
    }

    #[test]
    fn search_filters_and_pages() {
        let idx = index(&[("A-Cats", "1.0.0", &[]), ("B-Dogs", "1.0.0", &[]), ("ebkr-r2modman", "3.0.0", &[])]);
        assert_eq!(idx.search(&Query::default()).total, 2, "gerenciadores não são mods");
        let page = idx.search(&Query {
            text: "cat".into(),
            ..Query::default()
        });
        assert_eq!(page.total, 1);
        assert_eq!(page.items[0].full_name, "A-Cats");
    }
}
