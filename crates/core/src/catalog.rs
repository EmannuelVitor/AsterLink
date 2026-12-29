//! Catálogo de jogos publicado pela Thunderstore (ecosystem schema).

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub const SCHEMA_URL: &str = "https://thunderstore.io/api/experimental/schema/dev/latest/";
pub const COVER_BASE: &str = "https://gcdn.thunderstore.io/assets/";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Loader {
    BepInEx,
    Lovely,
    Other(String),
}

impl Loader {
    pub fn supported(&self) -> bool {
        !matches!(self, Loader::Other(_))
    }

    pub fn label(&self) -> &str {
        match self {
            Loader::BepInEx => "BepInEx",
            Loader::Lovely => "Lovely",
            Loader::Other(name) => name,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Tracking {
    Subdir,
    SubdirNoFlatten,
    State,
    None,
    PackageZip,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallRule {
    pub route: String,
    pub tracking_method: Tracking,
    #[serde(default)]
    pub default_file_extensions: Vec<String>,
    #[serde(default)]
    pub sub_routes: Vec<InstallRule>,
    #[serde(default)]
    pub is_default_location: bool,
}

#[derive(Debug, Clone)]
pub struct Game {
    pub id: String,
    pub name: String,
    pub steam_ids: Vec<String>,
    pub exe_names: Vec<String>,
    /// URL do índice compactado de pacotes.
    pub index_url: String,
    pub loader: Loader,
    pub rules: Vec<InstallRule>,
    pub cover: String,
    pub search_terms: Vec<String>,
    pub server: bool,
}

#[derive(Debug, Default)]
pub struct Catalog {
    pub games: Vec<Game>,
    /// `Autor-Nome` em minúsculas -> pasta raiz dentro do pacote do carregador.
    loader_packages: HashMap<String, String>,
}

#[derive(Deserialize)]
struct RawSchema {
    games: HashMap<String, RawEntry>,
    #[serde(default, rename = "modloaderPackages")]
    modloader_packages: Vec<RawLoaderPackage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawLoaderPackage {
    package_id: String,
    #[serde(default)]
    root_folder: String,
}

#[derive(Deserialize)]
struct RawEntry {
    #[serde(default)]
    r2modman: Option<Vec<serde_json::Value>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawGame {
    meta: RawMeta,
    settings_identifier: String,
    package_index: String,
    package_loader: String,
    #[serde(default)]
    distributions: Vec<RawDistribution>,
    #[serde(default)]
    exe_names: Vec<String>,
    #[serde(default)]
    install_rules: Vec<InstallRule>,
    #[serde(default)]
    additional_search_strings: Vec<String>,
    #[serde(default)]
    game_instance_type: String,
    #[serde(default)]
    game_selection_display_mode: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMeta {
    display_name: String,
    #[serde(default)]
    icon_url: Option<String>,
}

#[derive(Deserialize)]
struct RawDistribution {
    platform: String,
    #[serde(default)]
    identifier: Option<String>,
}

impl Catalog {
    /// Entradas que não seguem o formato esperado são puladas.
    pub fn parse(json: &str) -> Result<Catalog> {
        let raw: RawSchema = serde_json::from_str(json)?;
        let mut games: Vec<Game> = raw
            .games
            .into_values()
            .flat_map(|entry| entry.r2modman.unwrap_or_default())
            .filter_map(|value| serde_json::from_value::<RawGame>(value).ok())
            .filter(|g| g.game_selection_display_mode != "hidden")
            .map(Game::from)
            .collect();
        games.sort_by_key(|g| g.name.to_lowercase());
        games.dedup_by(|a, b| a.id == b.id);
        let loader_packages = raw
            .modloader_packages
            .into_iter()
            .map(|p| (p.package_id.to_lowercase(), p.root_folder))
            .collect();
        Ok(Catalog {
            games,
            loader_packages,
        })
    }

    pub fn game(&self, id: &str) -> Option<&Game> {
        self.games.iter().find(|g| g.id == id)
    }

    /// Pasta raiz se o pacote for o próprio carregador de mods.
    pub fn loader_root(&self, full_name: &str) -> Option<&str> {
        self.loader_packages
            .get(&full_name.to_lowercase())
            .map(String::as_str)
    }
}

impl From<RawGame> for Game {
    fn from(g: RawGame) -> Game {
        let loader = match g.package_loader.as_str() {
            "bepinex" => Loader::BepInEx,
            "lovely" => Loader::Lovely,
            other => Loader::Other(other.to_string()),
        };
        Game {
            // O identificador vira nome de pasta.
            id: g
                .settings_identifier
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .collect(),
            name: g.meta.display_name,
            steam_ids: g
                .distributions
                .into_iter()
                .filter(|d| d.platform == "steam")
                .filter_map(|d| d.identifier)
                .collect(),
            exe_names: g.exe_names,
            index_url: g.package_index,
            loader,
            rules: g.install_rules,
            cover: g
                .meta
                .icon_url
                .map(|path| format!("{COVER_BASE}{path}"))
                .unwrap_or_default(),
            search_terms: g.additional_search_strings,
            server: g.game_instance_type == "server",
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const SAMPLE: &str = r#"{
      "games": {
        "repo": {"r2modman": [{
          "meta": {"displayName": "R.E.P.O.", "iconUrl": "repo/cover.webp"},
          "settingsIdentifier": "REPO",
          "packageIndex": "https://thunderstore.io/c/repo/api/v1/package-listing-index/",
          "packageLoader": "bepinex",
          "distributions": [{"platform": "steam", "identifier": "3241660"}],
          "exeNames": ["REPO.exe"],
          "installRules": [
            {"route": "BepInEx/plugins", "defaultFileExtensions": [".dll"], "trackingMethod": "subdir", "subRoutes": [], "isDefaultLocation": true},
            {"route": "BepInEx/patchers", "defaultFileExtensions": [], "trackingMethod": "subdir", "subRoutes": []},
            {"route": "BepInEx/monomod", "defaultFileExtensions": [".mm.dll"], "trackingMethod": "subdir", "subRoutes": []},
            {"route": "BepInEx/config", "defaultFileExtensions": [], "trackingMethod": "none", "subRoutes": []}
          ]
        }]},
        "balatro": {"r2modman": [{
          "meta": {"displayName": "Balatro"},
          "settingsIdentifier": "Balatro",
          "packageIndex": "https://thunderstore.io/c/balatro/api/v1/package-listing-index/",
          "packageLoader": "lovely",
          "distributions": [{"platform": "steam", "identifier": "2379780"}],
          "exeNames": ["Balatro.exe"]
        }]},
        "broken": {"r2modman": [{"meta": 3}]},
        "nothing": {"r2modman": null}
      },
      "modloaderPackages": [{"packageId": "BepInEx-BepInExPack", "rootFolder": "BepInExPack", "loader": "bepinex"}]
    }"#;

    pub(crate) fn sample() -> Catalog {
        Catalog::parse(SAMPLE).unwrap()
    }

    #[test]
    fn parses_supported_games() {
        let c = sample();
        assert_eq!(c.games.len(), 2);
        let repo = c.game("REPO").unwrap();
        assert_eq!(repo.loader, Loader::BepInEx);
        assert_eq!(repo.steam_ids, ["3241660"]);
        assert_eq!(repo.rules.len(), 4);
        assert_eq!(repo.cover, "https://gcdn.thunderstore.io/assets/repo/cover.webp");
        assert_eq!(c.loader_root("bepinex-bepinexpack"), Some("BepInExPack"));
        assert_eq!(c.loader_root("a-b"), None);
    }
}
