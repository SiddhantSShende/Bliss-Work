/// A snapshot of the environment (or of any key/value source, for tests). Order is preserved
/// because the two legacy families resolve duplicates differently.
#[derive(Clone, Debug, Default)]
pub struct Env {
    vars: Vec<(String, String)>,
}

impl Env {
    /// The process environment. Entries that are not valid UTF-8 are skipped.
    pub fn from_process() -> Self {
        Self::from_pairs(
            std::env::vars_os()
                .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?))),
        )
    }

    pub fn from_pairs<K: Into<String>, V: Into<String>>(
        pairs: impl IntoIterator<Item = (K, V)>,
    ) -> Self {
        Self {
            vars: pairs
                .into_iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
        }
    }

    /// Exact-name lookup (Go's `os.Getenv`: the first entry wins). An empty value is `Some("")`.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.vars
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// Case-insensitive lookup (pydantic-settings with `case_sensitive=False` lower-cases every
    /// name into a dict, so when two names differ only by case the LAST one wins).
    pub fn get_ci(&self, name: &str) -> Option<&str> {
        let want = name.to_lowercase();
        self.vars
            .iter()
            .rev()
            .find(|(k, _)| k.to_lowercase() == want)
            .map(|(_, v)| v.as_str())
    }
}
