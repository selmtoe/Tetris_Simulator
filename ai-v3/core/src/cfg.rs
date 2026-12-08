//! Settings lookup: values set in-process with `set` (e.g. by a WASM host, where there is no environment)
//! win over environment variables.
use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};

fn map() -> &'static RwLock<HashMap<String, String>> {
    static M: OnceLock<RwLock<HashMap<String, String>>> = OnceLock::new();
    M.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Set (Some) or clear (None) an in-process setting.
pub fn set(k: &str, v: Option<&str>) {
    let mut m = map().write().unwrap();
    match v { Some(v) => { m.insert(k.to_string(), v.to_string()); } None => { m.remove(k); } }
}

/// Same contract as `std::env::var`.
pub fn var(k: &str) -> Result<String, std::env::VarError> {
    if let Some(v) = map().read().unwrap().get(k) { return Ok(v.clone()); }
    std::env::var(k)
}
