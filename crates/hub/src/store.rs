//! Onde o servidor guarda o que precisa sobreviver: chave e texto.

use std::collections::BTreeMap;

pub trait Store {
    fn get(&self, key: &str) -> Option<String>;
    fn put(&mut self, key: &str, value: &str) -> Result<(), String>;
    fn delete(&mut self, key: &str);
    /// Todas as entradas que começam com `prefix`, em ordem.
    fn list(&self, prefix: &str) -> Vec<(String, String)>;
}

#[derive(Default)]
pub struct MemoryStore(BTreeMap<String, String>);

impl Store for MemoryStore {
    fn get(&self, key: &str) -> Option<String> {
        self.0.get(key).cloned()
    }

    fn put(&mut self, key: &str, value: &str) -> Result<(), String> {
        self.0.insert(key.to_string(), value.to_string());
        Ok(())
    }

    fn delete(&mut self, key: &str) {
        self.0.remove(key);
    }

    fn list(&self, prefix: &str) -> Vec<(String, String)> {
        self.0
            .range(prefix.to_string()..)
            .take_while(|(k, _)| k.starts_with(prefix))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }
}
